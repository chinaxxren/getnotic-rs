//! General: startup, appearance, updates and about.

use crate::i18n::h_flex;
use crate::updates;
use getnotic_core::config::{Config, ServerEnvironment};
use getnotic_core::settings::AppTheme;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, Styled as _, Window,
    div, px, size,
};

use super::{Section, SettingsPage, catalog};
use crate::theme::LbThemeExt as _;
use crate::ui::settings_row;

const THEMES: [AppTheme; 3] = [AppTheme::System, AppTheme::Light, AppTheme::Dark];
const WINDOW_SIZES: [Option<[u32; 2]>; 4] = [
    None,
    Some([1280, 760]),
    Some([1440, 900]),
    Some([1600, 1000]),
];
pub const REPOSITORY: &str = "https://github.com/stevyhacker/GetNotic";

pub(super) fn window_size_label(preference: Option<[u32; 2]>) -> String {
    let [width, height] = crate::configured_window_size(preference);
    let dimensions = format!("{width} × {height}");
    if preference.is_none() {
        format!("{} ({dimensions})", getnotic_i18n::tr("Default"))
    } else {
        dimensions
    }
}

#[cfg(test)]
mod environment_tests {
    use super::*;
    use crate::state::{AppData, AppHandle, RecordingState};
    use gpui_kit::AppContext as _;

    #[gpui::test]
    fn switching_environment_saves_before_automatic_restart(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library =
            getnotic_core::Library::open(getnotic_core::LibraryPaths::new(root.path())).unwrap();
        let store =
            getnotic_document_core::store::Store::open_at(root.path().join("documents")).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, getnotic_core::Settings::default()));
            cx.set_global(AppHandle(data));
        });
        let mut restart = cx.expect_restart();
        let window = cx.add_window(|window, cx| {
            let documents = cx.new(|cx| {
                crate::pages::documents::DocumentsPage::with_store(Ok(store), window, cx)
            });
            let page = cx.new(|cx| SettingsPage::new(window, documents, cx));
            page.update(cx, |page, cx| {
                page.switch_environment(ServerEnvironment::Prod, cx)
            });
            assert!(restart.try_recv().unwrap().is_none());
            let data = AppData::global(cx);
            data.update(cx, |data, _| {
                data.recording = RecordingState::Recording {
                    meeting: getnotic_core::Meeting::new(
                        "Test",
                        "Test",
                        chrono::Utc::now(),
                        "meetings/test",
                    ),
                    started: std::time::Instant::now(),
                    elapsed_seconds: 0.,
                    has_system_audio: false,
                    mic_level: 0.,
                    system_level: 0.,
                }
            });
            page.update(cx, |page, cx| {
                page.switch_environment(ServerEnvironment::Local, cx)
            });
            assert!(restart.try_recv().unwrap().is_none());
            assert_eq!(
                data.read(cx).settings.server_environment,
                ServerEnvironment::Prod
            );
            data.update(cx, |data, _| data.recording = RecordingState::Idle);

            let settings_file = root.path().join("settings.json");
            std::fs::create_dir(&settings_file).unwrap();
            page.update(cx, |page, cx| {
                page.switch_environment(ServerEnvironment::Local, cx)
            });
            assert!(restart.try_recv().unwrap().is_none());
            assert_eq!(
                data.read(cx).settings.server_environment,
                ServerEnvironment::Prod
            );
            std::fs::remove_dir(&settings_file).unwrap();

            page.update(cx, |page, cx| {
                page.switch_environment(ServerEnvironment::Local, cx)
            });
            assert_eq!(
                getnotic_core::Settings::load(&settings_file).server_environment,
                ServerEnvironment::Local
            );
            gpui_kit::component::Root::new(page, window, cx)
        });
        let _ = window;
        cx.run_until_parked();
        restart
            .try_recv()
            .unwrap()
            .expect("changing the environment must restart after saving");
    }
}

impl SettingsPage {
    pub(super) fn general_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let data = self.data.clone();
        let theme_index = THEMES
            .iter()
            .position(|t| *t == settings.app_theme)
            .unwrap_or(0);

