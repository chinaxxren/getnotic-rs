//! Non-focusing recording HUD shared by Linux and Windows.

use crate::pages::live_transcription::live_speaker;
use crate::state::AppData;
use crate::theme::LbThemeExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, list, point, px, relative, size,
};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::i18n::h_flex;
use crate::ui::{self, Ico};

const WIDTH: f32 = 360.;
const MIN_HEIGHT: f32 = 280.;
const MAX_HEIGHT: f32 = 480.;
const TOP_MARGIN: f32 = 24.;
const RIGHT_MARGIN: f32 = 24.;
const MAX_VISIBLE_LINES: usize = 200;
static HUD_VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn set_visible(visible: bool, cx: &mut App) {
    HUD_VISIBLE.store(visible, Ordering::Relaxed);
    sync(cx);
}

pub fn sync(cx: &mut App) {
    let data = AppData::global(cx);
    let recording = data.read(cx).recording.is_active();
    if !recording {
        HUD_VISIBLE.store(false, Ordering::Relaxed);
    }
    let active = recording && HUD_VISIBLE.load(Ordering::Relaxed);
    let existing = cx.try_global::<HudWindow>().map(|window| window.0);
    match (active, existing) {
        (false, Some(window)) => {
            let _ = window.update(cx, |_, window, _| window.remove_window());
            cx.remove_global::<HudWindow>();
        }
        (true, None) => {
            if let Some(handle) = open(cx) {
                cx.set_global(HudWindow(handle));
            }
        }
        _ => {}
    }
}

struct HudWindow(AnyWindowHandle);
impl gpui_kit::Global for HudWindow {}

fn open(cx: &mut App) -> Option<AnyWindowHandle> {
    let data = AppData::global(cx);
    let preview = data.read(cx).live_preview.clone();
    let size = size(px(WIDTH), px(initial_height(&preview.lines)));
    let display = cx.primary_display()?.bounds();
    let origin = point(
        display.origin.x + (display.size.width - size.width - px(RIGHT_MARGIN)).max(px(0.)),
        display.origin.y + px(TOP_MARGIN),
    );
    let options = |kind| WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })),
        titlebar: None,
        kind,
        focus: false,
        show: true,
        is_movable: true,
        is_resizable: true,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(getnotic_platform::APP_ID.into()),
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    let layer_kind = crate::windows::layer_surface(
        "getnotic-recording-hud",
        gpui_kit::layer_shell::Anchor::TopRight,
        Some((px(TOP_MARGIN), px(RIGHT_MARGIN), px(0.), px(0.))),
        gpui_kit::layer_shell::KeyboardInteractivity::None,
        gpui_kit::layer_shell::KeyboardInteractivity::OnDemand,
    );
    #[cfg(not(target_os = "linux"))]
    let layer_kind: Option<WindowKind> = None;

    let open_with_kind = |kind, cx: &mut App| {
        cx.open_window(options(kind), |window, cx| {
            window.set_window_title(getnotic_i18n::tr("Live transcript"));
            window.on_window_should_close(cx, |_, cx| {
                HUD_VISIBLE.store(false, Ordering::Relaxed);
                cx.remove_global::<HudWindow>();
                true
            });
            cx.new(Hud::new)
        })
    };
    let result = if let Some(kind) = layer_kind {
        open_with_kind(kind, cx).or_else(|_| open_with_kind(WindowKind::PopUp, cx))
    } else {
        open_with_kind(WindowKind::PopUp, cx)
    };
    result.ok().map(Into::into)
}

struct Hud {
    data: Entity<AppData>,
    transcript: ListState,
    seen_lines: usize,
    visible_lines: Vec<getnotic_engine::LiveLine>,
    first_visible: Option<(f64, String)>,
    live_follow: bool,
    _subscription: Subscription,
}

impl Hud {
    fn new(cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let subscription = cx.observe(&data, |_, _, cx| cx.notify());
        let transcript = ListState::new(0, ListAlignment::Top, px(600.));
        transcript.set_follow_mode(gpui_kit::FollowMode::Tail);
        Self {
            data,
            transcript,
            seen_lines: 0,
            visible_lines: Vec::new(),
            first_visible: None,
            live_follow: true,
            _subscription: subscription,
        }
    }

    fn sync_transcript(&mut self, cx: &mut Context<Self>) -> Vec<getnotic_engine::LiveLine> {
        let lines = self.data.read(cx).live_preview.lines.clone();
        let visible = visible_lines(&lines);
        let count = visible.len();
        let first = visible.first().map(|line| (line.time, line.text.clone()));

        if self.seen_lines > 0 && count == MAX_VISIBLE_LINES && first != self.first_visible {
            self.transcript.splice(0..self.seen_lines, count);
        } else {
            if count > self.seen_lines {
                self.transcript
                    .splice(self.seen_lines..self.seen_lines, count - self.seen_lines);
            } else if count < self.seen_lines {
                self.transcript.splice(count..self.seen_lines, 0);
            }
            for index in changed_line_indices(&self.visible_lines, visible) {
                self.transcript.splice(index..index + 1, 1);
            }
        }
        self.seen_lines = count;
        self.visible_lines = visible.to_vec();
        self.first_visible = first;
        visible.to_vec()
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        HUD_VISIBLE.store(false, Ordering::Relaxed);
        cx.remove_global::<HudWindow>();
        window.remove_window();
    }

