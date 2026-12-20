//! GetNotic for Linux and Windows.

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod assets;
mod auth;
mod bridge;
mod component_i18n;
mod desktop;
mod hud;
mod i18n;
mod network;
mod pages;
mod services;
mod shell;
mod state;
mod theme;
mod ui;
mod updates;
mod windows;

use getnotic_core::{Library, LibraryPaths, Settings};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext as _, Bounds, Entity, KeyBinding, Size, Window, WindowBounds, WindowKind,
    WindowOptions, actions, px, size,
};

use crate::state::{AppData, AppEvent, AppHandle, Section};
use getnotic_platform::{InstanceError, IpcCommand};

actions!(getnotic, [Quit, ToggleRecording]);

/// Command-line options. Most users never pass any; they exist for tests,
/// screenshots and a second library.
#[derive(Default)]
struct Options {
    storage_root: Option<std::path::PathBuf>,
    section: Option<Section>,
    /// Screenshot target for the Models settings, including runtime selection.
    models_settings: bool,
    /// `--window onboarding` opens that window at startup.
    window: Option<String>,
    /// `--moment <id>` opens Timeline on that screen moment.
    moment: Option<i64>,
    /// Started at login: stay in the tray without opening the main window.
    autostart: bool,
    /// `getnotic toggle-recording`, `dictate --toggle|--start|--stop`,
    /// `show`, `install-update`: forwarded to a running GetNotic, or run after
    /// startup. This is how Wayland users bind compositor shortcuts.
    command: Option<IpcCommand>,
    /// Started by an update: the copy it replaced is still quitting.
    after_update: bool,
}

fn parse_options() -> Options {
    let args: Vec<String> = std::env::args().collect();
    let mut options = Options {
        storage_root: LibraryPaths::root_from_args(&args),
        ..Default::default()
    };
    options.autostart = args
        .iter()
        .any(|a| a == getnotic_platform::autostart::AUTOSTART_ARG);
    options.after_update = args
        .iter()
        .any(|a| a == getnotic_update::install::AFTER_UPDATE_ARG);
    // The subcommand is the first argument that is neither an option nor an
    // option's value, so `getnotic --getnotic-storage-root <dir> show` works too.
    let mut positional = None;
    let mut rest = args.iter().enumerate().skip(1);
    while let Some((index, arg)) = rest.next() {
        if matches!(
            arg.as_str(),
            "--page" | "--window" | getnotic_core::paths::STORAGE_ROOT_FLAG
        ) {
            rest.next();
        } else if !arg.starts_with("--") {
            positional = Some(index);
            break;
        }
    }
    options.command = positional.and_then(|index| match args[index].as_str() {
        "toggle-recording" => Some(IpcCommand::ToggleRecording),
        "show" => Some(IpcCommand::Show),
        "install-update" => Some(IpcCommand::InstallUpdate),
        _ => None,
    });
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--page" {
            if let Some(name) = iter.next() {
                options.section = section_named(name);
                options.models_settings = name.eq_ignore_ascii_case("settings-models");
            }
        } else if arg == "--window" {
            options.window = iter.next().cloned();
        } else if arg == "--moment" {
            options.moment = iter.next().and_then(|id| id.parse().ok());
        }
    }
    options
}

/// Logs go to `<library>/logs/getnotic.log` (Settings → Advanced → Logs) and,
/// when there is one, the terminal. Release builds on Windows have no console.
fn init_logging(paths: &LibraryPaths) {
    let mut builder = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,zbus=warn,tracing=warn,lopdf=error"),
    );
    if let Some(file) = open_log_file(&paths.logs_dir()) {
        builder.target(env_logger::Target::Pipe(Box::new(Tee(file))));
    }
    builder.init();
}

fn open_log_file(dir: &std::path::Path) -> Option<std::fs::File> {
    const MAX_BYTES: u64 = 5 * 1024 * 1024;
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join("getnotic.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(&path, dir.join("getnotic.log.1"));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

struct Tee(std::fs::File);

impl std::io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        self.0.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let _ = std::io::stderr().flush();
        self.0.flush()
    }
}

fn section_named(name: &str) -> Option<Section> {
    Some(match name.to_ascii_lowercase().as_str() {
        "meetings" => Section::Meetings,
        "documents" | "document" | "docs" => Section::Documents,
        "live" | "live-transcription" | "transcription" => Section::LiveTranscription,
        "downloads" => Section::Downloads,
        "settings" | "settings-models" => Section::Settings,
        _ => return None,
    })
}

/// `getnotic --version` (or `-V`) wherever it appears. `main` checks it before
/// anything else, so it never opens the library or wakes a running GetNotic.
fn wants_version(args: &[String]) -> bool {
    args.iter()
        .skip(1)
        .any(|arg| arg == "--version" || arg == "-V")
}

