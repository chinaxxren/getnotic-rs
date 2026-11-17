//! Cookie source discovery, called only after the user authorizes browser access.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Debug)]
pub struct BrowserProfile {
    pub browser: &'static str,
    pub path: Option<PathBuf>,
}

impl BrowserProfile {
    pub fn cookie_argument(&self) -> String {
        match &self.path {
            Some(path) => format!("{}:{}", self.browser, path.display()),
            None => self.browser.into(),
        }
    }
}

pub fn default_profile() -> Result<BrowserProfile> {
    let identity = default_identity()?.to_ascii_lowercase();
    let browser = browser_name(&identity)
        .context("The default browser is not supported for cookie access.")?;
    if browser == "safari" {
        let home = PathBuf::from(std::env::var_os("HOME").context("Home folder unavailable.")?);
        return Ok(BrowserProfile {
            browser,
            path: Some(safari_profile(&home)?),
        });
    }
    let root = profile_root(browser)
        .context("The default browser's profile folder could not be found.")?;
    let path = if browser == "firefox" {
        firefox_profile(&root)?
    } else {
        chromium_profile(&root)?
    };
    ensure!(
        path.is_dir(),
        "The browser's most recently used profile is unavailable."
    );
    Ok(BrowserProfile {
        browser,
        path: Some(path),
    })
}

fn browser_name(identity: &str) -> Option<&'static str> {
    // Match the OS handler identity, never inspect another browser's profiles.
    if identity.contains("firefox") {
        Some("firefox")
    } else if identity.contains("brave") {
        Some("brave")
    } else if identity.contains("msedge")
        || identity.contains("microsoft edge")
        || identity.contains("microsoft-edge")
    {
        Some("edge")
    } else if identity.contains("chromium") {
        Some("chromium")
    } else if identity.contains("chrome") || identity.contains("google-chrome") {
        Some("chrome")
    } else if identity.contains("safari") {
        Some("safari")
    } else {
        None
    }
}

fn command_text(command: &mut Command) -> Result<String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output()?;
    ensure!(
        output.status.success(),
        "Could not identify the default browser."
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

#[cfg(target_os = "macos")]
fn default_identity() -> Result<String> {
    command_text(Command::new("/usr/bin/osascript").args(["-l", "JavaScript", "-e",
        "ObjC.import('AppKit'); $.NSWorkspace.sharedWorkspace.URLForApplicationToOpenURL($.NSURL.URLWithString('https://example.com')).path.js"]))
}
#[cfg(target_os = "linux")]
fn default_identity() -> Result<String> {
    command_text(Command::new("xdg-mime").args(["query", "default", "x-scheme-handler/https"]))
}
#[cfg(windows)]
fn default_identity() -> Result<String> {
    command_text(Command::new("reg.exe").args([
        "query",
        r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
        "/v",
        "ProgId",
    ]))
}

fn profile_root(browser: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let folder = match browser {
            "chrome" => "Google/Chrome",
            "chromium" => "Chromium",
            "edge" => "Microsoft Edge",
            "brave" => "BraveSoftware/Brave-Browser",
            "firefox" => "Firefox",
            _ => return None,
        };
        Some(home.join("Library/Application Support").join(folder))
    }
    #[cfg(target_os = "linux")]
    {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if browser == "firefox" {
            return Some(home.join(".mozilla/firefox"));
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Some(config.join(match browser {
            "chrome" => "google-chrome",
            "chromium" => "chromium",
            "edge" => "microsoft-edge",
            "brave" => "BraveSoftware/Brave-Browser",
            _ => return None,
        }))
    }
    #[cfg(windows)]
    {
        if browser == "firefox" {
            return Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Mozilla/Firefox"));
        }
        Some(
            PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(match browser {
                "chrome" => "Google/Chrome/User Data",
                "chromium" => "Chromium/User Data",
                "edge" => "Microsoft/Edge/User Data",
                "brave" => "BraveSoftware/Brave-Browser/User Data",
                _ => return None,
            }),
        )
    }
}

fn chromium_profile(root: &Path) -> Result<PathBuf> {
    let state: serde_json::Value = serde_json::from_slice(&fs::read(root.join("Local State"))?)?;
    let profile = &state["profile"];
    let recent = if let Some(recent) = profile["last_used"].as_str().filter(|s| !s.is_empty()) {
        recent.to_owned()
    } else {
        let mut active: Vec<_> = profile["info_cache"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, info)| {
                Some((
                    name,
                    info["active_time"]
                        .as_f64()
                        .filter(|v| v.is_finite() && *v > 0.)?,
                ))
            })
            .collect();
        active.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (name, time) = active
            .pop()
            .context("The browser has no reliable recent-profile record.")?;
        ensure!(
            active.last().is_none_or(|(_, other)| *other < time),
            "The browser's recent profile is ambiguous."
        );
        name.clone()
    };
    ensure!(
        !recent.contains(['/', '\\', ':']) && recent != "." && recent != "..",
        "Invalid browser profile record."
    );
    Ok(root.join(recent))
}

