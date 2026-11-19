//! Deployment settings people edit by hand, such as the GetNotic server
//! address. Unlike `settings.json`, the app never writes them. Each concern
//! gets its own `[section]`; unknown keys are ignored so older builds still
//! read newer files.
//!
//! The project's `getnotic-rs/config.toml` is built into the app. At run time
//! a `config.toml` in the library folder overrides it key by key, and the
//! environment (`GETNOTIC_SERVER_URL`, `GETNOTIC_TRANSCRIPTION_WS_URL`)
//! overrides both.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use crate::LibraryPaths;

pub const FILE_NAME: &str = "config.toml";
/// `getnotic-rs/config.toml`, built in.
pub const PROJECT_CONFIG: &str = include_str!("../../../config.toml");
/// Used only when no config names a server.
const FALLBACK_BASE_URL: &str = "http://127.0.0.1:3000";
pub const BASE_URL_ENV: &str = "GETNOTIC_SERVER_URL";
pub const WEBSOCKET_URL_ENV: &str = "GETNOTIC_TRANSCRIPTION_WS_URL";
const TRANSCRIPTION_PATH: &str = "/ws/transcription";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub window: WindowConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Main window width in GPUI logical pixels.
    pub width: Option<u32>,
    /// Main window height in GPUI logical pixels.
    pub height: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// HTTP address for QR login and the API.
    pub base_url: Option<String>,
    /// Transcription WebSocket; derived from `base_url` when absent.
    pub websocket_url: Option<String>,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    /// Reads `path`; a missing file is the defaults, a broken one is logged
    /// and also the defaults so the app still starts.
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).unwrap_or_else(|err| {
                log::warn!("ignoring {}: {err}", path.display());
                Self::default()
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                log::warn!("could not read {}: {err}", path.display());
                Self::default()
            }
        }
    }

    /// The library-folder override.
    pub fn path() -> PathBuf {
        LibraryPaths::resolve(None).root().join(FILE_NAME)
    }

    /// The built-in project config. It is checked by a test, so a broken
    /// file fails the build's tests rather than the app.
    pub fn project() -> Self {
        Self::parse(PROJECT_CONFIG).unwrap_or_else(|err| {
            log::warn!("ignoring the built-in config.toml: {err}");
            Self::default()
        })
    }

    /// Keys set in `other` replace these.
    pub fn merged(mut self, other: Self) -> Self {
        if non_empty(&other.server.base_url).is_some() {
            self.server.base_url = other.server.base_url;
        }
        if non_empty(&other.server.websocket_url).is_some() {
            self.server.websocket_url = other.server.websocket_url;
        }
        if other.window.width.is_some() {
            self.window.width = other.window.width;
        }
        if other.window.height.is_some() {
            self.window.height = other.window.height;
        }
        self
    }

    /// The project config with the library-folder file over it, read once per run.
    pub fn global() -> &'static Config {
        static CONFIG: OnceLock<Config> = OnceLock::new();
        CONFIG.get_or_init(|| Self::project().merged(Self::load(&Self::path())))
    }

    /// HTTP base URL: env, then the config files.
    pub fn base_url(&self) -> String {
        env(BASE_URL_ENV)
            .or_else(|| non_empty(&self.server.base_url))
            .unwrap_or_else(|| FALLBACK_BASE_URL.into())
            .trim_end_matches('/')
            .to_string()
    }

    /// Transcription WebSocket URL: env, then the file, then `base_url`
    /// with `http`→`ws` / `https`→`wss` and `/ws/transcription`.
    pub fn websocket_url(&self) -> String {
        env(WEBSOCKET_URL_ENV)
            .or_else(|| non_empty(&self.server.websocket_url))
            .unwrap_or_else(|| websocket_from_base(&self.base_url()))
    }
}

pub fn websocket_from_base(base: &str) -> String {
    let base = base.trim_end_matches('/');
    let ws = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_string()
    };
    format!("{ws}{TRANSCRIPTION_PATH}")
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn non_empty(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn websocket_url_follows_the_base_url() {
        let config =
            Config::parse("[server]\nbase_url = \"https://notes.example.com/\"\n").unwrap();
        assert_eq!(
            config.server.base_url.as_deref(),
            Some("https://notes.example.com/")
        );
        assert_eq!(
            websocket_from_base("https://notes.example.com/"),
            "wss://notes.example.com/ws/transcription"
        );
        assert_eq!(
            websocket_from_base("http://192.168.1.106:3000"),
            "ws://192.168.1.106:3000/ws/transcription"
        );
    }

    #[test]
    fn explicit_websocket_url_and_unknown_sections_are_read() {
        let config = Config::parse(
            "# comment\n[server]\nwebsocket_url = \"ws://h/ws\"\n[future]\nkey = 1\n",
        )
        .unwrap();
        assert_eq!(config.server.websocket_url.as_deref(), Some("ws://h/ws"));
        assert_eq!(config.server.base_url, None);
    }

    #[test]
    fn project_config_parses_and_names_a_server() {
        let config =
            Config::parse(PROJECT_CONFIG).expect("getnotic-rs/config.toml must be valid TOML");
        assert!(non_empty(&config.server.base_url).is_some());
        assert_eq!(config.window.width, Some(1180));
        assert_eq!(config.window.height, Some(760));
    }

    #[test]
    fn library_file_overrides_only_the_keys_it_sets() {
        let project =
            Config::parse("[server]\nbase_url = \"http://a\"\nwebsocket_url = \"ws://a/ws\"\n")
                .unwrap();
        let local = Config::parse("[server]\nbase_url = \"http://b\"\n").unwrap();
        let merged = project.merged(local);
        assert_eq!(merged.server.base_url.as_deref(), Some("http://b"));
        assert_eq!(merged.server.websocket_url.as_deref(), Some("ws://a/ws"));
    }

    #[test]
    fn library_window_config_overrides_each_dimension_independently() {
        let project = Config::parse("[window]\nwidth = 960\nheight = 640\n").unwrap();
        let local = Config::parse("[window]\nwidth = 1180\n").unwrap();
        let merged = project.merged(local);
        assert_eq!(merged.window.width, Some(1180));
        assert_eq!(merged.window.height, Some(640));
    }

    #[test]
    fn missing_and_broken_files_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Config::load(&dir.path().join(FILE_NAME)), Config::default());
        let broken = dir.path().join("broken.toml");
        std::fs::write(&broken, "[server\nbase_url = ").unwrap();
        assert_eq!(Config::load(&broken), Config::default());
    }
}
