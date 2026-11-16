//! First launch: optional login followed by a user-requested audio-device check.

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, TitleBar, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowBackgroundAppearance, WindowBounds,
    WindowKind, WindowOptions, div, px, size,
};

use crate::auth::LoginPage;
use crate::state::AppData;
use crate::theme::{FONT_FAMILY, LbThemeExt as _, ty};
use crate::ui::{self, Ico};

const WIDTH: f32 = 650.;
const HEIGHT: f32 = 480.;

#[derive(Clone, Default)]
enum AudioStatus {
    #[default]
    NotChecked,
    Checking,
    Available(String),
    NeedsPermission,
    PermissionDenied,
    Unavailable,
}

#[derive(Clone, Copy)]
enum AudioPermission {
    Microphone,
    SystemAudio,
}

#[derive(Clone, Default)]
struct AudioChecks {
    microphone: AudioStatus,
    system: AudioStatus,
}

impl AudioChecks {
    fn checking() -> Self {
        Self {
            microphone: AudioStatus::Checking,
            system: AudioStatus::Checking,
        }
    }

    fn is_checking(&self) -> bool {
        matches!(&self.microphone, AudioStatus::Checking)
    }

    fn status(status: &AudioStatus) -> String {
        match status {
            AudioStatus::NotChecked => getnotic_i18n::tr("Not checked").into(),
            AudioStatus::Checking => getnotic_i18n::tr("Checking…").into(),
            AudioStatus::Available(device) => {
                getnotic_i18n::format("Available: {device}", &[("device", device.clone())])
            }
            AudioStatus::NeedsPermission => getnotic_i18n::tr("Permission needed").into(),
            AudioStatus::PermissionDenied => {
                getnotic_i18n::tr("Permission denied · Open system settings").into()
            }
            AudioStatus::Unavailable => getnotic_i18n::tr("Unavailable").into(),
        }
    }
}

/// Opens the welcome window, or brings it forward.
pub fn open(cx: &mut App) {
    let existing = super::secondary(cx).onboarding;
    if super::activate(existing, cx) {
        return;
    }
    let kind = window_kind(&getnotic_platform::session::desktop());
    #[cfg(target_os = "linux")]
    if kind == WindowKind::Floating {
        super::when_focused(cx, move |cx| open_window(kind, cx));
        return;
    }
    open_window(kind, cx);
}

fn window_kind(desktop: &getnotic_platform::session::Desktop) -> WindowKind {
    if desktop.tiles_windows() {
        WindowKind::Floating
    } else {
        WindowKind::Normal
    }
}