fn firefox_profile(root: &Path) -> Result<PathBuf> {
    let ini = fs::read_to_string(root.join("profiles.ini"))?;
    let mut candidates = Vec::new();
    for section in ini.split('[').filter(|s| s.starts_with("Profile")) {
        let value = |key: &str| {
            section
                .lines()
                .find_map(|line| line.trim().strip_prefix(key))
        };
        if let Some(path) = value("Path=") {
            let path = if value("IsRelative=") == Some("0") {
                PathBuf::from(path)
            } else {
                root.join(path)
            };
            if path.is_dir() {
                candidates.push(path);
            }
        }
    }
    if candidates.len() == 1 {
        return Ok(candidates.remove(0));
    }
    // Firefox records session use in session files; directory mtimes reflect unrelated updates.
    let used = candidates
        .into_iter()
        .filter_map(|path| {
            let time = [
                "sessionstore.jsonlz4",
                "sessionstore-backups/recovery.jsonlz4",
                "sessionstore-backups/recovery.baklz4",
                "sessionstore-backups/previous.jsonlz4",
            ]
            .iter()
            .filter_map(|file| fs::metadata(path.join(file)).ok()?.modified().ok())
            .max()?;
            Some((path, time))
        })
        .collect();
    most_recent(used)
}

fn most_recent(mut candidates: Vec<(PathBuf, std::time::SystemTime)>) -> Result<PathBuf> {
    candidates.sort_by_key(|(_, time)| *time);
    let (path, time) = candidates
        .pop()
        .context("The browser has no reliable recent-profile record.")?;
    ensure!(
        candidates.last().is_none_or(|(_, other)| *other < time),
        "The browser's recent profile is ambiguous."
    );
    Ok(path)
}

fn safari_profile(home: &Path) -> Result<PathBuf> {
    let library = home.join("Library");
    let container = library.join("Containers/com.apple.Safari/Data/Library");
    let mut files = vec![
        library.join("Cookies/Cookies.binarycookies"),
        container.join("Cookies/Cookies.binarycookies"),
    ];
    match fs::read_dir(container.join("WebKit/WebsiteDataStore")) {
        Ok(entries) => {
            for entry in entries {
                files.push(entry?.path().join("Cookies/Cookies.binarycookies"));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    // shortcut: Safari uses cookie-store activity; replace when a reliable last-used profile record is available.
    let mut candidates = Vec::new();
    for path in files {
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => candidates.push((path, metadata.modified()?)),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    most_recent(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chromium_uses_last_used_before_activity_and_rejects_traversal() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("Local State");
        fs::write(
            &state,
            r#"{"profile":{"last_used":"Profile 2","info_cache":{"Default":{"active_time":100}}}}"#,
        )
        .unwrap();
        assert_eq!(
            chromium_profile(root.path()).unwrap(),
            root.path().join("Profile 2")
        );
        fs::write(&state, r#"{"profile":{"info_cache":{"Default":{"active_time":1},"Profile 1":{"active_time":2}}}}"#).unwrap();
        assert_eq!(
            chromium_profile(root.path()).unwrap(),
            root.path().join("Profile 1")
        );
        fs::write(&state, r#"{"profile":{"last_used":"../other"}}"#).unwrap();
        assert!(chromium_profile(root.path()).is_err());
    }
    #[test]
    fn firefox_does_not_guess_from_profile_directory_mtime() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("first")).unwrap();
        fs::create_dir(root.path().join("second")).unwrap();
        fs::write(
            root.path().join("profiles.ini"),
            "[Profile0]\nPath=first\nIsRelative=1\n[Profile1]\nPath=second\nIsRelative=1\n",
        )
        .unwrap();
        assert!(firefox_profile(root.path()).is_err());
        fs::write(root.path().join("first/sessionstore.jsonlz4"), "{}").unwrap();
        assert_eq!(
            firefox_profile(root.path()).unwrap(),
            root.path().join("first")
        );
    }
    #[test]
    fn equal_activity_does_not_guess_an_account() {
        let now = std::time::SystemTime::now();
        assert!(most_recent(vec![("one".into(), now), ("two".into(), now)]).is_err());
        assert_eq!(
            most_recent(vec![("one".into(), now)]).unwrap(),
            PathBuf::from("one")
        );
    }

    #[test]
    fn safari_uses_the_selected_cookie_store_explicitly() {
        let home = tempfile::tempdir().unwrap();
        let store = home.path().join("Library/Containers/com.apple.Safari/Data/Library/WebKit/WebsiteDataStore/profile-id/Cookies/Cookies.binarycookies");
        fs::create_dir_all(store.parent().unwrap()).unwrap();
        fs::write(&store, b"fixture").unwrap();
        assert_eq!(safari_profile(home.path()).unwrap(), store);
        assert!(
            BrowserProfile {
                browser: "safari",
                path: Some(store.clone())
            }
            .cookie_argument()
            .ends_with(store.to_str().unwrap())
        );
    }

    #[test]
    fn only_supported_default_handlers_are_selected() {
        for (id, browser) in [
            ("/applications/google chrome.app", "chrome"),
            ("chromehtml.123", "chrome"),
            ("microsoft-edge.desktop", "edge"),
            ("/applications/firefox.app", "firefox"),
            ("com.apple.safari", "safari"),
        ] {
            assert_eq!(browser_name(id), Some(browser));
        }
        assert_eq!(browser_name("unknown-browser.desktop"), None);
    }
}
