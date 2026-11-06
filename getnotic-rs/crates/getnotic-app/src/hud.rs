//! Non-focusing recording HUD shared by Linux and Windows.

use std::time::Duration;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point, px, size};
use crate::state::{AppData, RecordingState};
use crate::theme::LbThemeExt as _;
use crate::ui::{self, Ico};

const SIZE: (f32, f32) = (320., 40.);
const BOTTOM_MARGIN: f32 = 64.;

pub fn sync(cx: &mut App) {
    let active = AppData::global(cx).read(cx).recording.is_active();
    let existing = cx.try_global::<HudWindow>().map(|window| window.0);
    match (active, existing) {
        (false, Some(window)) => { let _ = window.update(cx, |_, window, _| window.remove_window()); cx.remove_global::<HudWindow>(); }
        (true, None) => if let Some(handle) = open(cx) { cx.set_global(HudWindow(handle)); },
        _ => {}
    }
}

struct HudWindow(AnyWindowHandle);
impl gpui_kit::Global for HudWindow {}

fn open(cx: &mut App) -> Option<AnyWindowHandle> {
    let size = size(px(SIZE.0), px(SIZE.1));
    let display = cx.primary_display()?.bounds();
    let origin = point(display.origin.x + (display.size.width - size.width) / 2., display.origin.y + display.size.height - size.height - px(BOTTOM_MARGIN));
    cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })), titlebar: None, kind: WindowKind::PopUp, focus: false, show: true, is_movable: false, is_resizable: false, window_background: WindowBackgroundAppearance::Transparent, app_id: Some(getnotic_platform::APP_ID.into()), ..Default::default() }, |_, cx| cx.new(Hud::new)).ok().map(Into::into)
}

struct Hud { data: Entity<AppData>, _subscription: Subscription }
impl Hud {
    fn new(cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let subscription = cx.observe(&data, |_, _, cx| cx.notify());
        cx.spawn(async move |this, cx| { loop { smol::Timer::after(Duration::from_millis(80)).await; if this.update(cx, |_, cx| cx.notify()).is_err() { break; } } }).detach();
        Self { data, _subscription: subscription }
    }
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let snapshot = self.data.read(cx);
        let level = match &snapshot.recording { RecordingState::Recording { mic_level, .. } => *mic_level, RecordingState::Idle => 0. }.clamp(0., 1.);
        let status = snapshot.live_preview.status.clone().unwrap_or_else(|| {
            if matches!(snapshot.live_preview.state, getnotic_engine::LivePreviewState::Running) { "Live transcription".into() } else { "Recording".into() }
        });
        let latest = snapshot.live_preview.lines.last().map(|line| line.text.clone());
        let data = self.data.clone();
        gpui_kit::div().size_full().px(px(14.)).gap(px(10.)).flex().items_center().rounded(px(20.)).bg(lb.elevated).border_1().border_color(lb.separator)
            .child(ui::status_dot(lb.recording, px(9.)))
            .child(div().flex_1().truncate().text_color(lb.text).child(latest.unwrap_or(status)))
            .children((0..11).map(|i| { let center = 1. - ((i as f32 - 5.).abs() / 5.5); div().w(px(3.)).h(px(3. + 15. * (level * (0.45 + 0.55 * center)).clamp(0., 1.))).rounded_full().bg(lb.accent_text) }))
            .child(div().id("hud-close").size(px(22.)).flex().items_center().justify_center().cursor_pointer().child(ui::icon(Ico::X, px(12.), lb.text_secondary)).on_click(move |_, _, cx| data.update(cx, |data, cx| data.request(crate::state::AppEvent::StopRecording, cx))))
    }
}