        let mut general = Section::new(getnotic_i18n::tr("GetNotic"))
            .row("settings.serverEnvironment", self.environment_row(cx))
            .row(
                "settings.launchAtLogin",
                self.toggle(
                    "settings.launchAtLogin",
                    getnotic_i18n::tr("Launch GetNotic at login"),
                    Some(getnotic_i18n::tr("Start automatically so it's ready to catch meetings.")),
                    settings.launch_at_login,
                    |s, v| s.launch_at_login = v,
                    cx,
                ),
            )
            .row(
                "settings.runInTray",
                self.toggle(
                    "settings.runInTray",
                    getnotic_i18n::tr("Keep GetNotic running in the background"),
                    Some(getnotic_i18n::tr("Closing the main window keeps GetNotic running in the menu bar on macOS or the system tray on Windows and Linux. Quit from its menu.")),
                    settings.run_in_tray,
                    |s, v| s.run_in_tray = v,
                    cx,
                ),
            );

        let selected =
            usize::from(settings.global_ask_mode == getnotic_core::settings::GlobalAskMode::Wiki);
        let ask_data = data.clone();
        general = general.row(
            "settings.globalAskMode",
            settings_row::row(
                "settings.globalAskMode",
                getnotic_i18n::tr("Global Ask source"),
                Some(
                    getnotic_i18n::tr(
                        "Choose SQLite search or the Wiki graph built from audio and text notes.",
                    )
                    .into(),
                ),
                settings_row::segmented(
                    "settings-global-ask-mode",
                    &[getnotic_i18n::tr("SQLite"), getnotic_i18n::tr("Wiki")],
                    selected,
                    move |index, _, cx| {
                        ask_data.update(cx, |data, cx| {
                            data.update_settings(
                                |settings| {
                                    settings.global_ask_mode = if index == 0 {
                                        getnotic_core::settings::GlobalAskMode::Sqlite
                                    } else {
                                        getnotic_core::settings::GlobalAskMode::Wiki
                                    }
                                },
                                cx,
                            )
                        });
                    },
                    cx,
                ),
                self.is_focused("settings.globalAskMode"),
                cx,
            ),
        );

        let theme_data = data.clone();
        let appearance = Section::new(getnotic_i18n::tr("Appearance"))
            .row(
                "settings.appLanguage",
                settings_row::row(
                    "settings.appLanguage",
                getnotic_i18n::tr("Interface language"),
                    None,
                    crate::i18n::language_picker("settings-language", cx),
                    self.is_focused("settings.appLanguage"),
                    cx,
                ),
            )
            .row(
                "settings.appTheme",
                settings_row::row(
                    "settings.appTheme",
                    getnotic_i18n::tr("Theme"),
                    Some(
                        getnotic_i18n::tr("Use light or dark windows regardless of the system setting, or follow it.")
                            .into(),
                    ),
                    settings_row::segmented(
                        "settings-theme",
                        &THEMES.map(catalog::theme_label),
                        theme_index,
                        move |index, _, cx| {
                            let theme = THEMES[index];
                            theme_data.update(cx, |data, cx| {
                                data.update_settings(|s| s.app_theme = theme, cx)
                            });
                        },
                        cx,
                    ),
                    self.is_focused("settings.appTheme"),
                    cx,
                ),
            )
            .row(
                "settings.windowSize",
                settings_row::row(
                    "settings.windowSize",
                    getnotic_i18n::tr("Main window size"),
                    None,
                    settings_row::picker(
                        "settings-window-size",
                        window_size_label(settings.window_size),
                        WINDOW_SIZES
                            .iter()
                            .map(|&option| (window_size_label(option).into(), option == settings.window_size))
                            .collect(),
                        move |index, window, cx| {
                            let preference = WINDOW_SIZES[index];
                            data.update(cx, |data, cx| {
                                data.update_settings(|s| s.window_size = preference, cx);
                            });
                            if !window.is_fullscreen() && !window.is_maximized() {
                                let [width, height] = crate::configured_window_size(preference);
                                let display = window.display(cx).map(|display| display.bounds().size);
                                let (target, _) = crate::window_sizes(display, size(px(width as f32), px(height as f32)));
                                window.resize(target);
                            }
                        },
                    ),
                    self.is_focused("settings.windowSize"),
                    cx,
                ),
            );