    fn restore_main_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| {
            data.navigate(crate::state::Section::LiveTranscription, cx);
        });
        self.close(window, cx);
        crate::desktop::show_main_window(cx);
    }
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let data = self.data.read(cx);
        let preview = data.live_preview.clone();
        let network_notice = data
            .network_notice
            .map(getnotic_i18n::tr)
            .or_else(|| preview.network_notice());
        let lines = self.sync_transcript(cx);
        let status = preview_status(&preview);
        let status_color = match preview.state {
            getnotic_engine::LivePreviewState::Running if preview.working => lb.supporting,
            getnotic_engine::LivePreviewState::Failed(_) => lb.attention_text,
            _ => lb.text_secondary,
        };
        let page = cx.entity().downgrade();
        self.transcript.set_scroll_handler(move |event, _, cx| {
            let following = event.is_following_tail;
            let _ = page.update(cx, |this, cx| {
                if this.live_follow != following {
                    this.live_follow = following;
                    cx.notify();
                }
            });
        });
        let has_lines = !lines.is_empty();

        gpui_kit::div()
            .id("recording-hud")
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(lb.elevated)
            .border_1()
            .border_color(lb.separator)
            .child(
                h_flex()
                    .w_full()
                    .min_h(px(28.))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Live transcript")),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .max_w(px(100.))
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(status_color)
                                    .child(status),
                            )
                            .child(
                                Button::new("recording-hud-restore")
                                    .ghost()
                                    .small()
                                    .border_1()
                                    .border_color(lb.separator)
                                    .rounded(px(6.))
                                    .text_color(lb.text)
                                    .icon(ui::icon(Ico::AppWindow, px(14.), lb.text))
                                    .label(getnotic_i18n::tr("Main window"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.restore_main_window(window, cx);
                                    })),
                            ),
                    ),
            )
            .when_some(network_notice, |this, notice| {
                this.child(
                    div()
                        .text_size(px(12.))
                        .text_color(lb.attention_text)
                        .child(notice),
                )
            })
            .child(
                div()
                    .id("recording-hud-transcript")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .when(has_lines, |this| {
                        this.child(
                            list(
                                self.transcript.clone(),
                                cx.processor(move |this, index: usize, _, cx| {
                                    let data = this.data.read(cx);
                                    let lines = visible_lines(&data.live_preview.lines);
                                    let Some(line) = lines.get(index) else {
                                        return div().into_any_element();
                                    };
                                    let translation = (!line.translation.trim().is_empty())
                                        .then(|| line.translation.clone());
                                    v_flex()
                                        .w_full()
                                        .px(px(8.))
                                        .py(px(7.))
                                        .gap(px(3.))
                                        .rounded(px(6.))
                                        .when(line.live, |this| {
                                            this.bg(lb.group_fill)
                                                .border_1()
                                                .border_color(lb.separator)
                                        })
                                        .child(
                                            h_flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .text_size(px(10.))
                                                        .text_color(lb.text_secondary)
                                                        .child(getnotic_core::time::timer(
                                                            line.time,
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(lb.supporting)
                                                        .child(live_speaker(line).0),
                                                )
                                                .when(line.live, |this| {
                                                    this.child(
                                                        div()
                                                            .text_size(px(10.))
                                                            .text_color(lb.supporting)
                                                            .child(getnotic_i18n::tr(
                                                                "Transcribing",
                                                            )),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.))
                                                .line_height(relative(1.35))
                                                .text_color(lb.text)
                                                .child(line.text.clone()),
                                        )
                                        .when_some(translation, |this, text| {
                                            this.child(
                                                div()
                                                    .text_size(px(12.))
                                                    .line_height(relative(1.3))
                                                    .text_color(lb.text_secondary)
                                                    .child(text),
                                            )
                                        })
                                        .into_any_element()
                                }),
                            )
                            .size_full(),
                        )
                    })
                    .when(!has_lines, |this| {
                        this.flex()
                            .items_center()
                            .justify_center()
                            .px(px(18.))
                            .text_size(px(13.))
                            .text_color(lb.text_secondary)
                            .child(empty_message(&preview))
                    })
                    .when(has_lines && !self.transcript.is_following_tail(), |this| {
                        this.child(
                            Button::new("recording-hud-follow-latest")
                                .outline()
                                .small()
                                .icon(ui::icon(Ico::ArrowDown, px(13.), lb.text))
                                .label(getnotic_i18n::tr("Latest"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.live_follow = true;
                                    this.transcript.set_follow_mode(gpui_kit::FollowMode::Tail);
                                    cx.notify();
                                }))
                                .into_any_element(),
                        )
                    }),
            )
            .on_click(
                cx.listener(|this, event: &gpui_kit::ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.restore_main_window(window, cx);
                    }
                }),
            )
    }
}

fn visible_lines(lines: &[getnotic_engine::LiveLine]) -> &[getnotic_engine::LiveLine] {
    &lines[lines.len().saturating_sub(MAX_VISIBLE_LINES)..]
}

