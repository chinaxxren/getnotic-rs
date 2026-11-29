//! Local link acquisition. No account, remote transcription or remote summary client is used.
mod diagnostics;
pub mod site_cookies;
mod subtitles;
mod tools;
use anyhow::{Context, Result, ensure};
pub use diagnostics::{download_event, with_download_run};
use getnotic_core::settings::{ModelSource, SummarizerBackend, TranscriptionProviderConfig};
use getnotic_core::{Library, Meeting, Settings, Transcript};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
pub(crate) use tools::ToolManager;
pub use tools::{Tool, ToolStatus, install_tool, remove_tool, status as tool_status};

pub const APP_NAME: &str = "Downloaded link";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Failure {
    Cancelled,
    Authentication,
    BrowserAccessDenied,
    SiteCookiesInvalid,
    SiteCookiesStorage,
    SiteCookiesRejected,
    MissingDownloader,
    MissingFfmpeg,
    MissingJavascript,
    MissingModel,
    Browser,
    Download,
    Storage,
    Transcription,
}
impl Failure {
    /// Stable, locale-independent identifier for logs and future task APIs.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Authentication => "authentication_required",
            Self::BrowserAccessDenied => "browser_access_denied",
            Self::SiteCookiesInvalid => "site_cookies_invalid",
            Self::SiteCookiesStorage => "site_cookies_storage",
            Self::SiteCookiesRejected => "site_cookies_rejected",
            Self::MissingDownloader => "missing_downloader",
            Self::MissingFfmpeg => "missing_ffmpeg",
            Self::MissingJavascript => "missing_javascript_runtime",
            Self::MissingModel => "missing_model",
            Self::Browser => "browser_access_failed",
            Self::Download => "download_failed",
            Self::Storage => "storage_failed",
            Self::Transcription => "transcription_failed",
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(getnotic_i18n::tr(match self {
            Self::Cancelled => "Link download cancelled.",
            Self::Authentication => "The website denied the download request. Browser sign-in may help, but the site may still block downloads.",
            Self::BrowserAccessDenied => "The website still denied the download request after retrying with browser sign-in. Signing in again may not resolve this.",
            Self::SiteCookiesInvalid => "Could not use the current site's browser cookies. Check that you are signed in and try again.",
            Self::SiteCookiesStorage => "Could not access saved site cookies. Check the system credential store.",
            Self::SiteCookiesRejected => "The site rejected its saved cookies. Sign in in your browser and capture the link again to refresh them, or remove the saved site cookies.",
            Self::MissingDownloader => "Install yt-dlp to download links, then try again.",
            Self::MissingFfmpeg => "FFmpeg is missing or cannot run. Download or repair FFmpeg and ffprobe, then retry. Subtitle downloads do not need them.",
            Self::MissingJavascript => "This link requires a JavaScript runtime. Install Deno and try again.",
            Self::MissingModel => "Local transcription models are missing. The downloaded audio is kept.",
            Self::Browser => "Could not read the default browser's recent profile or cookies. Sign in there and check browser access permissions, then retry.",
            Self::Download => "The link could not be downloaded. Check the address, network and yt-dlp version, then retry.",
            Self::Storage => "Could not save the downloaded content. Check free space and folder permissions, then retry.",
            Self::Transcription => "Local transcription failed. The downloaded audio is kept; you can retry without downloading again.",
        }))
    }
}
impl std::error::Error for Failure {}

#[cfg(test)]
mod failure_tests {
    use super::Failure;

    #[test]
    fn failure_codes_are_stable_and_unique() {
        let failures = [
            Failure::Cancelled,
            Failure::Authentication,
            Failure::BrowserAccessDenied,
            Failure::SiteCookiesInvalid,
            Failure::SiteCookiesStorage,
            Failure::SiteCookiesRejected,
            Failure::MissingDownloader,
            Failure::MissingFfmpeg,
            Failure::MissingJavascript,
            Failure::MissingModel,
            Failure::Browser,
            Failure::Download,
            Failure::Storage,
            Failure::Transcription,
        ];
        let codes: std::collections::HashSet<_> = failures.iter().map(|f| f.code()).collect();
        assert_eq!(codes.len(), failures.len());
        assert_eq!(Failure::SiteCookiesRejected.code(), "site_cookies_rejected");
    }
}

#[derive(Clone, Debug)]
pub enum Progress {
    Installing(Tool, u64, u64),
    Reading,
    Subtitles,
    Audio,
    Transcribing,
    Saving,
    Video,
    MediaPercent(u8),
    MediaProcessing,
    Title(String),
    StagedAudio(uuid::Uuid),
    Saved(Meeting),
}
impl Progress {
    pub fn label(&self) -> String {
        getnotic_i18n::tr(match self {
            Self::Installing(tool, done, total) => {
                return getnotic_i18n::format(
                    "Installing {tool}… {percent}%",
                    &[
                        ("tool", tool.label().into()),
                        (
                            "percent",
                            (done.saturating_mul(100) / (*total).max(1))
                                .min(100)
                                .to_string(),
                        ),
                    ],
                );
            }
            Self::Reading | Self::Title(_) => "Reading link information…",
            Self::Subtitles => "Downloading subtitles…",
            Self::Audio | Self::StagedAudio(_) => "Downloading audio…",
            Self::Transcribing => "Transcribing on this device…",
            Self::Saving | Self::Saved(_) => "Saving local note…",
            Self::Video => "Downloading video…",
            Self::MediaPercent(percent) => {
                return getnotic_i18n::format(
                    "Downloading media stream… {percent}%",
                    &[("percent", percent.to_string())],
                );
            }
            Self::MediaProcessing => "Processing media…",
        })
        .to_string()
    }
}

pub fn validate_url(value: &str) -> Result<String> {
    ensure!(
        !value.chars().any(char::is_whitespace),
        "Enter one HTTP or HTTPS video link."
    );
    let url = url::Url::parse(value)
        .map_err(|_| anyhow::anyhow!("Enter one HTTP or HTTPS video link."))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "Enter one HTTP or HTTPS video link."
    );
    Ok(url.to_string())
}

pub fn executable(name: &str) -> Option<PathBuf> {
    let filename = binary_name(name);
    system_tool(&filename, name == "ffmpeg")
}

fn binary_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    }
}

fn system_tool(filename: &str, needs_probe: bool) -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME") {
        folders.push(PathBuf::from(home).join(".local/bin"));
    }
    #[cfg(target_os = "macos")]
    folders.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ]);
    folders
        .into_iter()
        .filter(|p| p.is_absolute())
        .map(|p| p.join(filename))
        .find(|p| {
            usable_executable(p)
                && (!needs_probe || usable_executable(&p.with_file_name(binary_name("ffprobe"))))
        })
}

fn usable_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn checked(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Failure::Cancelled.into())
    } else {
        Ok(())
    }
}

