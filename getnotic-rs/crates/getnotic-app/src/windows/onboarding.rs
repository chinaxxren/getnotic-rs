//! First launch: interface language and a user-requested audio-device check.

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, TitleBar, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, px, size,
};

use crate::auth::LoginPage;
use crate::state::AppData;
use crate::theme::{FONT_FAMILY, LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico};

const WIDTH: f32 = 650.;
const HEIGHT: f32 = 480.;

#[derive(Clone, Default)]
enum AudioStatus {
    #[default]
    NotChecked,
    Checking,
    Available(String),
    Unavailable,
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
        is_resizable: false,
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
    login: Entity<LoginPage>,
    login_open: bool,
    step: u8,
}

impl Onboarding {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            data: AppData::global(cx),
            checks: AudioChecks::default(),
            login: cx.new(|_| LoginPage::new()),
            login_open: false,
            step: 0,
        }
    }

    fn check_audio(&mut self, cx: &mut Context<Self>) {
        if self.checks.is_checking() {
            return;
        }
        let microphone = self.data.read(cx).settings.microphone_device.clone();
        self.checks = AudioChecks::checking();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (microphone, system) = cx
                .background_spawn(async move {
                    let microphone = match getnotic_audio::probe_input(Some(&microphone)) {
                        Ok(device) => AudioStatus::Available(device.name),
                        Err(error) => {
                            log::info!("onboarding microphone check failed: {error:#}");
                            AudioStatus::Unavailable
                        }
                    };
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
            let logged_in = data.auth_state == crate::state::AuthState::LoggedIn;
            data.update_settings(
                |settings| {
                    settings.onboarding_completed = true;
                    if logged_in {
                        settings.model_source = getnotic_core::settings::ModelSource::Official;
                        settings.official_notes_enabled = true;
                    } else {
                        settings.model_source = getnotic_core::settings::ModelSource::Local;
                        settings.official_notes_enabled = false;
                        settings.local_notes_enabled = true;
                    }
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
            .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(
                if self.step == 0 {
                    getnotic_i18n::tr("Choose how to use audio notes")
                } else {
                    getnotic_i18n::tr("Prepare recording")
                },
            ))
            .child(text(
                if self.step == 0 {
                    getnotic_i18n::tr("Choose your audio note mode.")
                } else {
                    getnotic_i18n::tr("Check the microphone and system audio before recording.")
                },
                lb.text_secondary,
            ))
            .when(self.step == 0, |this| {
                this.child(
                ui::panel(cx).child(
                    v_flex()
                        .gap(px(12.))
                        .child(mode_description(
                            getnotic_i18n::tr("Official mode"),
                            getnotic_i18n::tr("Official mode: official audio notes and real-time transcription. Recordings are sent to GetNotic."),
                            lb.text_secondary,
                        ))
                        .child(mode_description(
                            getnotic_i18n::tr("Local mode"),
                            getnotic_i18n::tr("Local mode: recordings and transcription stay on this PC."),
                            lb.text_secondary,
                        )),
                ),
            )
            })
            .when(self.step == 1, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .gap(px(10.))
                        .child(ui::panel(cx).h(px(96.)).w_full().child(audio_row(
                            Ico::Mic,
                            getnotic_i18n::tr("Microphone"),
                            &checks.microphone,
                            "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_Microphone",
                            checks.is_checking(),
                            page.clone(),
                            cx,
                        )))
                        .child(ui::panel(cx).h(px(96.)).w_full().child(audio_row(
                            Ico::Volume2,
                            getnotic_i18n::tr("System audio"),
                            &checks.system,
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
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title(getnotic_i18n::tr("Welcome to GetNotic"));
        let lb = cx.lb().clone();
        let body = self.render_content(cx);
        let login = self.login.clone();
        h_flex().size_full().items_center().justify_center().child(
            v_flex()
                .w(px(WIDTH))
                .h(px(HEIGHT))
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
                .when(self.step == 0, |this| {
                    this.child(
                        v_flex()
                            .items_center()
                            .px(metric::DETAIL_PADDING)
                            .py(px(10.))
                            .child(crate::i18n::language_picker("onboarding-language", cx)),
                    )
                })
                .child(
                    div()
                        .id("onboarding-body")
                        .flex_1()
                        .min_h_0()
                        .child(div().p(px(20.)).w_full().child(body)),
                )
                .child(ui::divider(cx))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .p(px(16.))
                        .when(self.step == 0, |row| {
                            let logged_in =
                                self.data.read(cx).auth_state == crate::state::AuthState::LoggedIn;
                            if logged_in {
                                row.child(
                                    Button::new("onboarding-next")
                                        .primary()
                                        .label(getnotic_i18n::tr("Next"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.step = 1;
                                            cx.notify();
                                        })),
                                )
                            } else {
                                row.child(
                                    h_flex()
                                        .justify_between()
                                        .w_full()
                                        .child(
                                            Button::new("onboarding-local")
                                                .outline()
                                                .label(getnotic_i18n::tr("Local mode"))
                                                .on_click(cx.listener(|this, _, _window, cx| {
                                                    this.step = 1;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("onboarding-login")
                                                .primary()
                                                .w(px(136.))
                                                .label(getnotic_i18n::tr("Sign in to GetNotic"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.login_open = true;
                                                    this.login.update(cx, |login, cx| {
                                                        login.request_qr(cx);
                                                    });
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            }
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
                        }),
                )
                .when(self.login_open, |this| {
                    this.child(
                        div()
                            .absolute()
                            .top(px(34.))
                            .left(px((WIDTH - 360.) / 2.))
                            .w(px(360.))
                            .h(px(400.))
                            .rounded(metric::GROUP_RADIUS)
                            .bg(lb.window)
                            .border_1()
                            .border_color(lb.group_stroke)
                            .shadow_lg()
                            .child(login)
                            .child(
                                div().absolute().top(px(8.)).right(px(8.)).child(
                                    Button::new("onboarding-login-close")
                                        .ghost()
                                        .label(getnotic_i18n::tr("Close"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.login_open = false;
                                            cx.notify();
                                        })),
                                ),
                            ),
                    )
                }),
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

fn mode_description(
    title: impl Into<SharedString>,
    description: impl Into<SharedString>,
    color: gpui_kit::Hsla,
) -> Div {
    let title = title.into();
    v_flex()
        .gap(px(3.))
        .child(
            div()
                .text_size(ty::BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(text(description, color))
}

fn audio_row(
    icon: Ico,
    title: &'static str,
    status: &AudioStatus,
    settings_url: &'static str,
    checking: bool,
    page: Entity<Onboarding>,
    cx: &App,
) -> AnyElement {
    let lb = cx.lb();
    let available = matches!(status, AudioStatus::Available(_));
    let unavailable = matches!(status, AudioStatus::Unavailable);
    let tint = if available {
        lb.success_text
    } else {
        lb.text_secondary
    };
    #[cfg(target_os = "macos")]
    let settings: Option<AnyElement> = unavailable.then(|| {
        Button::new(format!("onboarding-settings-{title}"))
            .outline()
            .label(getnotic_i18n::tr("Open macOS privacy settings"))
            .on_click(move |_, _, cx| cx.open_url(settings_url))
            .into_any_element()
    });
    #[cfg(not(target_os = "macos"))]
    let settings: Option<AnyElement> = {
        let _ = settings_url;
        None
    };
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
                        .w(px(96.))
                        .label(if checking {
                            getnotic_i18n::tr("Checking…")
                        } else {
                            getnotic_i18n::tr("Check audio")
                        })
                        .disabled(checking)
                        .on_click(move |_, _, cx| page.update(cx, |this, cx| this.check_audio(cx))),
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