        let updates = self.updates_section(&settings, cx);
        // GetNotic account: signing out removes the saved token and user id
        // and returns to QR login. Not while a recording is running, which
        // still streams with the current login.
        let recording = self.data.read(cx).recording.is_active();
        let logout_data = self.data.clone();
        let login = self.login.clone();
        let (
            auto_summary_enabled,
            auto_summary_loading,
            auto_summary_saving,
            auto_summary_error,
            logged_in,
        ) = {
            let data = self.data.read(cx);
            (
                data.official_auto_summary_enabled,
                data.official_auto_summary_loading,
                data.official_auto_summary_saving,
                data.official_auto_summary_error.clone(),
                matches!(data.auth_state, crate::state::AuthState::LoggedIn),
            )
        };
        let auto_summary_data = self.data.clone();
        let mut auto_summary_control = h_flex().gap(px(8.)).items_center().child(
            settings_row::switch(
                "settings.officialAutoSummary",
                auto_summary_enabled.unwrap_or(false),
                move |enabled, _, cx| {
                    auto_summary_data.update(cx, |data, cx| {
                        data.set_official_auto_summary_enabled(enabled, cx)
                    })
                },
            )
            .disabled(
                !logged_in
                    || auto_summary_loading
                    || auto_summary_saving
                    || auto_summary_enabled.is_none(),
            ),
        );
        if auto_summary_error.is_some() && logged_in {
            let retry_data = self.data.clone();
            auto_summary_control = auto_summary_control.child(
                Button::new("settings-retry-official-auto-summary")
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Retry"))
                    .on_click(move |_, _, cx| {
                        retry_data.update(cx, |data, cx| {
                            data.retry_load_official_auto_summary_setting(cx)
                        })
                    }),
            );
        }
        let auto_summary_help = if !logged_in {
            getnotic_i18n::tr("Sign in to manage this GetNotic account setting.").into()
        } else if auto_summary_loading {
            getnotic_i18n::tr("Loading account settings…").into()
        } else if auto_summary_saving {
            getnotic_i18n::tr("Saving account settings…").into()
        } else if let Some(error) = auto_summary_error {
            format!("{}: {error}", getnotic_i18n::tr("Account setting error")).into()
        } else {
            getnotic_i18n::tr("GetNotic account setting").into()
        };
        let account_control: gpui_kit::AnyElement = if logged_in {
            Button::new("settings-getnotic-logout")
                .outline()
                .small()
                .text_color(cx.lb().accent_text)
                .label(getnotic_i18n::tr("Sign out"))
                .disabled(recording)
                .on_click(move |_, _, cx| logout_data.update(cx, |data, cx| data.log_out(cx)))
                .into_any_element()
        } else {
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(
                    Button::new("settings-getnotic-login")
                        .primary()
                        .small()
                        .label(getnotic_i18n::tr("Log in"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.login_open = !this.login_open;
                            cx.notify();
                        })),
                )
                .when(self.login_open, |this| {
                    this.child(div().w(px(360.)).h(px(420.)).child(login))
                })
                .into_any_element()
        };
        let audio_notes = Section::new(getnotic_i18n::tr("Audio notes")).row(
            "settings.officialAutoSummary",
            settings_row::row(
                "settings.officialAutoSummary",
                getnotic_i18n::tr("Automatically summarize official audio notes"),
                Some(auto_summary_help),
                auto_summary_control,
                self.is_focused("settings.officialAutoSummary"),
                cx,
            ),
        );
        let audio_notes = self.local_summary_rows(audio_notes, &settings, cx);
        general = general.row(
                "settings.getnoticAccount",
                settings_row::row(
                    "settings.getnoticAccount",
                    if logged_in {
                        getnotic_i18n::tr("Sign out")
                    } else {
                        getnotic_i18n::tr("Sign in to GetNotic")
                    },
                    Some(
                        if logged_in && recording {
                            getnotic_i18n::tr("Stop the recording before signing out.")
                        } else if logged_in {
                            getnotic_i18n::tr("Remove the sign-in saved on this PC and return to QR sign-in. Meeting records stay on this PC.")
                        } else {
                            getnotic_i18n::tr("Sign in to use official audio notes and real-time transcription.")
                        }
                        .into(),
                    ),
                    account_control,
                    false,
                    cx,
                ),
            );

        general.ids.extend(updates.ids);
        general.rows.extend(updates.rows);
        let configuration = Section::new(getnotic_i18n::tr("Configuration")).row(
            "settings.importConfiguration",
            settings_row::row(
                "settings.importConfiguration",
                getnotic_i18n::tr("Import settings"),
                Some(
                    getnotic_i18n::tr(
                        "Validate a settings JSON file, preview changed fields, and apply it.",
                    )
                    .into(),
                ),
                Button::new("settings-import-configuration")
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Choose file…"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        Self::import_settings(this.data.clone(), window, cx);
                    })),
                self.is_focused("settings.importConfiguration"),
                cx,
            ),
        );
        vec![general, configuration, appearance, audio_notes]
    }

    fn environment_row(&self, cx: &mut Context<Self>) -> impl gpui_kit::IntoElement + use<> {
        let config = Config::global();
        let data = self.data.read(cx);
        let selected = data.settings.server_environment;
        let recording = data.recording.is_active();
        let overridden = config.has_server_override();
        let description = if overridden {
            getnotic_i18n::tr(
                "A server URL override is active. Remove it to use environment switching.",
            )
        } else if recording {
            getnotic_i18n::tr("Stop recording before changing the server environment.")
        } else {
            getnotic_i18n::tr(
                "Switching environments automatically restarts GetNotic. Sign-in is stored separately for each server.",
            )
        };
        let page = cx.entity();
        let help = format!("{}\n{}", config.base_url_for(selected), description);
        settings_row::row(
            "settings.serverEnvironment",
            getnotic_i18n::tr("Server environment"),
            Some(help.into()),
            h_flex().gap(px(8.)).items_center().child(
                settings_row::segmented(
                    "settings-server-environment",
                    &ServerEnvironment::ALL.map(|env| getnotic_i18n::tr(env.label())),
                    ServerEnvironment::ALL
                        .iter()
                        .position(|env| *env == selected)
                        .unwrap_or(0),
                    move |index, _, cx| {
                        if overridden {
                            return;
                        }
                        page.update(cx, |page, cx| {
                            page.switch_environment(ServerEnvironment::ALL[index], cx)
                        });
                    },
                    cx,
                )
                .when(recording || overridden, |row| row.opacity(0.5)),
            ),
            self.is_focused("settings.serverEnvironment"),
            cx,
        )
    }

    fn switch_environment(&mut self, environment: ServerEnvironment, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        if data.recording.is_active()
            || data.settings.server_environment == environment
            || Config::global().has_server_override()
        {
            return;
        }
        if !self
            .documents
            .update(cx, |documents, cx| documents.save_before_window_close(cx))
        {
            return;
        }
        let result = self.data.update(cx, |data, cx| {
            let mut settings = data.settings.clone();
            settings.server_environment = environment;
            data.import_settings(settings, cx)
        });
        if let Err(error) = result {
            self.data.update(cx, |data, cx| {
                data.show_error(
                    getnotic_i18n::format(
                        "Could not save environment: {err}",
                        &[("err", error.to_string())],
                    ),
                    cx,
                )
            });
            return;
        }
        let engine = cx
            .try_global::<crate::bridge::EngineHandle>()
            .map(|handle| handle.0.clone());
        cx.spawn(async move |_, cx| {
            if let Some(engine) = engine {
                cx.background_spawn(async move { engine.runtime().shutdown() })
                    .await;
            }
            cx.update(|cx| cx.restart());
        })
        .detach();
    }

    fn import_settings(
        data: Entity<crate::state::AppData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(getnotic_i18n::tr("Import settings").into()),
        });
        let baseline = data.read(cx).settings.clone();
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(mut selected))) = picker.await else {
                return;
            };
            let Some(path) = selected.pop() else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    let metadata = std::fs::metadata(&path)?;
                    anyhow::ensure!(
                        metadata.len() <= 1024 * 1024,
                        "Settings file is larger than 1 MiB."
                    );
                    let bytes = std::fs::read(path)?;
                    let (_, changed) = getnotic_core::Settings::import_json(&bytes, &baseline)?;
                    anyhow::Ok((bytes, changed, baseline))
                })
                .await;
            let _ = page.update_in(cx, |page, window, cx| match result {
                Err(_) => page.data.update(cx, |data, cx| {
                    data.show_error(
                        getnotic_i18n::tr(
                            "Could not import settings. Choose a valid settings JSON file.",
                        ),
                        cx,
                    )
                }),
                Ok((_, changed, _)) if changed.is_empty() => page.data.update(cx, |data, cx| {
                    data.show_message(getnotic_i18n::tr("Settings already match this file."), cx)
                }),
                Ok((bytes, changed, baseline)) => {
                    let mut description = getnotic_i18n::format(
                        "This file changes {0} settings: {1}",
                        &[
                            ("0", changed.len().to_string()),
                            ("1", changed.iter().map(|key| setting_field_label(key)).collect::<Vec<_>>().join(", ")),
                        ],
                    );
                    if changed.iter().any(|key| key == "retentionDays") {
                        let new_settings = getnotic_core::Settings::import_json(
                            &bytes,
                            &baseline,
                        );
                        if let Ok((new_settings, _)) = new_settings {
                            if new_settings.retention_days < baseline.retention_days {
                                description.push_str("\n");
                                description.push_str(&getnotic_i18n::format(
                                    "Retention will change from {0} to {1} days. This may remove older recordings during cleanup.",
                                    &[
                                        ("0", baseline.retention_days.to_string()),
                                        ("1", new_settings.retention_days.to_string()),
                                    ],
                                ));
                            }
                        }
                    }
                    let data = page.data.clone();
                    let previewed_changes = changed.clone();
                    let preview_baseline = baseline.clone();
                    window.open_alert_dialog(cx, move |alert, _, _| {
                        let data = data.clone();
                        let bytes = bytes.clone();
                        let previewed_changes = previewed_changes.clone();
                        let preview_baseline = preview_baseline.clone();
                        alert
                            .title(getnotic_i18n::tr("Apply imported settings?"))
                            .description(description.clone())
                            .confirm()
                            .ok_text(getnotic_i18n::tr("Apply"))
                            .cancel_text(getnotic_i18n::tr("Cancel"))
                            .on_ok(move |_, _, cx| {
                                let bytes = bytes.clone();
                                let preview_baseline = preview_baseline.clone();
                                data.update(cx, |data, cx| {
                                    if data.settings != preview_baseline {
                                        data.show_error(
                                            getnotic_i18n::tr(
                                                "Settings changed after the preview. Import the file again to review the latest changes.",
                                            ),
                                            cx,
                                        );
                                        return;
                                    }
                                    match getnotic_core::Settings::import_json(
                                        &bytes,
                                        &data.settings,
                                    ) {
                                        Err(_) => data.show_error(
                                            getnotic_i18n::tr(
                                                "Could not import settings. Choose a valid settings JSON file.",
                                            ),
                                            cx,
                                        ),
                                        Ok((_, changed)) if changed.is_empty() => data.show_message(
                                            getnotic_i18n::tr("Settings already match this file."),
                                            cx,
                                        ),
                                        Ok((_, changed)) if changed != previewed_changes => {
                                            data.show_error(
                                                getnotic_i18n::tr(
                                                    "Settings changed after the preview. Import the file again to review the latest changes.",
                                                ),
                                                cx,
                                            );
                                        }
                                        Ok((settings, _)) => match data.import_settings(settings, cx) {
                                            Ok(()) => data.show_message(
                                                getnotic_i18n::tr("Settings imported."),
                                                cx,
                                            ),
                                            Err(_) => data.show_error(
                                                getnotic_i18n::tr("Could not save imported settings."),
                                                cx,
                                            ),
                                        }
                                    }
                                });
                                true
                            })
                    });
                }
            });
        })
        .detach();
    }

    /// Mirrors macOS Settings → General → Updates: the automatic-check
    /// switch, the version with Check for Updates…, and the update on offer.
    fn updates_section(
        &mut self,
        settings: &getnotic_core::Settings,
        cx: &mut Context<Self>,
    ) -> Section {
        let Some(entity) = updates::global(cx) else {
            return Section::new(getnotic_i18n::tr("Updates"));
        };
        let updates = entity.read(cx);
        let enabled = updates.enabled();
        let busy = updates.busy();
        let status = updates::status_text(updates);
        let offer = updates.status.release().cloned().map(|release| {
            (
                updates::offer_text(updates, &release),
                updates.route(&release),
                release,
            )
        });
        let mut section = Section::new(getnotic_i18n::tr("Updates"));
        if enabled {
            section = section.row(
                "settings.checkForUpdates",
                self.toggle(
                    "settings.checkForUpdates",
                    getnotic_i18n::tr("Check for updates automatically"),
                    Some(getnotic_i18n::tr("Checks GitHub when GetNotic starts and once a day. Nothing is downloaded until you choose to install.")),
                    settings.check_for_updates,
                    |s, v| s.check_for_updates = v,
                    cx,
                ),
            );
        }
        let check = entity.clone();
        section = section.row(
            "settings.currentVersion",
            settings_row::row(
                "settings.currentVersion",
                getnotic_i18n::tr("Current version"),
                Some(status),
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(settings_row::value(env!("CARGO_PKG_VERSION"), cx))
                    .when(enabled, |row| {
                        row.child(
                            Button::new("settings-check-updates")
                                .outline()
                                .small()
                                .label(getnotic_i18n::tr("Check for Updates…"))
                                .disabled(busy)
                                .on_click(move |_, _, cx| {
                                    check.update(cx, |updates, cx| updates.check(true, cx))
                                }),
                        )
                    })
                    .child(settings_row::link_button(
                        "settings-releases",
                        getnotic_i18n::tr("Releases"),
                        |_, cx| cx.open_url(&format!("{REPOSITORY}/releases")),
                        cx,
                    )),
                self.is_focused("settings.currentVersion"),
                cx,
            ),
        );
        if let Some((help, route, release)) = offer {
            let install = entity.clone();
            let notes = release.feed.release_notes_url.clone();
            // A package manager's copy has nothing to download here.
            let action = match route {
                updates::Route::Install => Some(
                    Button::new("settings-install-update")
                        .primary()
                        .small()
                        .label(getnotic_i18n::tr("Install and Relaunch"))
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            install.update(cx, |updates, cx| updates.install(cx))
                        }),
                ),
                updates::Route::Download => Some(
                    Button::new("settings-download-update")
                        .outline()
                        .small()
                        .label(getnotic_i18n::tr("Download"))
                        .on_click(|_, _, cx| updates::open_release_page(cx)),
                ),
                updates::Route::PackageManager => None,
            };
            section = section.row(
                "settings.updateAvailable",
                settings_row::row(
                    "settings.updateAvailable",
                    getnotic_i18n::format(
                        "GetNotic {version} is available",
                        &[("version", release.version.to_string())],
                    ),
                    Some(help),
                    h_flex().gap(px(10.)).items_center().children(action).child(
                        settings_row::link_button(
                            "settings-release-notes",
                            getnotic_i18n::tr("Release Notes"),
                            move |_, cx| cx.open_url(&notes),
                            cx,
                        ),
                    ),
                    self.is_focused("settings.updateAvailable"),
                    cx,
                ),
            );
        }
        section
    }
}

fn setting_field_label(key: &str) -> String {
    let chars: Vec<_> = key.chars().collect();
    let mut words = String::new();
    for (index, character) in chars.iter().copied().enumerate() {
        if index > 0
            && character.is_ascii_uppercase()
            && (chars[index - 1].is_ascii_lowercase()
                || chars
                    .get(index + 1)
                    .is_some_and(|next| next.is_ascii_lowercase()))
        {
            words.push(' ');
        }
        words.push(character);
    }
    let mut chars = words.chars();
    chars.next().map_or(words.clone(), |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