fn changed_line_indices(
    previous: &[getnotic_engine::LiveLine],
    current: &[getnotic_engine::LiveLine],
) -> Vec<usize> {
    previous
        .iter()
        .zip(current)
        .enumerate()
        .filter_map(|(index, (previous, current))| (previous != current).then_some(index))
        .collect()
}

fn initial_height(lines: &[getnotic_engine::LiveLine]) -> f32 {
    let lines = visible_lines(lines);
    let content_lines = lines
        .iter()
        .map(|line| {
            usize::max(1, line.text.chars().count().div_ceil(34))
                + if line.translation.is_empty() {
                    0
                } else {
                    usize::max(1, line.translation.chars().count().div_ceil(22))
                }
        })
        .sum::<usize>();
    (42. + content_lines as f32 * 22. + lines.len().saturating_sub(1) as f32 * 14.)
        .clamp(MIN_HEIGHT, MAX_HEIGHT)
}

fn preview_status(preview: &getnotic_engine::LivePreview) -> String {
    if let Some(status) = &preview.status {
        return status.clone();
    }
    match &preview.state {
        getnotic_engine::LivePreviewState::Off => getnotic_i18n::tr("Preview not started").into(),
        getnotic_engine::LivePreviewState::Running if preview.working => {
            getnotic_i18n::tr("Transcribing…").into()
        }
        getnotic_engine::LivePreviewState::Running => getnotic_i18n::tr("Live").into(),
        getnotic_engine::LivePreviewState::Paused => getnotic_i18n::tr("Preview paused").into(),
        getnotic_engine::LivePreviewState::Failed(message) => message.clone(),
    }
}

fn empty_message(preview: &getnotic_engine::LivePreview) -> String {
    if let Some(status) = &preview.status {
        return status.clone();
    }
    match &preview.state {
        getnotic_engine::LivePreviewState::Off => {
            getnotic_i18n::tr("Start live transcription to see captions here.").into()
        }
        getnotic_engine::LivePreviewState::Running => {
            getnotic_i18n::tr("Waiting for speech input…").into()
        }
        getnotic_engine::LivePreviewState::Paused => {
            getnotic_i18n::tr("Preview paused. Recording continues.").into()
        }
        getnotic_engine::LivePreviewState::Failed(message) => message.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use getnotic_engine::{LiveLine, LivePreviewState};

    #[test]
    fn floating_transcript_keeps_only_the_latest_two_hundred_lines() {
        let lines = (0..240)
            .map(|index| LiveLine {
                time: index as f64,
                text: index.to_string(),
                speaker: String::new(),
                translation: String::new(),
                live: false,
            })
            .collect::<Vec<_>>();
        let visible = visible_lines(&lines);
        assert_eq!(visible.len(), MAX_VISIBLE_LINES);
        assert_eq!(visible.first().unwrap().text, "40");
        assert_eq!(visible.last().unwrap().text, "239");
    }

    #[test]
    fn floating_window_height_tracks_transcript_content_with_bounds() {
        let line = LiveLine {
            time: 1.,
            text: "hello".into(),
            speaker: String::new(),
            translation: String::new(),
            live: false,
        };
        assert_eq!(initial_height(&[]), MIN_HEIGHT);
        assert_eq!(initial_height(std::slice::from_ref(&line)), MIN_HEIGHT);
        let long_line = LiveLine {
            text: "字幕".repeat(250),
            ..line.clone()
        };
        assert!(initial_height(&[long_line]) > MIN_HEIGHT);
        assert_eq!(initial_height(&vec![line; MAX_VISIBLE_LINES]), MAX_HEIGHT);
    }

    #[test]
    fn floating_transcript_refreshes_older_lines_when_translation_arrives() {
        let mut previous = LiveLine {
            time: 1.,
            text: "Hello".into(),
            speaker: "1".into(),
            translation: String::new(),
            live: false,
        };
        let mut current = previous.clone();
        current.translation = "你好".into();
        let unchanged = LiveLine {
            time: 2.,
            text: "Next".into(),
            ..previous.clone()
        };

        assert_eq!(
            changed_line_indices(
                &[previous.clone(), unchanged.clone()],
                &[current.clone(), unchanged.clone()]
            ),
            vec![0]
        );
        previous.translation = current.translation.clone();
        assert!(
            changed_line_indices(&[previous, unchanged.clone()], &[current, unchanged]).is_empty()
        );
    }

    #[test]
    fn floating_transcript_exposes_waiting_paused_and_error_states() {
        let mut preview = getnotic_engine::LivePreview {
            state: LivePreviewState::Running,
            ..Default::default()
        };
        assert_eq!(
            empty_message(&preview),
            getnotic_i18n::tr("Waiting for speech input…")
        );
        preview.state = LivePreviewState::Paused;
        assert_eq!(
            empty_message(&preview),
            getnotic_i18n::tr("Preview paused. Recording continues.")
        );
        preview.state = LivePreviewState::Failed("model missing".into());
        assert_eq!(empty_message(&preview), "model missing");
    }
}