fn open_window(kind: WindowKind, cx: &mut App) {
    let existing = super::secondary(cx).onboarding;
    if super::activate(existing, cx) {
        return;
    }
    let bounds = cx
        .windows()
        .into_iter()
        .filter_map(|handle| handle.update(cx, |_, window, _| window.bounds()).ok())
        .max_by(|a, b| {
            a.size
                .width
                .partial_cmp(&b.size.width)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or_else(|| Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind,
        titlebar: None,
        is_movable: false,
        is_resizable: true,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("com.getnotic.desktopapp".into()),
        #[cfg(target_os = "linux")]
        window_decorations: Some(gpui_kit::WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title(getnotic_i18n::tr("Welcome to GetNotic"));
        let data = AppData::global(cx);
        window.on_window_should_close(cx, move |_, cx| data.read(cx).settings.onboarding_completed);
        cx.new(|cx| Onboarding::new(cx))
    }) {
        Ok((handle, _)) => super::secondary(cx).onboarding = Some(handle),
        Err(err) => log::error!("could not open onboarding: {err:#}"),
    }
}

pub struct Onboarding {
    data: Entity<AppData>,
    checks: AudioChecks,
    system_permission_requested: bool,
    login: Entity<LoginPage>,
    _data_subscription: gpui_kit::Subscription,
    selected_mode: getnotic_core::settings::ModelSource,
    step: u8,
}

impl Onboarding {
    fn new(cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let selected_mode = data.read(cx).settings.model_source;
        let subscription = cx.observe(&data, |this, data, cx| {
            if data.read(cx).auth_state == crate::state::AuthState::LoggedIn {
                if this.step == 0 {
                    this.selected_mode = getnotic_core::settings::ModelSource::Official;
                    this.step = 1;
                }
            }
            cx.notify();
        });
        let login = cx.new(|_| LoginPage::new());
        if data.read(cx).auth_state != crate::state::AuthState::LoggedIn {
            login.update(cx, |login, cx| login.request_qr(cx));
        }
        Self {
            data,
            checks: AudioChecks::default(),
            system_permission_requested: false,
            login,
            _data_subscription: subscription,
            selected_mode,
            step: 0,
        }
    }

    fn check_audio(&mut self, cx: &mut Context<Self>) {
        if self.checks.is_checking() {
            return;
        }
        let microphone = self.data.read(cx).settings.microphone_device.clone();
        let system_permission_requested = self.system_permission_requested;
        self.checks = AudioChecks::checking();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (microphone, system) = cx
                .background_spawn(async move {
                    #[cfg(target_os = "macos")]
                    let microphone = match getnotic_platform::microphone_permission_status() {
                        getnotic_platform::PermissionStatus::NotDetermined => {
                            AudioStatus::NeedsPermission
                        }
                        getnotic_platform::PermissionStatus::Denied => {
                            AudioStatus::PermissionDenied
                        }
                        getnotic_platform::PermissionStatus::Granted => {
                            match getnotic_audio::probe_input(Some(&microphone)) {
                                Ok(device) => AudioStatus::Available(device.name),
                                Err(error) => {
                                    log::info!("onboarding microphone check failed: {error:#}");
                                    AudioStatus::Unavailable
                                }
                            }
                        }
                    };
                    #[cfg(not(target_os = "macos"))]
                    let microphone = match getnotic_audio::probe_input(Some(&microphone)) {
                        Ok(device) => AudioStatus::Available(device.name),
                        Err(error) => {
                            log::info!("onboarding microphone check failed: {error:#}");
                            AudioStatus::Unavailable
                        }
                    };
                    #[cfg(target_os = "macos")]
                    let system = if !getnotic_platform::system_audio_permission_granted() {
                        if system_permission_requested {
                            AudioStatus::PermissionDenied
                        } else {
                            AudioStatus::NeedsPermission
                        }
                    } else {
                        match getnotic_audio::probe_system_audio() {
                            Ok(device) => AudioStatus::Available(device),
                            Err(error) => {
                                log::info!("onboarding system-audio check failed: {error:#}");
                                AudioStatus::Unavailable
                            }
                        }
                    };
                    #[cfg(not(target_os = "macos"))]
                    let system = match getnotic_audio::probe_system_audio() {
                        Ok(device) => AudioStatus::Available(device),
                        Err(error) => {
                            log::info!("onboarding system-audio check failed: {error:#}");
                            AudioStatus::Unavailable
                        }
                    };
                    (microphone, system)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.checks = AudioChecks { microphone, system };
                cx.notify();
            });
        })
        .detach();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| {
            data.update_settings(
                |settings| {
                    settings.onboarding_completed = true;
                    apply_mode(settings, self.selected_mode);
                },
                cx,
            )
        });
        super::secondary(cx).onboarding = None;
        window.remove_window();
    }

    fn render_content(&self, cx: &mut Context<Self>) -> Div {
        let lb = cx.lb().clone();
        let page = cx.entity();
        let checks = self.checks.clone();
        v_flex()
            .gap(px(8.))
            .when(self.step == 0, |this| this.child(self.login.clone()))
            .when(self.step == 1, |this| {
                this.child(
                    div()
                        .text_size(px(24.))
                        .font_weight(FontWeight::BOLD)
                        .child(getnotic_i18n::tr("Prepare recording")),
                )
                .child(text(
                    getnotic_i18n::tr("Check the microphone and system audio before recording."),
                    lb.text_secondary,
                ))
                .child(
                    v_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(ui::panel(cx).h(px(96.)).w_full().child(audio_row(
                            Ico::Mic,
                            getnotic_i18n::tr("Microphone"),
                            &checks.microphone,
                            AudioPermission::Microphone,
                            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Microphone",
                            checks.is_checking(),
                            page.clone(),
                            cx,
                        )))
                        .child(ui::panel(cx).h(px(96.)).w_full().child(audio_row(
                            Ico::Volume2,
                            getnotic_i18n::tr("System audio"),
                            &checks.system,
                            AudioPermission::SystemAudio,
                            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ScreenCapture",
                            checks.is_checking(),
                            page.clone(),
                            cx,
                        )))
                )
            })
            .when(self.step == 1, |this| {
                this.child(text(
                getnotic_i18n::tr("Audio samples are discarded immediately and are never saved. You can continue if a device is unavailable and check again later."),
                lb.text_secondary,
                ))
            })
            .when(self.step == 1 && cfg!(target_os = "windows"), |this| {
                this.child(text(
                    getnotic_i18n::tr("Windows manages microphone access under Privacy & security. System audio uses WASAPI loopback and normally needs no separate permission."),
                    lb.text_secondary,
                ))
            })
            .when(self.step == 1 && cfg!(target_os = "linux"), |this| {
                this.child(text(
                    getnotic_i18n::tr("Linux checks the current PulseAudio or PipeWire session. Native desktop installs do not show a separate app permission prompt."),
                    lb.text_secondary,
                ))
            })
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title(getnotic_i18n::tr("Welcome to GetNotic"));
        let lb = cx.lb().clone();
        let body = self.render_content(cx);
        let logged_in = self.data.read(cx).auth_state == crate::state::AuthState::LoggedIn;
        h_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w_full()
                .h_full()
                .min_w(px(WIDTH))
                .min_h(px(HEIGHT))
                .max_w(px(760.))
                .max_h(px(640.))
                .font_family(FONT_FAMILY)
                .text_align(crate::i18n::interface_alignment())
                .bg(lb.window)
                .text_color(lb.text)
                .rounded(px(16.))
                .overflow_hidden()
                .child(
                    TitleBar::new()
                        .bg(lb.title_bar)
                        .border_color(lb.separator)
                        .child(
                            div()
                                .absolute()
                                .w_full()
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(ty::SECONDARY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(lb.text_secondary)
                                .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                    "Welcome to GetNotic",
                                ))),
                        ),
                )
                .child(
                    div()
                        .id("onboarding-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(div().p(px(20.)).w_full().child(body)),
                )
                .child(ui::divider(cx))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .p(px(16.))
                        .when(self.step == 0, |row| {
                            row.child(
                                h_flex()
                                    .w_full()
                                    .justify_between()
                                    .child(
                                        Button::new("onboarding-use-local")
                                            .outline()
                                            .label(getnotic_i18n::tr("Skip"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.selected_mode = getnotic_core::settings::ModelSource::Local;
                                                this.step = 1;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("onboarding-next")
                                            .primary()
                                            .label(getnotic_i18n::tr("Next"))
                                            .disabled(!logged_in)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.data.read(cx).auth_state
                                                    == crate::state::AuthState::LoggedIn
                                                {
                                                    this.selected_mode =
                                                        getnotic_core::settings::ModelSource::Official;
                                                    this.step = 1;
                                                }
                                                cx.notify();
                                            })),
                                    ),
                            )
                        })
                        .when(self.step == 1, |row| {
                            row.child(
                                h_flex()
                                    .justify_between()
                                    .w_full()
                                    .child(
                                        Button::new("onboarding-back")
                                            .outline()
                                            .label(getnotic_i18n::tr("Back"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.step = 0;
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("onboarding-finish")
                                            .primary()
                                            .label(getnotic_i18n::tr("Finish setup"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.finish(window, cx)
                                            })),
                                    ),
                            )
                        })
                ),
        )
    }
}