fn base_command(binary: &Path, cookie: Option<&str>, deno: Option<&Path>) -> Command {
    let mut command = Command::new(binary);
    command.args([
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-playlist",
        "--no-progress",
        "--no-cache-dir",
        "--socket-timeout",
        "20",
        "--retries",
        "2",
        "--fragment-retries",
        "2",
    ]);
    if let Some(dir) = deno.and_then(Path::parent) {
        // Deno is yt-dlp's default JS runtime. Older builds do not understand --js-runtimes.
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(path) = std::env::join_paths(
            std::iter::once(dir.to_owned())
                .chain(std::env::split_paths(&path).filter(|directory| directory.is_absolute())),
        ) {
            command.env("PATH", path);
        }
    }
    if let Some(cookie) = cookie {
        command.args(["--cookies-from-browser", cookie]);
    }
    command
}

fn download_command(
    binary: &Path,
    request: &Request,
    deno: Option<&Path>,
    site_cookies: Option<&Path>,
) -> Command {
    let mut command = base_command(binary, request.cookie.as_deref(), deno);
    if let Some(file) = site_cookies {
        command.arg("--cookies").arg(file);
    }
    let url = url::Url::parse(&request.url).ok();
    if let Some(referer) = url.as_ref().and_then(platform_referer) {
        command.args(["--referer", referer]);
    }
    command
}

fn platform_referer(url: &url::Url) -> Option<&'static str> {
    let host = url.host_str()?;
    for (domain, referer) in [
        ("zhihu.com", "https://www.zhihu.com/"),
        ("weibo.com", "https://weibo.com/"),
        ("weibo.cn", "https://weibo.com/"),
        ("tiktok.com", "https://www.tiktok.com/"),
        ("douyin.com", "https://www.douyin.com/"),
        ("iesdouyin.com", "https://www.douyin.com/"),
    ] {
        if host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
        {
            return Some(referer);
        }
    }
    None
}

fn site_cookie_error(err: anyhow::Error, has_site_cookies: bool) -> anyhow::Error {
    if has_site_cookies && err.downcast_ref::<Failure>() == Some(&Failure::Authentication) {
        Failure::SiteCookiesRejected.into()
    } else {
        err
    }
}

fn limited_read(mut pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = pipe.by_ref().take(16 * 1024 * 1024).read_to_end(&mut bytes);
    // Drain excess output so a verbose helper cannot block on its pipe.
    let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    bytes
}

fn run(stage: &'static str, command: &mut Command, cancel: &AtomicBool) -> Result<Vec<u8>> {
    run_command(stage, command, cancel, None)
}

fn run_media(
    stage: &'static str,
    command: &mut Command,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    run_command(stage, command, cancel, Some(progress)).map(|_| ())
}

fn media_progress(line: &str) -> Option<Progress> {
    let line = line.trim();
    if line == "getnotic-postprocess" {
        return Some(Progress::MediaProcessing);
    }
    let percent: f32 = line
        .strip_prefix("getnotic-progress:")?
        .strip_suffix('%')?
        .trim()
        .parse()
        .ok()?;
    (0.0..=100.0)
        .contains(&percent)
        .then_some(Progress::MediaPercent(percent as u8))
}

fn run_command(
    stage: &'static str,
    command: &mut Command,
    cancel: &AtomicBool,
    mut progress: Option<&mut dyn FnMut(Progress)>,
) -> Result<Vec<u8>> {
    checked(cancel)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    download_event(format_args!("event=helper_start stage={stage}"));
    let mut child = command.spawn().map_err(|err| {
        download_event(format_args!(
            "event=helper_spawn_failed stage={stage} io={:?} os_code={:?}",
            err.kind(),
            err.raw_os_error()
        ));
        Failure::Download
    })?;
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(16);
    let reporting = progress.is_some();
    let out = std::thread::spawn(move || {
        if !reporting {
            return limited_read(stdout);
        }
        let mut output = BufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match output.by_ref().take(8192).read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(8192) if !line.ends_with(b"\n") => {
                    let _ = output.skip_until(b'\n');
                }
                Ok(_) => {
                    if let Ok(line) = std::str::from_utf8(&line)
                        && let Some(event) = media_progress(line)
                    {
                        let _ = tx.try_send(event);
                    }
                }
            }
        }
        Vec::new()
    });
    let err = std::thread::spawn(move || limited_read(stderr));
    let started = Instant::now();
    let mut report = || {
        if let Some(progress) = progress.as_mut() {
            for event in rx.try_iter().take(16) {
                progress(event);
            }
        }
    };
    let mut stopped = None;
    let status = loop {
        report();
        let cancelled = cancel.load(Ordering::Relaxed);
        if cancelled || started.elapsed() > Duration::from_secs(2 * 60 * 60) {
            stopped = Some(if cancelled { "cancelled" } else { "deadline" });
            #[cfg(unix)]
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let _ = Command::new("taskkill.exe")
                    .args(["/PID", &child.id().to_string(), "/T", "/F"])
                    .creation_flags(0x08000000)
                    .output();
            }
            let _ = child.kill();
            break child.wait();
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error);
            }
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = err.join().unwrap_or_default();
    let stderr_text = String::from_utf8_lossy(&stderr);
    let failure = status
        .as_ref()
        .ok()
        .filter(|status| !status.success())
        .map(|_| classify_error(&stderr_text));
    download_event(format_args!(
        "event=helper_finish stage={stage} elapsed_ms={} exit={:?} stopped={stopped:?} wait_error={:?} stderr_bytes={} signals={:?} failure={failure:?}",
        started.elapsed().as_millis(),
        status.as_ref().ok(),
        status.as_ref().err().map(std::io::Error::kind),
        stderr.len(),
        diagnostics::stderr_signals(&stderr_text),
    ));
    checked(cancel)?;
    report();
    status.map_err(|_| Failure::Download)?;
    if let Some(failure) = failure {
        return Err(failure.into());
    }
    Ok(stdout)
}

fn media_progress_args(command: &mut Command) -> &mut Command {
    command.args([
        "--progress",
        "--newline",
        "--progress-delta",
        "0.4",
        "--progress-template",
        "download:getnotic-progress:%(progress._percent_str)s",
        "--progress-template",
        "postprocess:getnotic-postprocess",
    ])
}

fn classify_error(stderr: &str) -> Failure {
    let lower = stderr.to_lowercase();
    if [
        "could not copy",
        "failed to decrypt",
        "cookie database",
        "keyring",
        "keychain",
        "failed to load cookies",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        Failure::Browser
    } else if [
        "sign in",
        "sign-in",
        "login",
        "log in",
        "cookies",
        "private video",
        "members-only",
        "age-restricted",
        "http error 401",
        "http error 403",
    ]
    .iter()
    .any(|s| lower.contains(s))
    {
        Failure::Authentication
    } else if lower.contains("no supported javascript runtime could be found") {
        Failure::MissingJavascript
    } else {
        Failure::Download
    }
}

fn verify_ffmpeg(ffmpeg: &Path, cancel: &AtomicBool) -> Result<()> {
    let probe = ffmpeg
        .parent()
        .context("FFmpeg has no installation folder.")?
        .join(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
    for (stage, binary) in [
        ("verify_ffmpeg", ffmpeg),
        ("verify_ffprobe", probe.as_path()),
    ] {
        if run(stage, Command::new(binary).arg("-version"), cancel).is_err() {
            checked(cancel)?;
            return Err(Failure::MissingFfmpeg.into());
        }
    }
    Ok(())
}

fn files_with_extension(dir: &Path, extensions: &[&str]) -> Result<Vec<PathBuf>> {
    Ok(fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| extensions.contains(&e))
        })
        .collect())
}