fn main() {
    if wants_version(&std::env::args().collect::<Vec<_>>()) {
        println!("GetNotic {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let options = parse_options();
    let paths = LibraryPaths::resolve(options.storage_root.as_deref());
    init_logging(&paths);
    // One GetNotic per library: a second launch hands its request to the first.
    let instance = match acquire_instance(&paths, options.after_update) {
        Ok(guard) => Some(guard),
        Err(InstanceError::AlreadyRunning) => {
            let command = options.command.clone().unwrap_or(IpcCommand::Show);
            if let Err(err) = getnotic_platform::send(paths.root(), command) {
                eprintln!("GetNotic is already running but did not respond: {err}");
                std::process::exit(1);
            }
            return;
        }
        Err(err) => {
            log::warn!("could not check for another GetNotic: {err}");
            None
        }
    };
    let library = match Library::open(paths.clone()) {
        Ok(library) => library,
        Err(err) => {
            eprintln!(
                "GetNotic could not open its library at {}: {err:#}",
                paths.root().display()
            );
            std::process::exit(1);
        }
    };
    let mut settings = Settings::load(&paths.settings_file());
    getnotic_core::config::Config::initialize(&paths, settings.server_environment);
    if !bridge::getnotic_logged_in() {
        settings.model_source = getnotic_core::settings::ModelSource::Local;
    }
    log::info!("library: {}", paths.root().display());
    // Only the instance that owns the library may decide a recording was
    // abandoned, and before its engine starts processing.
    if instance.is_some() {
        let recovered = getnotic_engine::recover_unfinished_recordings(&library, &settings);
        if !recovered.is_empty() {
            log::info!(
                "closed {} recording(s) an earlier run left open",
                recovered.len()
            );
        }
    }

    gpui_kit::application()
        .with_restart_arguments(vec![
            getnotic_core::paths::STORAGE_ROOT_FLAG.into(),
            paths.root().as_os_str().to_owned(),
            "--page".into(),
            "settings".into(),
        ])
        .with_quit_mode(gpui_kit::QuitMode::Explicit)
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            gpui_graph::init(cx);
            i18n::apply(&settings.app_language, cx);
            assets::load_fonts(cx);
            getnotic_document_editor::bind_keys(cx);
            getnotic_document_editor::load_fonts(cx);
            cx.set_app_identity(
                if cfg!(debug_assertions) {
                    "com.getnotic.desktopapp.Dev"
                } else {
                    "com.getnotic.desktopapp"
                },
                "GetNotic",
            );

            let data = cx.new(|_| AppData::new(library, settings));
            if options.models_settings {
                data.update(cx, |data, cx| {
                    data.open_settings(state::SettingsCategory::Models, cx)
                });
            }
            cx.set_global(AppHandle(data.clone()));
            network::start(data.clone(), cx);
            let startup_data = data.clone();
            cx.spawn(async move |cx| {
                cx.background_spawn(async {
                    getnotic_engine::secrets::refresh_getnotic_login();
                })
                .await;
                cx.update(|cx| {
                    startup_data.update(cx, |data, cx| data.load_official_auto_summary_setting(cx));
                });
            })
            .detach();
            bind_actions(cx);
            if let Err(err) = bridge::start(&data, cx) {
                log::error!("the background engine could not start: {err:#}");
            }
            desktop::start(&data, paths.root(), cx);
            updates::start(&data, cx);
            let first_launch = !data.read(cx).settings.onboarding_completed;
            if !options.autostart {
                open_main_window(data.clone(), cx);
            }
            data.update(cx, |data, cx| data.reload(cx));
            if let Some(section) = options.section {
                data.update(cx, |data, _| data.section = section);
            }
            match options.window.as_deref() {
                Some("onboarding") => windows::onboarding::open(cx),
                _ if first_launch && !options.autostart && options.section.is_none() => {
                    windows::onboarding::open(cx)
                }
                _ => {}
            }
            match options.command.clone() {
                Some(IpcCommand::ToggleRecording) => {
                    data.update(cx, |data, cx| data.toggle_recording(cx))
                }
                Some(IpcCommand::InstallUpdate) => {
                    if let Some(updates) = updates::global(cx) {
                        updates.update(cx, |updates, cx| updates.install_from_command(cx));
                    }
                }
                _ => {}
            }
            // Keep the instance lock for the life of the process.
            std::mem::forget(instance);
        });
}

/// The instance lock. After an update, the copy that started this one holds
/// it until it has quit, so wait for it instead of handing over.
fn acquire_instance(
    paths: &LibraryPaths,
    after_update: bool,
) -> Result<getnotic_platform::InstanceGuard, InstanceError> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match getnotic_platform::acquire_instance(paths.root()) {
            Err(InstanceError::AlreadyRunning)
                if after_update && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            result => {
                if after_update && result.is_ok() {
                    log::info!(
                        "GetNotic {} started after an update",
                        env!("CARGO_PKG_VERSION")
                    );
                }
                return result;
            }
        }
    }
}