fn text(content: impl Into<SharedString>, color: gpui_kit::Hsla) -> Div {
    div()
        .text_size(ty::BODY)
        .line_height(px(20.))
        .text_color(color)
        .child(crate::ui::text::paragraph(content))
}

fn apply_mode(settings: &mut getnotic_core::Settings, mode: getnotic_core::settings::ModelSource) {
    let official = mode == getnotic_core::settings::ModelSource::Official;
    settings.model_source = if official {
        getnotic_core::settings::ModelSource::Official
    } else {
        getnotic_core::settings::ModelSource::Local
    };
    settings.official_notes_enabled = official;
    settings.local_notes_enabled = !official;
}

#[cfg(test)]
mod tests {
    use super::apply_mode;
    use getnotic_core::settings::ModelSource;

    #[test]
    fn onboarding_mode_selection_is_not_inferred_from_login() {
        let mut settings = getnotic_core::Settings::default();
        apply_mode(&mut settings, ModelSource::Local);
        assert_eq!(settings.model_source, ModelSource::Local);
        assert!(settings.local_notes_enabled);
        assert!(!settings.official_notes_enabled);

        apply_mode(&mut settings, ModelSource::Official);
        assert_eq!(settings.model_source, ModelSource::Official);
        assert!(settings.official_notes_enabled);
        assert!(!settings.local_notes_enabled);
    }
}

