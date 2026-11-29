use super::{Progress, binary_name, checked, executable, run, usable_executable, verify_ffmpeg};
use anyhow::{Context as _, Result, ensure};
use getnotic_ai::download::{DownloadSpec, download, extract_archive};
use getnotic_core::LibraryPaths;
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crate::{BackgroundItem, BackgroundKind, DownloadUpdate, EngineEvent, Shared};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Tool {
    YtDlp,
    Ffmpeg,
    Deno,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolStatus {
    AppManaged,
    SystemProvided,
    UpdateRequired,
    Missing,
}

struct Asset(&'static str, u64, &'static str);

const YTDLP: &str = "https://github.com/yt-dlp/yt-dlp/releases/download/2026.10.26";
const MAC_FFMPEG: &str = "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1";
const BTBN: &str =
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-11-21-12-37";
const DENO: &str = "https://github.com/denoland/deno/releases/download/v2.9.8";

impl Tool {
    pub const ALL: [Self; 3] = [Self::YtDlp, Self::Ffmpeg, Self::Deno];

    pub const fn resource_id(self) -> &'static str {
        match self {
            Self::YtDlp => "tool:yt-dlp",
            Self::Ffmpeg => "tool:ffmpeg",
            Self::Deno => "tool:deno",
        }
    }

    pub fn from_resource_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.resource_id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "FFmpeg + ffprobe",
            Self::Deno => "Deno",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::YtDlp => "yt-dlp",
            Self::Ffmpeg => "ffmpeg",
            Self::Deno => "deno",
        }
    }

    fn release(self) -> (&'static str, &'static [Asset]) {
        match (self, std::env::consts::OS, std::env::consts::ARCH) {
            (Self::YtDlp, "macos", "x86_64" | "aarch64") => (
                YTDLP,
                &[Asset(
                    "yt-dlp_macos",
                    37466304,
                    "0f922c15ccc0b83eefa1c8bc9104e434318c4bf16e408e1ee93b7745a6efe0aa",
                )],
            ),
            (Self::YtDlp, "windows", "x86_64") => (
                YTDLP,
                &[Asset(
                    "yt-dlp.exe",
                    23575744,
                    "f5389d3698ecde4ef06f4e6b1ce0294fe9ac1396228c8990b8d3416d6d177a7d",
                )],
            ),
            (Self::YtDlp, "windows", "aarch64") => (
                YTDLP,
                &[Asset(
                    "yt-dlp_arm64.exe",
                    22809590,
                    "0066dbac3c124028e2dcae2a197fccee33cd91f456313d24f7af89fd54590e98",
                )],
            ),
            (Self::YtDlp, "linux", "x86_64") => (
                YTDLP,
                &[Asset(
                    "yt-dlp_linux",
                    41166968,
                    "767ba9dce7052aa196f8b12652f433d76de128ba168966fa84b6394d5e6c6795",
                )],
            ),
            (Self::YtDlp, "linux", "aarch64") => (
                YTDLP,
                &[Asset(
                    "yt-dlp_linux_aarch64",
                    40789792,
                    "e87e9533e89fe5889abaa21f5114dfe7756d6aa6219b83551add04d48b18e483",
                )],
            ),
            (Self::Deno, "macos", "aarch64") => (
                DENO,
                &[Asset(
                    "deno-aarch64-apple-darwin.zip",
                    38770795,
                    "9f0bf660393da2eaff044cdc7444cb08c73f235849b61d224d825a194ce7c98e",
                )],
            ),
            (Self::Deno, "macos", "x86_64") => (
                DENO,
                &[Asset(
                    "deno-x86_64-apple-darwin.zip",
                    42797031,
                    "4b2f5edd2639b7470f034238b321d7002d8dfb4726d8558f52c17afac370eb2c",
                )],
            ),
            (Self::Deno, "windows", "aarch64") => (
                DENO,
                &[Asset(
                    "deno-aarch64-pc-windows-msvc.zip",
                    41163152,
                    "b413b92b735b50c198e8fe3b85af1aa50e29d5f72e229aab701d132286e14cef",
                )],
            ),
            (Self::Deno, "windows", "x86_64") => (
                DENO,
                &[Asset(
                    "deno-x86_64-pc-windows-msvc.zip",
                    42917472,
                    "cba84b26e0df5ae7f74fc66b86a95b866872a86292ebd84fa1e959927edd93bf",
                )],
            ),
            (Self::Deno, "linux", "aarch64") => (
                DENO,
                &[Asset(
                    "deno-aarch64-unknown-linux-gnu.zip",
                    40120596,
                    "d49596c20b9788cf8f5d8ddf644103d4bde56ed239753f0bdb92ba9361d51905",
                )],
            ),
            (Self::Deno, "linux", "x86_64") => (
                DENO,
                &[Asset(
                    "deno-x86_64-unknown-linux-gnu.zip",
                    41963064,
                    "e890975bc2549807bbcc0b584ffafda72cc7c93349dd99c80483dd784f6c4609",
                )],
            ),
            (Self::Ffmpeg, "macos", "aarch64") => (
                MAC_FFMPEG,
                &[
                    Asset(
                        "ffmpeg-darwin-arm64",
                        45568216,
                        "a90e3db6a3fd35f6074b013f948b1aa45b31c6375489d39e572bea3f18336584",
                    ),
                    Asset(
                        "ffprobe-darwin-arm64",
                        45528808,
                        "bb2db6f5d8cef919da12fbf592119a987202a8c060a886f3cab091f9cab90b64",
                    ),
                ],
            ),
            (Self::Ffmpeg, "macos", "x86_64") => (
                MAC_FFMPEG,
                &[
                    Asset(
                        "ffmpeg-darwin-x64",
                        78862176,
                        "ebdddc936f61e14049a2d4b549a412b8a40deeff6540e58a9f2a2da9e6b18894",
                    ),
                    Asset(
                        "ffprobe-darwin-x64",
                        78780408,
                        "fa3add0ce901f7241abe0dfc0155d958fc834aca3f8ce61f87cc712ae669c1e0",
                    ),
                ],
            ),
            (Self::Ffmpeg, "windows", "x86_64") => (
                BTBN,
                &[Asset(
                    "ffmpeg-n8.1.3-39-g660b5aa7db-win64-gpl-8.1.zip",
                    197396675,
                    "bac21c7550d0daee47ab58f19e93d285fdb040c95252e63d18c36978a131f1ca",
                )],
            ),
            (Self::Ffmpeg, "windows", "aarch64") => (
                BTBN,
                &[Asset(
                    "ffmpeg-n8.1.3-39-g660b5aa7db-winarm64-gpl-8.1.zip",
                    137859255,
                    "031c5fa988c7f5bed8b9dd6c807f03e626133bcb15775553cc785ceffd93c712",
                )],
            ),
            (Self::Ffmpeg, "linux", "x86_64") => (
                BTBN,
                &[Asset(
                    "ffmpeg-n8.1.3-39-g660b5aa7db-linux64-gpl-8.1.tar.xz",
                    152916112,
                    "85d6d2c617fa4e2bee9ea105b5532c66ac866ada0a9a650a088e6fb096c7eeff",
                )],
            ),
            (Self::Ffmpeg, "linux", "aarch64") => (
                BTBN,
                &[Asset(
                    "ffmpeg-n8.1.3-39-g660b5aa7db-linuxarm64-gpl-8.1.tar.xz",
                    128376536,
                    "d221332b645f15bdef4900948ed509417d68e3f4c07fd6453426c8aa3e99a0ea",
                )],
            ),
            _ => ("", &[]),
        }
    }

    pub fn download_bytes(self) -> u64 {
        self.release().1.iter().map(|asset| asset.1).sum()
    }

    pub fn version(self) -> &'static str {
        self.release().0.rsplit('/').next().unwrap_or_default()
    }

    fn directory(self, paths: &LibraryPaths) -> PathBuf {
        let (release, _) = self.release();
        paths.runtimes_dir().join("link-download").join(format!(
            "{}-{}-{}",
            self.name(),
            release.rsplit('/').next().unwrap_or_default(),
            std::env::consts::ARCH
        ))
    }

    fn binaries(self) -> &'static [&'static str] {
        match self {
            Self::YtDlp => &["yt-dlp"],
            Self::Ffmpeg => &["ffmpeg", "ffprobe"],
            Self::Deno => &["deno"],
        }
    }
}

