//! First launch: interface language and a user-requested audio-device check.

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, TitleBar, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowBounds, WindowKind, WindowOptions,
    div, img, px, size,
};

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
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some("com.getnotic.desktopapp".into()),
        #[cfg(target_os = "linux")]
        window_decorations: Some(gpui_kit::WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    match gpui_kit::open_window(options, cx, |window, cx| {
        window.set_window_title(getnotic_i18n::tr("Welcome to GetNotic"));
        cx.new(|cx| Onboarding::new(cx))
    }) {
        Ok((handle, _)) => super::secondary(cx).onboarding = Some(handle),
        Err(err) => log::error!("could not open onboarding: {err:#}"),
    }
}

pub struct Onboarding {
    data: Entity<AppData>,
    checks: AudioChecks,
}

impl Onboarding {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            data: AppData::global(cx),
            checks: AudioChecks::default(),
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
            data.update_settings(|settings| settings.onboarding_completed = true, cx)
        });
        super::secondary(cx).onboarding = None;
        window.remove_window();
    }

    fn render_content(&self, cx: &mut Context<Self>) -> Div {
        let lb = cx.lb().clone();
        let page = cx.entity();
        let checks = self.checks.clone();
        v_flex()
            .gap(px(16.))
            .child(text(
                getnotic_i18n::tr("Choose your interface language, then check the microphone and system audio you plan to use."),
                lb.text_secondary,
            ))
            .child(
                ui::panel(cx).child(
                    v_flex()
                        .gap(px(14.))
                        .child(audio_row(
                            Ico::Mic,
                            getnotic_i18n::tr("Microphone"),
                            getnotic_i18n::tr("Checks that the microphone can be opened."),
                            &checks.microphone,
                            cx,
                        ))
                        .child(ui::divider(cx))
                        .child(audio_row(
                            Ico::Volume2,
                            getnotic_i18n::tr("System audio"),
                            getnotic_i18n::tr("Checks that system audio can be opened."),
                            &checks.system,
                            cx,
                        )),
                ),
            )
            .child(text(
                getnotic_i18n::tr("Audio samples are discarded immediately and are never saved. You can continue if a device is unavailable and check again later."),
                lb.text_secondary,
            ))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        Button::new("onboarding-check-audio")
                            .outline()
                            .label(if checks.is_checking() {
                                getnotic_i18n::tr("Checking…")
                            } else if matches!(&checks.microphone, AudioStatus::NotChecked) {
                                getnotic_i18n::tr("Check audio")
                            } else {
                                getnotic_i18n::tr("Check again")
                            })
                            .disabled(checks.is_checking())
                            .on_click(move |_, _, cx| {
                                page.update(cx, |this, cx| this.check_audio(cx))
                            }),
                    ),
            )
    }
}

impl Render for Onboarding {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_window_title(getnotic_i18n::tr("Welcome to GetNotic"));
        let lb = cx.lb().clone();
        let body = self.render_content(cx);
        v_flex()
            .size_full()
            .font_family(FONT_FAMILY)
            .text_align(crate::i18n::interface_alignment())
            .bg(lb.window)
            .text_color(lb.text)
            .child(
                TitleBar::new()
                    .bg(lb.title_bar)
                    .border_color(lb.separator)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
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
                v_flex()
                    .items_center()
                    .gap(px(14.))
                    .px(metric::DETAIL_PADDING)
                    .pt(px(20.))
                    .pb(px(8.))
                    .child(crate::i18n::language_picker("onboarding-language", cx))
                    .child(img("brand/getnotic.png").size(px(56.)))
                    .child(
                        div()
                            .text_center()
                            .text_size(ty::PAGE_TITLE)
                            .font_weight(FontWeight::BOLD)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Set Up Audio")),
                    ),
            )
            .child(
                div()
                    .id("onboarding-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().p(px(24.)).w_full().child(body)),
            )
            .child(ui::divider(cx))
            .child(
                h_flex().justify_end().p(px(20.)).child(
                    Button::new("onboarding-finish")
                        .primary()
                        .label(getnotic_i18n::tr("Finish setup"))
                        .on_click(cx.listener(|this, _, window, cx| this.finish(window, cx))),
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

fn audio_row(
    icon: Ico,
    title: &'static str,
    detail: &'static str,
    status: &AudioStatus,
    cx: &App,
) -> AnyElement {
    let lb = cx.lb();
    let available = matches!(status, AudioStatus::Available(_));
    let tint = if available {
        lb.success_text
    } else {
        lb.text_secondary
    };
    h_flex()
        .gap(px(12.))
        .items_start()
        .child(ui::icon_tile(icon, lb.accent_text, px(32.)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(ty::BODY)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(lb.text)
                        .child(title),
                )
                .child(text(detail, lb.text_secondary))
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(tint)
                        .child(AudioChecks::status(status)),
                ),
        )
        .into_any_element()
}