fn audio_row(
    icon: Ico,
    title: &'static str,
    status: &AudioStatus,
    permission: AudioPermission,
    settings_url: &'static str,
    checking: bool,
    page: Entity<Onboarding>,
    cx: &App,
) -> AnyElement {
    let lb = cx.lb();
    let available = matches!(status, AudioStatus::Available(_));
    let needs_permission = matches!(status, AudioStatus::NeedsPermission);
    let permission_denied = matches!(status, AudioStatus::PermissionDenied);
    #[cfg(target_os = "windows")]
    let unavailable = matches!(status, AudioStatus::Unavailable);
    let tint = if available {
        lb.success_text
    } else if needs_permission || permission_denied {
        lb.attention_text
    } else {
        lb.text_secondary
    };
    #[cfg(target_os = "macos")]
    let settings: Option<AnyElement> = permission_denied.then(|| {
        Button::new(format!("onboarding-settings-{title}"))
            .outline()
            .label(getnotic_i18n::tr("Open system settings"))
            .on_click(move |_, _, cx| cx.open_url(settings_url))
            .into_any_element()
    });
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let settings: Option<AnyElement> = None;
    #[cfg(target_os = "windows")]
    let settings: Option<AnyElement> = unavailable.then(|| {
        let url = match permission {
            AudioPermission::Microphone => "ms-settings:privacy-microphone",
            AudioPermission::SystemAudio => "ms-settings:sound",
        };
        Button::new(format!("onboarding-settings-{title}"))
            .outline()
            .label(getnotic_i18n::tr("Open system settings"))
            .on_click(move |_, _, cx| cx.open_url(url))
            .into_any_element()
    });
    let page_for_action = page.clone();
    v_flex()
        .gap(px(8.))
        .child(
            h_flex()
                .gap(px(12.))
                .items_center()
                .child(ui::icon_tile(icon, lb.accent_text, px(32.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(lb.text)
                        .child(title),
                )
                .child(
                    Button::new(format!("onboarding-check-{title}"))
                        .outline()
                        .w(px(126.))
                        .label(if checking {
                            getnotic_i18n::tr("Checking…")
                        } else if needs_permission {
                            getnotic_i18n::tr("Grant access")
                        } else {
                            getnotic_i18n::tr("Check audio")
                        })
                        .disabled(checking)
                        .on_click(move |_, _, cx| {
                            if needs_permission {
                                #[cfg(target_os = "macos")]
                                match permission {
                                    AudioPermission::Microphone => {
                                        getnotic_platform::request_microphone_permission();
                                    }
                                    AudioPermission::SystemAudio => {
                                        if !getnotic_platform::request_system_audio_permission() {
                                            cx.open_url(settings_url);
                                        }
                                    }
                                }
                                #[cfg(not(target_os = "macos"))]
                                let _ = permission;

                                page_for_action.update(cx, |this, cx| {
                                    if matches!(permission, AudioPermission::SystemAudio) {
                                        this.system_permission_requested = true;
                                    }
                                    this.checks = AudioChecks::default();
                                    cx.notify();
                                });
                                let page = page_for_action.clone();
                                cx.spawn(async move |cx| {
                                    smol::Timer::after(std::time::Duration::from_millis(900)).await;
                                    let _ = page.update(cx, |this, cx| this.check_audio(cx));
                                })
                                .detach();
                            } else {
                                page_for_action.update(cx, |this, cx| this.check_audio(cx));
                            }
                        }),
                )
                .when_some(settings, |row, button| row.child(button)),
        )
        .child(
            div()
                .ml(px(44.))
                .min_w_0()
                .text_size(ty::SECONDARY)
                .text_color(tint)
                .truncate()
                .child(AudioChecks::status(status)),
        )
        .into_any_element()
}