pub fn status(paths: &LibraryPaths, tool: Tool) -> ToolStatus {
    let current = tool.directory(paths);
    if tool.download_bytes() != 0
        && tool
            .binaries()
            .iter()
            .all(|name| usable_executable(&current.join(binary_name(name))))
    {
        return ToolStatus::AppManaged;
    }
    if managed_directories(paths, tool).next().is_some() {
        return ToolStatus::UpdateRequired;
    }
    if executable(tool.name()).is_some() {
        return ToolStatus::SystemProvided;
    }
    ToolStatus::Missing
}

pub fn remove_tool(paths: &LibraryPaths, tool: Tool) -> Result<()> {
    for directory in managed_directories(paths, tool).collect::<Vec<_>>() {
        fs::remove_dir_all(&directory)
            .with_context(|| format!("removing {}", directory.display()))?;
    }
    Ok(())
}

fn managed_directories(paths: &LibraryPaths, tool: Tool) -> impl Iterator<Item = PathBuf> {
    let parent = paths.runtimes_dir().join("link-download");
    let prefix = format!("{}-", tool.name());
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(move |path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
}

#[derive(Clone)]
pub(crate) struct ToolManager {
    shared: Arc<Shared>,
    active: Arc<Mutex<HashMap<Tool, Arc<AtomicBool>>>>,
}

impl ToolManager {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn install(&self, tool: Tool) {
        let this = self.clone();
        std::thread::spawn(move || this.install_blocking(tool));
    }

    pub(crate) fn cancel(&self, tool: Tool) {
        if let Some(cancel) = self.active.lock().get(&tool) {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(crate) fn delete(&self, tool: Tool) {
        if self.active.lock().contains_key(&tool) {
            self.shared.error(getnotic_i18n::format(
                "Cannot remove {name} while it is downloading.",
                &[("name", tool.label().to_string())],
            ));
            return;
        }
        match remove_tool(self.shared.library.paths(), tool) {
            Ok(()) => self.shared.message(getnotic_i18n::format(
                "{name} removed.",
                &[("name", tool.label().to_string())],
            )),
            Err(error) => self.shared.error(getnotic_i18n::format(
                "Could not remove {name}: {error}",
                &[
                    ("name", tool.label().to_string()),
                    ("error", format!("{error:#}")),
                ],
            )),
        }
    }

    fn install_blocking(&self, tool: Tool) {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock();
            if active.contains_key(&tool) {
                return;
            }
            active.insert(tool, cancel.clone());
        }
        let id = tool.resource_id();
        let shared = self.shared.clone();
        let result = install_tool(
            self.shared.library.paths(),
            tool,
            &cancel,
            &mut |progress| {
                let Progress::Installing(_, done, total) = progress else {
                    return;
                };
                let fraction = if total == 0 {
                    0.0
                } else {
                    done as f32 / total as f32
                };
                shared.set_background(BackgroundItem {
                    id: format!("download:{id}"),
                    kind: BackgroundKind::Download,
                    title: getnotic_i18n::format(
                        "Downloading {name}…",
                        &[("name", tool.label().to_string())],
                    ),
                    detail: format!("{:.0}%", fraction * 100.0),
                    progress: Some(fraction),
                });
                shared.emit(EngineEvent::Download(DownloadUpdate {
                    id: id.to_string(),
                    done_bytes: done,
                    total_bytes: total,
                    finished: false,
                    error: None,
                }));
            },
        );
        self.active.lock().remove(&tool);
        self.shared.clear_background(&format!("download:{id}"));
        let error = result.as_ref().err().map(|error| format!("{error:#}"));
        self.shared.emit(EngineEvent::Download(DownloadUpdate {
            id: id.to_string(),
            done_bytes: 0,
            total_bytes: 0,
            finished: result.is_ok(),
            error,
        }));
        if let Err(error) = result
            && !cancel.load(Ordering::Relaxed)
        {
            self.shared.error(getnotic_i18n::format(
                "Downloading {name} failed: {error}",
                &[
                    ("name", tool.label().to_string()),
                    ("error", format!("{error:#}")),
                ],
            ));
        }
    }
}

pub(super) fn resolve(paths: &LibraryPaths, tool: Tool) -> Option<PathBuf> {
    let dir = tool.directory(paths);
    if tool.download_bytes() != 0
        && tool
            .binaries()
            .iter()
            .all(|name| usable_executable(&dir.join(binary_name(name))))
    {
        return Some(dir.join(binary_name(tool.name())));
    }
    executable(tool.name())
}

pub fn install_tool(
    paths: &LibraryPaths,
    tool: Tool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<()> {
    let (release, assets) = tool.release();
    ensure!(
        !assets.is_empty(),
        "{}",
        getnotic_i18n::tr("In-app installation is unavailable on this platform.")
    );
    let target = tool.directory(paths);
    let parent = target.parent().unwrap();
    fs::create_dir_all(parent)?;
    let name = target.file_name().unwrap().to_string_lossy();
    let previous = parent.join(format!(".{name}.previous"));
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(parent.join(format!(".{name}.lock")))?;
    loop {
        checked(cancel)?;
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(100)),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    if previous.try_exists()? {
        if target.try_exists()? {
            fs::remove_dir_all(&previous)?;
        } else {
            fs::rename(&previous, &target)?;
        }
    }
    let stage = tempfile::tempdir_in(parent)?;
    let ready = stage.path().join("ready");
    fs::create_dir(&ready)?;
    let total = tool.download_bytes();
    let mut offset = 0;
    progress(Progress::Installing(tool, 0, total));
    for Asset(name, size, sha256) in assets {
        let archive = stage.path().join(name);
        download(
            &DownloadSpec {
                url: format!("{release}/{name}"),
                sha256: (*sha256).into(),
                size: *size,
                dest: archive.clone(),
            },
            cancel,
            &mut |done, _| progress(Progress::Installing(tool, offset + done, total)),
        )?;
        offset += size;
        if let Some(folder) = name
            .strip_suffix(".zip")
            .or_else(|| name.strip_suffix(".tar.xz"))
        {
            let unpacked = stage.path().join("unpacked");
            extract_archive(&archive, &unpacked)?;
            for name in tool.binaries() {
                let filename = binary_name(name);
                let source = if tool == Tool::Ffmpeg {
                    unpacked.join(folder).join("bin")
                } else {
                    unpacked.clone()
                };
                fs::rename(source.join(&filename), ready.join(&filename))
                    .with_context(|| format!("extracting {filename}"))?;
            }
        } else {
            let name = if name.starts_with("ffprobe-") {
                "ffprobe"
            } else {
                tool.name()
            };
            fs::rename(archive, ready.join(binary_name(name)))?;
        }
    }
    #[cfg(unix)]
    for name in tool.binaries() {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(
            ready.join(binary_name(name)),
            fs::Permissions::from_mode(0o755),
        )?;
    }
    match tool {
        Tool::YtDlp => {
            run(
                "verify_ytdlp",
                Command::new(ready.join(binary_name("yt-dlp"))).args([
                    "--ignore-config",
                    "--no-plugin-dirs",
                    "--version",
                ]),
                cancel,
            )
            .context("The downloaded yt-dlp could not run")?;
        }
        Tool::Ffmpeg => verify_ffmpeg(&ready.join(binary_name("ffmpeg")), cancel)
            .context("The downloaded FFmpeg tools could not run")?,
        Tool::Deno => {
            run(
                "verify_deno",
                Command::new(ready.join(binary_name("deno"))).arg("--version"),
                cancel,
            )
            .context("The downloaded Deno could not run")?;
        }
    }
    checked(cancel)?;
    publish(&ready, &target, &previous)?;
    Ok(())
}

fn publish(ready: &Path, target: &Path, previous: &Path) -> Result<()> {
    let had_previous = target.try_exists()?;
    if had_previous {
        fs::rename(target, &previous)?;
    }
    if let Err(error) = fs::rename(ready, target) {
        if had_previous {
            fs::rename(previous, target).context("restoring the previous tool")?;
        }
        return Err(error).context("activating verified download tools");
    }
    if had_previous {
        let _ = fs::remove_dir_all(previous);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_ids_are_stable_and_unique() {
        let ids = Tool::ALL.map(Tool::resource_id);
        assert_eq!(ids, ["tool:yt-dlp", "tool:ffmpeg", "tool:deno"]);
        assert_eq!(Tool::from_resource_id(ids[1]), Some(Tool::Ffmpeg));
        assert_eq!(Tool::from_resource_id("model:qwen"), None);
    }

    #[test]
    fn app_managed_tools_can_be_detected_and_removed() {
        let temporary = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(temporary.path());
        let tool = Tool::Ffmpeg;
        let directory = tool.directory(&paths);
        fs::create_dir_all(&directory).unwrap();
        for name in tool.binaries() {
            let path = directory.join(binary_name(name));
            fs::write(&path, "tool").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        assert_eq!(status(&paths, tool), ToolStatus::AppManaged);
        remove_tool(&paths, tool).unwrap();
        assert!(!directory.exists());
        assert_ne!(status(&paths, tool), ToolStatus::AppManaged);
    }

    #[test]
    fn failed_activation_restores_the_previous_tool() {
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("active");
        let previous = temporary.path().join("previous");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("tool"), "old").unwrap();
        assert!(publish(&temporary.path().join("missing"), &target, &previous).is_err());
        assert_eq!(fs::read_to_string(target.join("tool")).unwrap(), "old");
        assert!(!previous.exists());
    }

    #[test]
    #[ignore = "downloads pinned tools from GitHub into an isolated temporary library"]
    fn installs_and_executes_pinned_link_tools() {
        let temporary = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(temporary.path());
        for tool in [Tool::YtDlp, Tool::Ffmpeg, Tool::Deno] {
            install_tool(&paths, tool, &AtomicBool::new(false), &mut |_| {}).unwrap();
            assert_eq!(
                resolve(&paths, tool).unwrap().parent(),
                Some(tool.directory(&paths).as_path())
            );
        }
    }
}
