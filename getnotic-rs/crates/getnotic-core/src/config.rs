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

use serde::{Deserialize, Serialize};

use crate::LibraryPaths;

pub const FILE_NAME: &str = "config.toml";
/// `getnotic-rs/config.toml`, built in.
pub const PROJECT_CONFIG: &str = include_str!("../../../config.toml");
/// Production endpoint used when no config names the selected environment.
const FALLBACK_BASE_URL: &str = "https://getnotic.com";
pub const BASE_URL_ENV: &str = "GETNOTIC_SERVER_URL";
pub const WEBSOCKET_URL_ENV: &str = "GETNOTIC_TRANSCRIPTION_WS_URL";
const TRANSCRIPTION_PATH: &str = "/ws/transcription";
static CONFIG: OnceLock<Config> = OnceLock::new();

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerEnvironment {
    Test,
    Local,
    #[default]
    Prod,
}

impl ServerEnvironment {
    pub const ALL: [Self; 3] = [Self::Test, Self::Local, Self::Prod];

    pub fn label(self) -> &'static str {
        match self {
            Self::Test => "Test environment",
            Self::Local => "Local environment",
            Self::Prod => "Production environment",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub window: WindowConfig,
    #[serde(skip)]
    pub environment: ServerEnvironment,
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
    pub base_url_test: Option<String>,
    pub base_url_local: Option<String>,
    pub base_url_prod: Option<String>,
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
        for (target, value) in [
            (&mut self.server.base_url_test, other.server.base_url_test),
            (&mut self.server.base_url_local, other.server.base_url_local),
            (&mut self.server.base_url_prod, other.server.base_url_prod),
        ] {
            if non_empty(&value).is_some() {
                *target = value;
            }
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
        CONFIG.get_or_init(|| {
            let mut config = Self::project().merged(Self::load(&Self::path()));
            config.environment =
                crate::Settings::load(&LibraryPaths::resolve(None).settings_file())
                    .server_environment;
            config
        })
    }

    /// Binds the selected library and environment before any service starts.
    pub fn initialize(paths: &LibraryPaths, environment: ServerEnvironment) {
        CONFIG.get_or_init(|| {
            let mut config = Self::project().merged(Self::load(&paths.root().join(FILE_NAME)));
            config.environment = environment;
            config
        });
    }

    /// HTTP base URL: env, then the config files.
    pub fn base_url(&self) -> String {
        self.base_url_for(self.environment)
    }

    pub fn base_url_for(&self, environment: ServerEnvironment) -> String {
        let (configured, fallback) = match environment {
            ServerEnvironment::Test => (&self.server.base_url_test, "http://8.216.45.201:3000"),
            ServerEnvironment::Local => (&self.server.base_url_local, "http://localhost:3000"),
            ServerEnvironment::Prod => (&self.server.base_url_prod, FALLBACK_BASE_URL),
        };
        env(BASE_URL_ENV)
            .or_else(|| non_empty(&self.server.base_url))
            .or_else(|| non_empty(configured))
            .unwrap_or_else(|| fallback.into())
            .trim_end_matches('/')
            .to_string()
    }

    /// Explicit endpoints take priority over environment presets.
    pub fn has_server_override(&self) -> bool {
        env(BASE_URL_ENV).is_some()
            || env(WEBSOCKET_URL_ENV).is_some()
            || non_empty(&self.server.base_url).is_some()
            || non_empty(&self.server.websocket_url).is_some()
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
        assert!(non_empty(&config.server.base_url_test).is_some());
        assert_eq!(config.environment, ServerEnvironment::Prod);
        assert_eq!(config.window.width, Some(1100));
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

    #[test]
    fn deployment_environments_resolve_independently_and_merge_per_key() {
        let project = Config::project();
        for (environment, expected) in [
            (ServerEnvironment::Test, "http://8.216.45.201:3000"),
            (ServerEnvironment::Local, "http://localhost:3000"),
            (ServerEnvironment::Prod, "https://getnotic.com"),
        ] {
            let mut config = project.clone();
            config.environment = environment;
            assert_eq!(config.base_url(), expected);
            assert_eq!(config.websocket_url(), websocket_from_base(expected));
        }
        let merged = project
            .merged(Config::parse("[server]\nbase_url_local = 'http://localhost:4000/'").unwrap());
        assert_eq!(
            merged.base_url_for(ServerEnvironment::Local),
            "http://localhost:4000"
        );
        assert_eq!(
            merged.base_url_for(ServerEnvironment::Test),
            "http://8.216.45.201:3000"
        );
        let overridden = merged
            .merged(Config::parse("[server]\nwebsocket_url = 'ws://localhost:5000/ws'").unwrap());
        assert!(overridden.has_server_override());
    }
}