fn bind_actions(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-shift-r", ToggleRecording, None),
    ]);
    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
    cx.on_action(|_: &ToggleRecording, cx: &mut App| {
        AppData::global(cx).update(cx, |data, cx| data.toggle_recording(cx));
    });
}

pub(crate) fn open_main_window(data: Entity<AppData>, cx: &mut App) {
    let display_size = cx.primary_display().map(|display| display.bounds().size);
    let [width, height] = configured_window_size(data.read(cx).settings.window_size);
    let configured_size = size(px(width as f32), px(height as f32));
    let (window_size, min_window_size) = window_sizes(display_size, configured_size);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            window_size,
            cx,
        ))),
        window_min_size: Some(min_window_size),
        kind: WindowKind::Normal,
        // Keep local debug runs isolated from the installed app. Both builds
        // otherwise share the same macOS application identity and window.
        app_id: Some(
            if cfg!(debug_assertions) {
                "com.getnotic.desktopapp.Dev"
            } else {
                "com.getnotic.desktopapp"
            }
            .into(),
        ),
        #[cfg(target_os = "linux")]
        window_decorations: Some(gpui_kit::WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    let result = gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title("GetNotic");
        apply_appearance(&data, window, cx);
        let observed = data.clone();
        window
            .observe_window_appearance(move |window, cx| apply_appearance(&observed, window, cx))
            .detach();
        let subscribed = data.clone();
        window
            .subscribe(&data, cx, move |_, event: &AppEvent, window, cx| {
                handle_event(&subscribed, event, window, cx)
            })
            .detach();
        let workspace = cx.new(|cx| shell::Workspace::new(window, cx));
        let closing_workspace = workspace.downgrade();
        // Save the document before the window disappears, including when the
        // app stays in the tray and won't run its quit handlers yet.
        let closing = data.clone();
        window.on_window_should_close(cx, move |_, cx| {
            let saved = closing_workspace
                .update(cx, |workspace, cx| {
                    workspace.save_documents_before_close(cx)
                })
                .unwrap_or(true);
            if !saved {
                return false;
            }
            let keep = closing.read(cx).settings.run_in_tray
                && desktop::desktop(cx).is_some_and(|d| d.has_tray());
            if keep {
                cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
            } else {
                cx.quit();
            }
            true
        });
        workspace
    });
    match result {
        Ok((handle, _)) => {
            if let Some(desktop) = desktop::desktop(cx) {
                *desktop.main_window.lock() = Some(handle);
            }
        }
        Err(err) => {
            log::error!("could not open the main window: {err:#}");
            cx.quit();
        }
    }
}

fn configured_window_size(preference: Option<[u32; 2]>) -> [u32; 2] {
    preference.unwrap_or_else(|| {
        let window = &getnotic_core::config::Config::global().window;
        [window.width.unwrap_or(960), window.height.unwrap_or(640)]
    })
}

fn window_sizes(
    display_size: Option<Size<gpui_kit::Pixels>>,
    configured_size: Size<gpui_kit::Pixels>,
) -> (Size<gpui_kit::Pixels>, Size<gpui_kit::Pixels>) {
    let mut window = configured_size;
    let mut minimum = size(px(960.), px(640.));
    if let Some(display) = display_size {
        let available = size(
            px(f32::from(display.width) * 0.92),
            px(f32::from(display.height) * 0.92),
        );
        window.width = window.width.min(available.width);
        window.height = window.height.min(available.height);
        minimum.width = minimum.width.min(available.width);
        minimum.height = minimum.height.min(available.height);
    }
    window.width = window.width.max(minimum.width);
    window.height = window.height.max(minimum.height);
    (window, minimum)
}

#[cfg(test)]
mod window_size_tests {
    use super::*;

    #[test]
    fn minimum_never_exceeds_the_display_constraint() {
        let display = size(px(800.), px(600.));
        let (window, minimum) = window_sizes(Some(display), size(px(960.), px(640.)));
        assert!(window.width <= display.width * 0.92);
        assert!(window.height <= display.height * 0.92);
        assert!(minimum.width <= window.width);
        assert!(minimum.height <= window.height);
    }

    #[test]
    fn configured_size_is_used_when_it_fits_the_display() {
        let display = size(px(1600.), px(1000.));
        let configured = size(px(1180.), px(760.));
        assert_eq!(window_sizes(Some(display), configured).0, configured);
    }

