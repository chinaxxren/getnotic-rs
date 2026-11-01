//! General: startup, appearance, the Ask shortcut, updates and about.

use crate::i18n::h_flex;
use crate::updates;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Context, IntoElement as _, ParentElement as _, SharedString, Styled as _, div, px};
use getnotic_core::settings::{AppTheme, TextSize};

use super::{Section, SettingsPage, catalog};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::settings_row;

const THEMES: [AppTheme; 3] = [AppTheme::System, AppTheme::Light, AppTheme::Dark];
const SIZES: [TextSize; 5] = [
    TextSize::Small,
    TextSize::Standard,
    TextSize::Large,
    TextSize::Larger,
    TextSize::Largest,
];
pub const REPOSITORY: &str = "https://github.com/stevyhacker/GetNotic";

impl SettingsPage {
    pub(super) fn general_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let data = self.data.clone();
        let theme_index = THEMES
            .iter()
            .position(|t| *t == settings.app_theme)
            .unwrap_or(0);
        let size_index = SIZES
            .iter()
            .position(|t| *t == settings.text_size)
            .unwrap_or(1);

        let general = Section::new(getnotic_i18n::tr("General"))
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
                    getnotic_i18n::tr("Keep GetNotic running in the system tray"),
                    Some(getnotic_i18n::tr("Closing the window keeps GetNotic running in the system tray, ready to catch meetings. Quit from the tray menu.")),
                    settings.run_in_tray,
                    |s, v| s.run_in_tray = v,
                    cx,
                ),
            );

        let theme_data = data.clone();
        let size_data = data.clone();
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
                "settings.textSize",
                settings_row::row(
                    "settings.textSize",
                    getnotic_i18n::tr("Text size"),
                    Some(getnotic_i18n::tr("Scales text across GetNotic's windows.").into()),
                    settings_row::segmented(
                        "settings-text-size",
                        &SIZES.map(catalog::text_size_label),
                        size_index,
                        move |index, _, cx| {
                            let size = SIZES[index];
                            size_data.update(cx, |data, cx| {
                                data.update_settings(|s| s.text_size = size, cx)
                            });
                        },
                        cx,
                    ),
                    self.is_focused("settings.textSize"),
                    cx,
                ),
            )
            .row(
                "settings.textPreview",
                settings_row::content_row(
                    "settings.textPreview",
                    div()
                        .text_size(ty::BODY)
                        .text_color(cx.lb().text_secondary)
                        .child(crate::ui::text::paragraph(getnotic_i18n::tr("Meeting notes, transcripts, and actions will look like this."))),
                    false,
                    cx,
                ),
            );

        let shortcut_help: SharedString = getnotic_i18n::format("Press {0} in any app to search your work memory or ask a question. GetNotic registers only this shortcut and never reads other keystrokes.", &[("0", settings.quick_recall_shortcut.to_string())])
        .into();
        let shortcut_data = data.clone();
        let shortcut = Section::new(getnotic_i18n::tr("Shortcut"))
            .row(
                "settings.quickRecallEnabled",
                settings_row::row(
                    "settings.quickRecallEnabled",
                    getnotic_i18n::tr("Enable the system-wide Ask shortcut"),
                    Some(shortcut_help),
                    settings_row::switch(
                        "settings.quickRecallEnabled",
                        settings.quick_recall_enabled,
                        move |on, _, cx| {
                            shortcut_data.update(cx, |data, cx| {
                                data.update_settings(|s| s.quick_recall_enabled = on, cx)
                            })
                        },
                    ),
                    self.is_focused("settings.quickRecallEnabled"),
                    cx,
                ),
            )
            .row(
                "settings.quickRecallShortcut",
                settings_row::row(
                    "settings.quickRecallShortcut",
                    getnotic_i18n::tr("Ask shortcut"),
                    None,
                    self.quick_recall_shortcut.clone(),
                    self.is_focused("settings.quickRecallShortcut"),
                    cx,
                ),
            );

        let updates = self.updates_section(&settings, cx);
        // GetNotic account: signing out removes the saved token and user id
        // and returns to QR login. Not while a recording is running, which
        // still streams with the current login.
        let recording = self.data.read(cx).recording.is_active();
        let logout_data = self.data.clone();
        let account = Section::new("GetNotic 账号").row(
            "settings.getnoticLogout",
            settings_row::row(
                "settings.getnoticLogout",
                "登出",
                Some(
                    if recording {
                        "录音进行中，结束录音后才能登出。"
                    } else {
                        "删除此电脑上保存的登录信息，并返回扫码登录。会议记录保留在本机。"
                    }
                    .into(),
                ),
                Button::new("settings-getnotic-logout")
                    .outline()
                    .small()
                    .label("登出")
                    .disabled(recording)
                    .on_click(move |_, _, cx| {
                        logout_data.update(cx, |data, cx| data.log_out(cx))
                    })
                    .into_any_element(),
                false,
                cx,
            ),
        );

        vec![general, appearance, shortcut, updates, account]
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
        let busy = updates.status.busy();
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