pub struct Request {
    pub url: String,
    pub cookie: Option<String>,
    pub language: String,
}

#[derive(Debug)]
pub enum Downloaded {
    Note(Meeting),
    Audio { id: uuid::Uuid, title: String },
}

pub fn staged_audio_path(paths: &getnotic_core::LibraryPaths, id: uuid::Uuid) -> PathBuf {
    paths
        .root()
        .join("link-download-audio")
        .join(format!("{id}.wav"))
}

/// Publish usable subtitles immediately; keep audio outside the note library until transcribed.
pub fn download(
    library: &Library,
    request: &Request,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Downloaded> {
    let binary = tools::resolve(library.paths(), Tool::YtDlp).ok_or(Failure::MissingDownloader)?;
    let ffmpeg = tools::resolve(library.paths(), Tool::Ffmpeg);
    download_with_tools(
        library,
        request,
        &binary,
        ffmpeg.as_deref(),
        cancel,
        progress,
    )
}

fn episode_info(info: &Value, feed: bool) -> Result<&Value> {
    let info = if feed && info["extractor"] == "generic" && info["_type"] == "playlist" {
        match info["entries"].as_array().map(Vec::as_slice) {
            Some([episode]) if episode.is_object() => episode,
            _ => anyhow::bail!("Could not read the first episode from this feed."),
        }
    } else {
        info
    };
    ensure!(
        info["entries"].is_null() && info["is_live"] != true,
        "Playlists and live streams are not supported."
    );
    Ok(info)
}

fn download_with_tools(
    library: &Library,
    request: &Request,
    binary: &Path,
    ffmpeg: Option<&Path>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Downloaded> {
    let url = validate_url(&request.url)?;
    let feed = url::Url::parse(&url).is_ok_and(|url| {
        let path = url.path().to_ascii_lowercase();
        path.ends_with(".rss") || path.ends_with(".xml")
    });
    checked(cancel)?;
    let site_cookies = site_cookies::for_request(request)?;
    let site_cookies = site_cookies.as_ref();
    let temp = tempfile::Builder::new()
        .prefix(".link-download-")
        .tempdir_in(library.paths().root())
        .map_err(|_| Failure::Storage)?;
    let deno = tools::resolve(library.paths(), Tool::Deno);
    download_event(format_args!(
        "event=tools_resolved ffmpeg_available={} deno_available={}",
        ffmpeg.is_some(),
        deno.is_some()
    ));
    let command = || {
        let mut command = download_command(
            binary,
            request,
            deno.as_deref(),
            site_cookies.map(|f| f.path()),
        );
        if feed {
            command.args(["--use-extractors", "generic", "--playlist-items", "1"]);
        }
        command
    };
    let cookie_error = |err| site_cookie_error(err, site_cookies.is_some());
    let mut metadata = command();
    progress(Progress::Reading);
    metadata.args(["--dump-single-json", "--skip-download", "--", &url]);
    let info: Value =
        serde_json::from_slice(&run("metadata", &mut metadata, cancel).map_err(cookie_error)?)
            .map_err(|err| {
                download_event(format_args!(
                    "event=metadata_invalid kind={:?} line={} column={}",
                    err.classify(),
                    err.line(),
                    err.column()
                ));
                Failure::Download
            })?;
    let info = episode_info(&info, feed)?;
    let title: String = info["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Downloaded link")
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect();
    progress(Progress::Title(title.clone()));
    let mut transcript = None;
    let mut auth_failure = false;
    let mut js_missing = false;
    let candidates = subtitles::candidates(info, &request.language);
    download_event(format_args!(
        "event=subtitle_candidates count={}",
        candidates.len()
    ));
    for (index, candidate) in candidates.into_iter().enumerate() {
        checked(cancel)?;
        download_event(format_args!(
            "event=subtitle_attempt index={} automatic={}",
            index + 1,
            candidate.automatic
        ));
        progress(Progress::Subtitles);
        let attempt = tempfile::tempdir_in(temp.path()).map_err(|_| Failure::Storage)?;
        let mut command = command();
        command
            .args([
                "--skip-download",
                if candidate.automatic {
                    "--write-auto-subs"
                } else {
                    "--write-subs"
                },
                "--sub-langs",
                &format!("^{}$", regex::escape(&candidate.language)),
                "--sub-format",
                "vtt/json3/srt",
                "-o",
            ])
            .arg(attempt.path().join("subtitle.%(ext)s"))
            .args(["--", &url]);
        match run("subtitles", &mut command, cancel) {
            Ok(_) => {
                for path in files_with_extension(attempt.path(), &["vtt", "json3", "srt"])? {
                    if let Ok(mut parsed) = subtitles::parse(&path) {
                        parsed.chunks.push(getnotic_core::model::ChunkMetadata {
                            id: "downloaded-subtitles".into(),
                            provider: "subtitles".into(),
                            detected_language: Some(candidate.language.clone()),
                            ..Default::default()
                        });
                        transcript = Some(parsed);
                        fs::copy(
                            &path,
                            temp.path().join(format!(
                                "source.{}",
                                path.extension().unwrap().to_string_lossy()
                            )),
                        )
                        .map_err(|_| Failure::Storage)?;
                        break;
                    }
                }
                if transcript.is_some() {
                    break;
                }
                download_event(format_args!("event=subtitle_unusable index={}", index + 1));
            }
            Err(error) => match error.downcast_ref::<Failure>() {
                Some(Failure::Cancelled | Failure::Browser) => return Err(error),
                Some(Failure::Authentication) => auth_failure = true,
                Some(Failure::MissingJavascript) => js_missing = true,
                _ => {}
            },
        }
    }
    let mut audio = None;
    if transcript.is_none() {
        if auth_failure && request.cookie.is_none() && site_cookies.is_none() {
            return Err(Failure::Authentication.into());
        }
        if js_missing {
            return Err(Failure::MissingJavascript.into());
        }
        download_event(format_args!(
            "event=audio_fallback ffmpeg_available={}",
            ffmpeg.is_some()
        ));
        let ffmpeg = ffmpeg.ok_or(Failure::MissingFfmpeg)?;
        verify_ffmpeg(ffmpeg, cancel)?;
        progress(Progress::Audio);
        let mut command = command();
        media_progress_args(&mut command)
            .args(["-f", "bestaudio/best", "--ffmpeg-location"])
            .arg(ffmpeg.parent().unwrap())
            .args([
                "-x",
                "--audio-format",
                "wav",
                "--postprocessor-args",
                "ExtractAudio+ffmpeg_o:-ac 1 -ar 16000",
                "-o",
            ])
            .arg(temp.path().join("audio.%(ext)s"))
            .args(["--", &url]);
        run_media("audio", &mut command, cancel, progress).map_err(cookie_error)?;
        let path = temp.path().join("audio.wav");
        ensure!(
            path.is_file() && fs::metadata(&path)?.len() > 44,
            "No audio was downloaded."
        );
        audio = Some(path);
    }
    checked(cancel)?;
    if let Some(audio) = audio {
        let id = uuid::Uuid::new_v4();
        let path = staged_audio_path(library.paths(), id);
        fs::create_dir_all(path.parent().unwrap()).map_err(|_| Failure::Storage)?;
        fs::rename(audio, path).map_err(|_| Failure::Storage)?;
        progress(Progress::StagedAudio(id));
        return Ok(Downloaded::Audio { id, title });
    }
    progress(Progress::Saving);
    let meeting = save_download(
        library,
        &title,
        temp.path(),
        transcript.as_ref(),
        None,
        cancel,
    )?;
    progress(Progress::Saved(meeting.clone()));
    Ok(Downloaded::Note(meeting))
}

fn save_download(
    library: &Library,
    title: &str,
    source: &Path,
    transcript: Option<&Transcript>,
    audio: Option<&Path>,
    cancel: &AtomicBool,
) -> Result<Meeting> {
    checked(cancel)?;
    let transcript = transcript
        .filter(|t| has_content(t))
        .context("No speech was found in the downloaded audio.")?;
    let now = chrono::Utc::now();
    // Bound the folder component by Unicode characters; keep the full display title.
    let folder_title: String = title.chars().take(48).collect();
    let relative = library
        .reserve_meeting_folder(&folder_title, now)
        .map_err(|_| Failure::Storage)?;
    let mut meeting = Meeting::new(title, APP_NAME, now, &relative);
    meeting.ended_at = Some(now);
    meeting.imported_file_names = Some(vec!["Downloaded link".into()]);
    let folder = library.meeting_dir(&meeting);
    let result = (|| {
        if let Some(audio) = audio {
            fs::copy(audio, folder.join("system.wav"))?;
            meeting.has_system_track = true;
            meeting.recorded_duration = getnotic_audio::read_info(&folder.join("system.wav"))
                .ok()
                .map(|info| info.duration_seconds());
        }
        if audio.is_none() {
            for subtitle in files_with_extension(source, &["vtt", "json3", "srt"])? {
                fs::rename(&subtitle, folder.join(subtitle.file_name().unwrap()))?;
            }
        }
        checked(cancel)?;
        library.save_transcript(&meeting, transcript)?;
        if meeting.recorded_duration.is_none() {
            meeting.recorded_duration = transcript.segments.last().map(|s| s.end);
        }
        library.save_meeting(&meeting)?;
        library.reindex_meeting(&meeting)?;
        anyhow::Ok(())
    })();
    if let Err(error) = result {
        let _ = library.delete_meeting(&meeting);
        let _ = fs::remove_dir_all(folder);
        return Err(
            if error.downcast_ref::<Failure>() == Some(&Failure::Cancelled) {
                error
            } else {
                Failure::Storage.into()
            },
        );
    }
    Ok(meeting)
}

pub fn local_settings(meeting: &Meeting, mut settings: Settings) -> Settings {
    if meeting.app_name == APP_NAME {
        settings.model_source = ModelSource::Local;
        settings.summarizer_backend = SummarizerBackend::BuiltIn;
        let use_gpu = !matches!(
            settings.transcription_config.default,
            TranscriptionProviderConfig::Local { use_gpu: false, .. }
        );
        settings.transcription_config.default = TranscriptionProviderConfig::Local {
            model: transcription_model(&settings).into(),
            use_gpu,
        };
    }
    settings
}

pub fn transcribe(
    library: &Library,
    meeting: &Meeting,
    settings: &Settings,
    translation_target: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    checked(cancel)?;
    if library
        .transcript(meeting)?
        .is_some_and(|t| has_content(&t))
    {
        return queue_processing(library, meeting, settings, translation_target);
    }
    let audio = library
        .audio(meeting)
        .system
        .context("Downloaded audio is unavailable.")?;
    let transcript = transcribe_audio(library, &audio, settings, cancel, progress)?;
    progress(Progress::Saving);
    library
        .save_transcript(meeting, &transcript)
        .map_err(|_| Failure::Storage)?;
    library
        .reindex_meeting(meeting)
        .map_err(|_| Failure::Storage)?;
    queue_processing(library, meeting, settings, translation_target)
}

pub fn transcribe_staged(
    library: &Library,
    id: uuid::Uuid,
    title: &str,
    settings: &Settings,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Meeting> {
    let audio = staged_audio_path(library.paths(), id);
    let transcript = transcribe_audio(library, &audio, settings, cancel, progress)?;
    checked(cancel)?;
    progress(Progress::Saving);
    let meeting = save_download(
        library,
        title,
        audio.parent().unwrap(),
        Some(&transcript),
        Some(&audio),
        cancel,
    )?;
    let _ = fs::remove_file(audio);
    progress(Progress::Saved(meeting.clone()));
    Ok(meeting)
}

fn has_content(transcript: &Transcript) -> bool {
    transcript
        .segments
        .iter()
        .any(|segment| !segment.text.trim().is_empty())
}

fn transcribe_audio(
    library: &Library,
    audio: &Path,
    settings: &Settings,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Transcript> {
    checked(cancel)?;
    ensure!(audio.is_file(), "Downloaded audio is unavailable.");
    let models = transcription_models(settings);
    let missing: Vec<_> = models
        .iter()
        .filter(|id| {
            !getnotic_speech::models::find(id)
                .is_some_and(|model| getnotic_speech::models::is_installed(library.paths(), model))
        })
        .collect();
    if !missing.is_empty() {
        download_event(format_args!(
            "event=transcription_models_missing models={missing:?}"
        ));
        return Err(Failure::MissingModel.into());
    }
    progress(Progress::Transcribing);
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);
    let transcriber =
        getnotic_speech::Transcriber::load(library.paths(), transcription_model(settings), threads)
            .map_err(|_| Failure::Transcription)?;
    let done = AtomicBool::new(false);
    let options = getnotic_speech::TranscribeOptions {
        diarize: true,
        language: Some(settings.transcription_language.clone())
            .filter(|l| l != "auto" && !l.is_empty()),
        vocabulary_prompt: Some(settings.transcription_prompt.clone()).filter(|s| !s.is_empty()),
        ..Default::default()
    };
    let transcript = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel.load(Ordering::Relaxed) {
                    transcriber.cancel();
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let result = transcriber.transcribe_meeting(None, Some(audio), &options, &mut |_| {});
        done.store(true, Ordering::Relaxed);
        result
    });
    checked(cancel)?;
    let transcript = transcript.map_err(|_| Failure::Transcription)?;
    ensure!(
        has_content(&transcript),
        "No speech was found in the downloaded audio."
    );
    Ok(transcript)
}

/// Offline link imports need their own models even when live transcription is remote.
pub fn transcription_models(settings: &Settings) -> Vec<String> {
    let mut ids = vec![transcription_model(settings).to_string()];
    ids.extend(getnotic_speech::models::supporting_ids(true));
    ids
}

fn transcription_model(settings: &Settings) -> &'static str {
    let model = match &settings.transcription_config.default {
        TranscriptionProviderConfig::Local { model, .. } => model,
        _ => &settings.transcription_model,
    };
    getnotic_speech::models::find(model)
        .filter(|model| model.is_transcription())
        .map(|model| model.id)
        .unwrap_or(getnotic_speech::models::DEFAULT_TRANSCRIPTION_MODEL)
}

/// Also used by a manual retry of a note created before download post-processing existed.
pub(super) fn prepare_translation(
    library: &Library,
    meeting: &Meeting,
    settings: &Settings,
    translation_target: Option<&str>,
) -> Result<bool> {
    if meeting.app_name != APP_NAME {
        return Ok(false);
    }
    let Some(mut transcript) = library.transcript(meeting)? else {
        return Ok(false);
    };
    let mut changed = false;
    if let Some(target) = translation_target
        && transcript.download_translation_target.as_deref() != Some(target)
    {
        transcript.download_translation_target = Some(target.into());
        changed = true;
    }
    if transcript.local_translation.is_none() && !transcript.segments.is_empty() {
        let mut translation_settings = settings.clone();
        if let Some(target) = &transcript.download_translation_target {
            translation_settings.live_translation = !target.is_empty();
            translation_settings.live_target_language.clone_from(target);
        }
        // A downloaded video's language is independent of the microphone language picker.
        translation_settings.live_source_language = transcript
            .chunks
            .iter()
            .find_map(|chunk| chunk.detected_language.clone())
            .unwrap_or_else(|| settings.transcription_language.clone());
        let primary = |language: &str| {
            language
                .split(['-', '_'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        let source = primary(&translation_settings.live_source_language);
        let target = primary(&translation_settings.live_target_language);
        if !target.is_empty() && target != "auto" && source != target {
            if let Some(mut options) = crate::local_translation::options(&translation_settings) {
                options.pending = transcript
                    .segments
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| !s.text.trim().is_empty())
                    .filter(|(_, s)| {
                        !transcript.translations.iter().any(|t| {
                            (t.start - s.start).abs() < 0.001
                                && t.speaker == s.speaker
                                && primary(&t.language) == target
                        })
                    })
                    .map(|(index, s)| getnotic_core::model::PendingTranslation {
                        id: format!("download:{index}"),
                        start: s.start,
                        end: s.end,
                        speaker: s.speaker.clone(),
                        text: s.text.clone(),
                    })
                    .collect();
                transcript.local_translation = Some(options);
                changed = true;
            }
        }
    }
    if changed {
        library.checkpoint_transcript(meeting, &transcript)?;
    }
    Ok(transcript
        .local_translation
        .as_ref()
        .is_some_and(|o| !o.pending.is_empty()))
}

fn queue_processing(
    library: &Library,
    meeting: &Meeting,
    settings: &Settings,
    translation_target: Option<&str>,
) -> Result<()> {
    let translation_pending = prepare_translation(library, meeting, settings, translation_target)?;
    download_event(format_args!(
        "event=post_processing summary_requested={} translation_pending={translation_pending}",
        settings.auto_summarize
    ));
    if settings.auto_summarize || translation_pending {
        // Persist before returning to the dialog, so closing it cannot lose the work.
        library.enqueue_job(meeting.id, false, settings.auto_summarize, false)?;
    }
    Ok(())
}

/// Explicit video export is independent of subtitle-first note acquisition.
pub fn save_video(
    paths: &getnotic_core::LibraryPaths,
    request: &Request,
    destination: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    ensure!(
        !destination.exists(),
        "A file already exists there. Choose a different filename."
    );
    let url = validate_url(&request.url)?;
    checked(cancel)?;
    let binary = tools::resolve(paths, Tool::YtDlp).ok_or(Failure::MissingDownloader)?;
    let ffmpeg = tools::resolve(paths, Tool::Ffmpeg).ok_or(Failure::MissingFfmpeg)?;
    let site_cookies = site_cookies::for_request(request)?;
    verify_ffmpeg(&ffmpeg, cancel)?;
    let temp = tempfile::tempdir_in(
        destination
            .parent()
            .context("Choose a destination folder.")?,
    )?;
    let deno = tools::resolve(paths, Tool::Deno);
    download_event(format_args!(
        "event=tools_resolved ffmpeg_available=true deno_available={}",
        deno.is_some()
    ));
    let mut command = download_command(
        &binary,
        request,
        deno.as_deref(),
        site_cookies.as_ref().map(|f| f.path()),
    );
    media_progress_args(&mut command)
        .args(["--ffmpeg-location"])
        .arg(ffmpeg.parent().unwrap())
        .args([
            "-f",
            "bv*+ba/b",
            "--merge-output-format",
            "mp4",
            "--recode-video",
            "mp4",
            "-o",
        ])
        .arg(temp.path().join("video.%(ext)s"))
        .args(["--", &url]);
    run_media("video", &mut command, cancel, progress)
        .map_err(|err| site_cookie_error(err, site_cookies.is_some()))?;
    checked(cancel)?;
    let mut source = fs::File::open(temp.path().join("video.mp4"))?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    if let Err(error) = copy_video(&mut source, &mut output, cancel) {
        drop(output);
        let _ = fs::remove_file(destination);
        return Err(error.into());
    }
    Ok(())
}

fn copy_video(source: &mut fs::File, output: &mut fs::File, cancel: &AtomicBool) -> Result<()> {
    use std::io::Write as _;
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        checked(cancel)?;
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
    }
    output.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_is_only_read_from_bounded_media_events() {
        assert!(matches!(
            media_progress("getnotic-progress: 87.8%\r\n"),
            Some(Progress::MediaPercent(87))
        ));
        assert!(matches!(
            media_progress("getnotic-postprocess\n"),
            Some(Progress::MediaProcessing)
        ));
        for line in [
            "100%",
            "getnotic-progress: N/A%",
            "getnotic-progress: NaN%",
            "getnotic-progress: 101%",
        ] {
            assert!(media_progress(line).is_none());
        }
    }
    #[test]
    fn media_referer_is_fixed_and_scoped_to_supported_hosts() {
        for (host, expected) in [
            ("m.weibo.cn", Some("https://weibo.com/")),
            ("zhuanlan.zhihu.com", Some("https://www.zhihu.com/")),
            ("vm.tiktok.com", Some("https://www.tiktok.com/")),
            ("v.douyin.com", Some("https://www.douyin.com/")),
            ("notzhihu.com", None),
            ("weibo.com.example.org", None),
        ] {
            let url = url::Url::parse(&format!("https://{host}/item?secret=fixture")).unwrap();
            assert_eq!(platform_referer(&url), expected);
        }
    }

    #[test]
    fn feed_selection_requires_one_non_live_episode() {
        let feed = serde_json::json!({"_type":"playlist", "extractor":"generic", "entries":[{"title":"Episode"}]});
        assert_eq!(episode_info(&feed, true).unwrap()["title"], "Episode");
        assert!(episode_info(&feed, false).is_err());
        for entries in [
            serde_json::json!([]),
            serde_json::json!([null]),
            serde_json::json!([{}, {}]),
            serde_json::json!([{"is_live":true}]),
        ] {
            let mut invalid = feed.clone();
            invalid["entries"] = entries;
            assert!(episode_info(&invalid, true).is_err());
        }
    }

    #[test]
    #[ignore = "requires installed yt-dlp and FFmpeg; uses only a loopback fixture server"]
    fn installed_tools_download_subtitles_audio_and_video() {
        exercise_installed_tools(true);
    }

    #[test]
    #[ignore = "requires installed yt-dlp; no media tools, accounts or public network needed"]
    fn installed_downloader_reads_subtitles_without_media_tools() {
        exercise_installed_tools(false);
    }

    fn exercise_installed_tools(with_media: bool) {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        let binary = executable("yt-dlp").expect("yt-dlp must be installed");
        let ffmpeg = executable("ffmpeg").unwrap_or_default();
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("fixture.mp4");
        let media = if with_media {
            assert!(
                Command::new(&ffmpeg)
                    .args([
                        "-v",
                        "error",
                        "-f",
                        "lavfi",
                        "-i",
                        "color=c=black:s=32x32:d=1",
                        "-f",
                        "lavfi",
                        "-i",
                        "sine=frequency=440:duration=1",
                        "-c:v",
                        "mpeg4",
                        "-c:a",
                        "aac",
                        "-shortest"
                    ])
                    .arg(&video)
                    .status()
                    .unwrap()
                    .success()
            );
            fs::read(video).unwrap()
        } else {
            let mut bytes = b"RIFF".to_vec();
            bytes.extend(32036u32.to_le_bytes());
            bytes.extend(b"WAVEfmt ");
            bytes.extend(16u32.to_le_bytes());
            bytes.extend(1u16.to_le_bytes());
            bytes.extend(1u16.to_le_bytes());
            bytes.extend(16000u32.to_le_bytes());
            bytes.extend(32000u32.to_le_bytes());
            bytes.extend(2u16.to_le_bytes());
            bytes.extend(16u16.to_le_bytes());
            bytes.extend(b"data");
            bytes.extend(32000u32.to_le_bytes());
            bytes.resize(32044, 0);
            bytes
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let done = std::sync::Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let server = std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = [0u8; 8192];
                let len = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..len]);
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let (mime, body) = match path {
                    "/fixture.mp4" | "/fixture.wav" => (if with_media { "video/mp4" } else { "audio/wav" }, media.clone()),
                    "/sub.vtt" => ("text/vtt", b"WEBVTT\n\n00:00:00.000 --> 00:00:01.000\nLocal fixture captions\n".to_vec()),
                    "/podcast.xml" => ("application/rss+xml", format!(r#"<rss version="2.0"><channel><title>Feed</title><item><title>First episode</title><enclosure url="http://{address}/fixture.mp4" type="audio/mp4"/></item><item><title>Second episode</title><enclosure url="http://{address}/must-not-fetch.mp4" type="audio/mp4"/></item></channel></rss>"#).into_bytes()),
                    "/must-not-fetch.mp4" => panic!("feed requested a second episode"),
                    _ => ("text/html", format!(r#"<!doctype html><title>Local fixture</title><video controls src="/fixture.{}">{}</video>"#, if with_media { "mp4" } else { "wav" }, if path == "/subtitles" { r#"<track kind="subtitles" src="/sub.vtt" srclang="en" label="English">"# } else { "" }).into_bytes()),
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                if !request.starts_with("HEAD ") {
                    let _ = stream.write_all(&body);
                }
            }
        });
        let result = std::panic::catch_unwind(|| {
            let library =
                Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library")))
                    .unwrap();
            let cancelled = AtomicBool::new(false);
            let request = Request {
                url: format!("http://{address}/subtitles"),
                cookie: None,
                language: "en".into(),
            };
            let Downloaded::Note(meeting) =
                download_with_tools(&library, &request, &binary, None, &cancelled, &mut |_| {})
                    .unwrap()
            else {
                panic!("expected subtitle note")
            };
            assert_eq!(
                library.transcript(&meeting).unwrap().unwrap().segments[0].text,
                "Local fixture captions"
            );
            assert!(library.notes(&meeting).unwrap().is_empty());
            assert!(!meeting.has_system_track);
            if !with_media {
                return;
            }
            let request = Request {
                url: format!("http://{address}/audio"),
                cookie: None,
                language: "en".into(),
            };
            let Downloaded::Audio { id, .. } = download_with_tools(
                &library,
                &request,
                &binary,
                Some(&ffmpeg),
                &cancelled,
                &mut |_| {},
            )
            .unwrap() else {
                panic!("expected staged audio")
            };
            assert_eq!(library.list_all_meetings().unwrap().len(), 1);
            let info = getnotic_audio::read_info(&staged_audio_path(library.paths(), id)).unwrap();
            assert_eq!((info.sample_rate, info.channels), (16_000, 1));
            assert!(info.duration_seconds() > 0.9);
            let feed = Request {
                url: format!("http://{address}/podcast.xml"),
                cookie: None,
                language: "en".into(),
            };
            let Downloaded::Audio { id, title } = download_with_tools(
                &library,
                &feed,
                &binary,
                Some(&ffmpeg),
                &cancelled,
                &mut |_| {},
            )
            .unwrap() else {
                panic!("expected staged episode audio")
            };
            assert_eq!(title, "First episode");
            assert!(staged_audio_path(library.paths(), id).is_file());
            let destination = dir.path().join("export.mp4");
            let mut progress = Vec::new();
            save_video(
                library.paths(),
                &request,
                &destination,
                &cancelled,
                &mut |p| progress.push(p),
            )
            .unwrap();
            assert!(
                progress
                    .iter()
                    .any(|p| matches!(p, Progress::MediaPercent(_)))
            );
            assert!(fs::metadata(&destination).unwrap().len() > 0);
            let original = fs::read(&destination).unwrap();
            assert!(
                save_video(
                    library.paths(),
                    &request,
                    &destination,
                    &cancelled,
                    &mut |_| {}
                )
                .is_err()
            );
            assert_eq!(fs::read(&destination).unwrap(), original);
        });
        done.store(true, Ordering::Relaxed);
        server.join().unwrap();
        result.unwrap();
    }

    #[cfg(unix)]
    fn fake_downloader(dir: &Path, subtitles: bool, auth: bool) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        for name in ["ffmpeg", "ffprobe"] {
            let helper = dir.join(name);
            fs::write(&helper, "#!/bin/sh\nexit 0\n").unwrap();
            fs::set_permissions(helper, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let path = dir.join("yt-dlp");
        let metadata = if subtitles {
            r#"{"title":"A local note","subtitles":{"en":[{"ext":"vtt"}]}}"#
        } else {
            r#"{"title":"Audio note"}"#
        };
        let script = format!(
            r#"#!/bin/sh
printf '%s\n' "$@" >> "$0.log"
case "$*" in
  *--dump-single-json*)
    if [ '{auth}' = true ]; then printf 'Sign in to confirm' >&2; exit 1; fi
    printf '%s' '{metadata}'; exit 0;;
esac
while [ "$#" -gt 0 ]; do
  if [ "$1" = -o ]; then shift; target="$1"; fi
  shift
done
if [ '{subtitles}' = true ]; then
  target="${{target%%.%(ext)s}}.en.vtt"
  printf 'WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nA subtitle note\n' > "$target"
else
  target="${{target%%.%(ext)s}}.wav"
  dd if=/dev/zero of="$target" bs=64 count=1 2>/dev/null
fi
"#
        );
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn subtitles_create_a_local_note_without_ffmpeg_or_audio_and_clean_staging() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library"))).unwrap();
        let binary = fake_downloader(dir.path(), true, false);
        let request = Request {
            url: "https://example.com/video".into(),
            cookie: None,
            language: "en".into(),
        };
        let mut stages = Vec::new();
        let Downloaded::Note(meeting) = download_with_tools(
            &library,
            &request,
            &binary,
            None,
            &AtomicBool::new(false),
            &mut |p| stages.push(p),
        )
        .unwrap() else {
            panic!("expected subtitle note")
        };
        assert!(meeting.getnotic_meeting_id().is_none());
        assert_eq!(meeting.app_name, APP_NAME);
        assert!(library.notes(&meeting).unwrap().is_empty());
        assert_eq!(
            library.transcript(&meeting).unwrap().unwrap().segments[0].text,
            "A subtitle note"
        );
        assert!(!meeting.has_system_track);
        assert!(!stages.iter().any(|s| matches!(s, Progress::Audio)));
        assert!(library.meeting_dir(&meeting).join("source.vtt").is_file());
        let calls = fs::read_to_string(dir.path().join("yt-dlp.log")).unwrap();
        assert!(!calls.contains("--cookies-from-browser"));
        assert!(!calls.contains("--audio-format"));
        assert!(fs::read_dir(library.paths().root()).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".link-download-")
        }));
        // A subtitle note requires no speech model and does not download again.
        transcribe(
            &library,
            &meeting,
            &Settings::default(),
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join("yt-dlp.log")).unwrap(),
            calls
        );
    }

    #[cfg(unix)]
    #[test]
    fn subtitle_download_persists_translation_and_summary_without_asr_or_remote_models() {
        let dir = tempfile::tempdir().unwrap();
        let paths = getnotic_core::LibraryPaths::new(dir.path().join("library"));
        let library = Library::open(paths.clone()).unwrap();
        let binary = fake_downloader(dir.path(), true, false);
        let Downloaded::Note(meeting) = download_with_tools(
            &library,
            &Request {
                url: "https://example.com/video".into(),
                cookie: None,
                language: "en".into(),
            },
            &binary,
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap() else {
            panic!("expected subtitle note")
        };
        let settings = Settings {
            auto_summarize: true,
            live_translation: false,
            live_source_language: "zh".into(),
            live_target_language: "en".into(),
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            ..Default::default()
        };
        // The chosen subtitle language, not the microphone picker, controls translation.
        transcribe(
            &library,
            &meeting,
            &settings,
            Some("zh"),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        let transcript = library.transcript(&meeting).unwrap().unwrap();
        assert_eq!(
            transcript.download_translation_target.as_deref(),
            Some("zh")
        );
        let options = transcript.local_translation.as_ref().unwrap();
        assert_eq!(options.source_language, "en");
        assert_eq!(options.target_language, "zh");
        assert_eq!(options.pending.len(), 1);
        assert_eq!(options.pending[0].text, "A subtitle note");
        assert_eq!(options.pending[0].start, transcript.segments[0].start);
        let job = library.job(meeting.id).unwrap().unwrap();
        assert!(!job.transcribe && job.summarize);
        assert_eq!(job.attempts, 0);
        let local = local_settings(&meeting, settings.clone());
        assert_eq!(local.summarizer_backend, SummarizerBackend::BuiltIn);
        // Repeated finish/retry must not duplicate tasks or rewrite the original transcript.
        transcribe(
            &library,
            &meeting,
            &settings,
            None,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(library.transcript(&meeting).unwrap().unwrap(), transcript);
        drop(library);
        let library = Library::open(paths).unwrap();
        assert_eq!(library.pending_jobs().unwrap().len(), 1);
        assert_eq!(library.transcript(&meeting).unwrap().unwrap(), transcript);
    }

    #[test]
    fn existing_downloads_prepare_translation_on_manual_retry_and_respect_language_and_toggles() {
        for (source, target, translate, summarize, download_target, expected_pending) in [
            ("en-GB", "en", true, true, None, false),
            ("en", "zh", false, false, None, false),
            ("en", "zh", true, false, None, true),
            ("auto", "zh", true, true, None, true),
            ("en", "zh", true, true, Some(""), false),
            ("zh-Hans", "en", true, false, Some("zh"), false),
            ("en", "en", false, false, Some("ja"), true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let library = Library::open(getnotic_core::LibraryPaths::new(dir.path())).unwrap();
            let meeting = library
                .create_meeting("existing download", APP_NAME, chrono::Utc::now())
                .unwrap();
            let text = getnotic_core::Segment {
                start: 1.0,
                end: 2.0,
                speaker: "unknown".into(),
                text: "hello".into(),
                confidence: None,
                timing_precision: None,
                attribution: None,
            };
            library
                .save_transcript(
                    &meeting,
                    &Transcript {
                        segments: vec![text],
                        ..Default::default()
                    },
                )
                .unwrap();
            let settings = Settings {
                transcription_language: source.into(),
                live_target_language: target.into(),
                live_translation: translate,
                auto_summarize: summarize,
                ..Default::default()
            };
            assert_eq!(
                prepare_translation(&library, &meeting, &settings, download_target).unwrap(),
                expected_pending
            );
            let transcript = library.transcript(&meeting).unwrap().unwrap();
            assert_eq!(
                transcript.download_translation_target.as_deref(),
                download_target
            );
            if let Some(options) = transcript.local_translation {
                assert_eq!(options.target_language, download_target.unwrap_or(target));
            }
            // The durable pipeline receives no dialog state, including when a summary is retried.
            queue_processing(&library, &meeting, &settings, None).unwrap();
            let job = library.job(meeting.id).unwrap();
            assert_eq!(job.is_some(), summarize || expected_pending);
            if let Some(job) = job {
                assert_eq!(job.summarize, summarize);
                assert!(!job.transcribe);
            }
        }
    }

    #[test]
    fn cancelled_subtitle_processing_does_not_queue_new_work() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(getnotic_core::LibraryPaths::new(dir.path())).unwrap();
        let meeting = library
            .create_meeting("cancelled", APP_NAME, chrono::Utc::now())
            .unwrap();
        library
            .save_transcript(&meeting, &Transcript::default())
            .unwrap();
        assert!(
            transcribe(
                &library,
                &meeting,
                &Settings::default(),
                Some("zh"),
                &AtomicBool::new(true),
                &mut |_| {}
            )
            .is_err()
        );
        assert!(library.job(meeting.id).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn auth_failure_waits_for_consent_and_audio_failure_preserves_the_download() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library"))).unwrap();
        let binary = fake_downloader(dir.path(), false, true);
        let request = Request {
            url: "https://example.com/video".into(),
            cookie: None,
            language: "en".into(),
        };
        let cancelled = AtomicBool::new(false);
        let result =
            download_with_tools(&library, &request, &binary, None, &cancelled, &mut |_| {});
        assert_eq!(
            result.unwrap_err().downcast_ref::<Failure>(),
            Some(&Failure::Authentication)
        );
        assert!(library.list_meetings().unwrap().is_empty());
        assert!(
            !fs::read_to_string(dir.path().join("yt-dlp.log"))
                .unwrap()
                .contains("--cookies-from-browser")
        );
        fake_downloader(dir.path(), false, false);
        let result =
            download_with_tools(&library, &request, &binary, None, &cancelled, &mut |_| {});
        assert_eq!(
            result.unwrap_err().downcast_ref::<Failure>(),
            Some(&Failure::MissingFfmpeg)
        );
        let Downloaded::Audio { id, title } = download_with_tools(
            &library,
            &request,
            &binary,
            Some(&dir.path().join("ffmpeg")),
            &cancelled,
            &mut |_| {},
        )
        .unwrap() else {
            panic!("expected staged audio")
        };
        let settings = Settings::default();
        let calls = fs::read_to_string(dir.path().join("yt-dlp.log")).unwrap();
        for _ in 0..2 {
            let result =
                transcribe_staged(&library, id, &title, &settings, &cancelled, &mut |_| {});
            assert_eq!(
                result.unwrap_err().downcast_ref::<Failure>(),
                Some(&Failure::MissingModel)
            );
            assert!(staged_audio_path(library.paths(), id).is_file());
            assert!(library.list_all_meetings().unwrap().is_empty());
        }
        assert_eq!(
            fs::read_to_string(dir.path().join("yt-dlp.log")).unwrap(),
            calls
        );
    }

    #[test]
    fn unicode_titles_fit_the_filesystem_without_losing_the_display_title() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library"))).unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        let title = "字幕".repeat(120);
        let transcript = Transcript {
            engine: "test".into(),
            segments: vec![getnotic_core::Segment {
                start: 0.,
                end: 1.,
                speaker: "unknown".into(),
                text: "Hello".into(),
                confidence: None,
                timing_precision: None,
                attribution: None,
            }],
            ..Default::default()
        };
        let meeting = save_download(
            &library,
            &title,
            &source,
            Some(&transcript),
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(meeting.title, title);
        assert_eq!(library.transcript(&meeting).unwrap(), Some(transcript));
        assert!(library.notes(&meeting).unwrap().is_empty());
    }

    #[test]
    fn downloaded_audio_without_transcript_does_not_publish_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library"))).unwrap();
        let audio = dir.path().join("audio.wav");
        fs::write(&audio, b"fixture").unwrap();
        let cancel = AtomicBool::new(false);
        assert!(
            save_download(
                &library,
                "Unfinished",
                dir.path(),
                None,
                Some(&audio),
                &cancel
            )
            .is_err()
        );
        assert!(
            save_download(
                &library,
                "Unfinished",
                dir.path(),
                Some(&Transcript::default()),
                Some(&audio),
                &cancel
            )
            .is_err()
        );
        assert!(library.list_all_meetings().unwrap().is_empty());
        assert!(audio.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn broken_ffmpeg_prompts_for_repair_before_downloading_audio() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let library =
            Library::open(getnotic_core::LibraryPaths::new(dir.path().join("library"))).unwrap();
        let binary = fake_downloader(dir.path(), false, false);
        let ffmpeg = dir.path().join("ffmpeg");
        fs::write(&ffmpeg, "#!/bin/sh\nexit 1\n").unwrap();
        fs::set_permissions(&ffmpeg, fs::Permissions::from_mode(0o700)).unwrap();
        let request = Request {
            url: "https://example.com/video".into(),
            cookie: None,
            language: "en".into(),
        };
        let result = download_with_tools(
            &library,
            &request,
            &binary,
            Some(&ffmpeg),
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!(
            result.unwrap_err().downcast_ref::<Failure>(),
            Some(&Failure::MissingFfmpeg)
        );
        assert!(
            !fs::read_to_string(dir.path().join("yt-dlp.log"))
                .unwrap()
                .contains("--audio-format")
        );
    }

    #[test]
    fn urls_cannot_be_options_files_credentials_or_multiple_links() {
        for value in [
            "--exec=anything",
            "file:///tmp/a",
            "https://a.test https://b.test",
            "https://user:pass@a.test",
            "https://a.test\n",
        ] {
            assert!(validate_url(value).is_err(), "{value}");
        }
        assert!(validate_url("https://example.com/watch?v=a&list=b").is_ok());
    }
    #[test]
    fn cookies_are_opt_in_and_user_config_plugins_are_disabled() {
        let command = base_command(Path::new("yt-dlp"), None, None);
        let args: Vec<_> = command.get_args().map(|s| s.to_string_lossy()).collect();
        assert!(args.contains(&"--ignore-config".into()));
        assert!(args.contains(&"--no-plugin-dirs".into()));
        assert!(!args.contains(&"--cookies-from-browser".into()));
        let command = base_command(Path::new("yt-dlp"), Some("chrome:Profile 1"), None);
        let args: Vec<_> = command.get_args().map(|s| s.to_string_lossy()).collect();
        assert!(
            args.windows(2)
                .any(|p| p == ["--cookies-from-browser", "chrome:Profile 1"])
        );

        let request = Request {
            url: "https://example.test".into(),
            cookie: None,
            language: "en".into(),
        };
        let command = download_command(
            Path::new("yt-dlp"),
            &request,
            None,
            Some(Path::new("site.txt")),
        );
        let args: Vec<_> = command.get_args().collect();
        assert!(args.windows(2).any(|p| p == ["--cookies", "site.txt"]));
        assert!(!args.iter().any(|arg| *arg == "--cookies-from-browser"));
        assert_eq!(
            site_cookie_error(Failure::Authentication.into(), true).downcast_ref(),
            Some(&Failure::SiteCookiesRejected)
        );
    }
    #[test]
    fn only_access_failures_request_browser_authorization() {
        assert_eq!(
            classify_error("Sign in to confirm you're not a bot"),
            Failure::Authentication
        );
        for error in ["timed out", "Unsupported URL", "HTTP Error 500"] {
            assert_eq!(classify_error(error), Failure::Download);
        }
        assert_eq!(
            classify_error("Failed to decrypt cookies"),
            Failure::Browser
        );
    }
    #[test]
    fn local_links_cannot_inherit_remote_processing() {
        let meeting = Meeting::new("test", APP_NAME, chrono::Utc::now(), "test");
        let mut settings = Settings {
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            apple_live_transcription: true,
            ..Settings::default()
        };
        settings.transcription_config.default = TranscriptionProviderConfig::Remote {
            provider: getnotic_core::settings::RemoteTranscriptionProvider::Deepgram,
            model: "remote".into(),
            base_url: "https://example.com".into(),
        };
        let models = transcription_models(&settings);
        assert!(models.contains(&settings.transcription_model));
        for model in getnotic_speech::models::diarization_models() {
            assert!(models.iter().any(|id| id == model.id));
        }
        let settings = local_settings(&meeting, settings);
        assert_eq!(models, transcription_models(&settings));
        assert_eq!(settings.summarizer_backend, SummarizerBackend::BuiltIn);
        assert!(matches!(
            settings.transcription_config.default,
            TranscriptionProviderConfig::Local { .. }
        ));
    }
    #[cfg(unix)]
    #[test]
    fn cancellation_stops_helper_process_group() {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            flag.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let result = run(
            "test_cancellation",
            Command::new("/bin/sh").args(["-c", "sleep 20 & wait"]),
            &cancel,
        );
        handle.join().unwrap();
        assert_eq!(
            result.unwrap_err().downcast_ref::<Failure>(),
            Some(&Failure::Cancelled)
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