    #[test]
    fn window_size_selection_persists_and_can_follow_config_again() {
        let mut settings = getnotic_core::Settings::default();
        let default_size = configured_window_size(None);
        assert_eq!(configured_window_size(settings.window_size), default_size);
        settings.window_size = Some([1440, 900]);
        let saved = serde_json::to_string(&settings).unwrap();
        let mut loaded: getnotic_core::Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(configured_window_size(loaded.window_size), [1440, 900]);
        loaded.window_size = None;
        assert_eq!(configured_window_size(loaded.window_size), default_size);
    }
}

fn apply_appearance(data: &Entity<AppData>, window: &mut Window, cx: &mut App) {
    let settings = data.read(cx).settings.clone();
    let dark = theme::is_dark(settings.app_theme, window.appearance());
    theme::apply(dark, Some(window), cx);
}

fn handle_event(data: &Entity<AppData>, event: &AppEvent, window: &mut Window, cx: &mut App) {
    match event {
        AppEvent::ShowLogin => {} // The workspace opens the QR modal.
        AppEvent::AppearanceChanged => apply_appearance(data, window, cx),
        AppEvent::SettingsChanged => {
            bridge::handle_request(event, cx);
            apply_launch_at_login(data, cx);
        }
        AppEvent::SaveApiKey(key) => {
            let key = key.clone();
            let data = data.clone();
            cx.spawn(async move |cx| {
                let result = cx
                    .background_spawn(
                        async move { getnotic_engine::secrets::save_openai_api_key(&key) },
                    )
                    .await;
                data.update(cx, |data, cx| match result {
                    Ok(()) => data.show_message(
                        getnotic_i18n::tr("Saved the API key in the system credential store."),
                        cx,
                    ),
                    Err(err) => data.show_error(
                        getnotic_i18n::format(
                            "The API key was not saved: {err}",
                            &[("err", format!("{:#}", err))],
                        ),
                        cx,
                    ),
                });
            })
            .detach();
        }
        AppEvent::SaveLiveTranscriptionConfig {
            provider,
            model,
            base_url,
            key,
        } => {
            use getnotic_core::settings::TranscriptionProviderConfig;
            let provider = *provider;
            let origin = base_url.clone();
            let config = TranscriptionProviderConfig::Remote {
                provider,
                model: model.clone(),
                base_url: base_url.clone(),
            };
            let key = key.clone();
            let data = data.clone();
            cx.spawn(async move |cx| {
                let result = cx
                    .background_spawn(async move {
                        getnotic_engine::secrets::save_live_provider_key(provider, &origin, &key)
                    })
                    .await;
                data.update(cx, |data, cx| match result {
                    Ok(()) => {
                        data.update_settings(
                            |settings| {
                                if matches!(
                                    settings.transcription_config.default,
                                    TranscriptionProviderConfig::Remote { .. }
                                ) {
                                    settings.transcription_config.default = config.clone();
                                }
                                settings.remote_transcription_config = Some(config);
                            },
                            cx,
                        );
                        data.show_message(
                            getnotic_i18n::tr("API key saved to the system credential store."),
                            cx,
                        );
                    }
                    Err(err) => data.show_error(
                        getnotic_i18n::format(
                            "The API key could not be saved: {0}",
                            &[("0", err.to_string())],
                        ),
                        cx,
                    ),
                });
            })
            .detach();
        }
        other => {
            if !bridge::handle_request(other, cx) {
                log::debug!("unhandled request: {other:?}");
            }
        }
    }
}

/// Matches the autostart entry to "Launch GetNotic at login".
fn apply_launch_at_login(data: &Entity<AppData>, cx: &mut App) {
    let wanted = data.read(cx).settings.launch_at_login;
    cx.background_spawn(async move {
        if getnotic_platform::launch_at_login_enabled() == wanted {
            return;
        }
        match std::env::current_exe() {
            Ok(exe) => {
                if let Err(err) = getnotic_platform::set_launch_at_login(wanted, &exe) {
                    log::warn!("could not update launch at login: {err:#}");
                }
            }
            Err(err) => log::warn!("could not find the GetNotic executable: {err}"),
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{section_named, wants_version};
    use crate::state::Section;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn version_flag_counts_anywhere_after_the_program() {
        assert!(wants_version(&args(&["getnotic", "--version"])));
        assert!(wants_version(&args(&["getnotic", "-V"])));
        assert!(wants_version(&args(&[
            "getnotic",
            "--getnotic-storage-root",
            "/tmp/library",
            "show",
            "--version",
        ])));
        assert!(!wants_version(&args(&["getnotic"])));
        assert!(!wants_version(&args(&["getnotic", "show", "--autostart"])));
        assert!(!wants_version(&args(&["getnotic", "--versions", "-v"])));
    }

    #[test]
    fn document_page_has_stable_command_line_aliases() {
        for alias in ["documents", "document", "docs"] {
            assert_eq!(section_named(alias), Some(Section::Documents));
        }
    }
}
