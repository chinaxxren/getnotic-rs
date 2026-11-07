//! Non-focusing recording HUD shared by Linux and Windows.

use crate::state::AppData;
use crate::theme::LbThemeExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div,
    point, px, relative, size,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const SIZE: (f32, f32) = (640., 120.);
const TOP_MARGIN: f32 = 24.;
static HUD_VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn set_visible(visible: bool, cx: &mut App) {
    HUD_VISIBLE.store(visible, Ordering::Relaxed);
    sync(cx);
}

pub fn sync(cx: &mut App) {
    let data = AppData::global(cx);
    let snapshot = data.read(cx);
    let active = snapshot.recording.is_active() && HUD_VISIBLE.load(Ordering::Relaxed);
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
    let size = size(px(SIZE.0), px(SIZE.1));
    let display = cx.primary_display()?.bounds();
    let origin = point(
        display.origin.x + (display.size.width - size.width) / 2.,
        display.origin.y + px(TOP_MARGIN),
    );
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size })),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: true,
            is_movable: true,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            app_id: Some(getnotic_platform::APP_ID.into()),
            ..Default::default()
        },
        |_, cx| cx.new(Hud::new),
    )
    .ok()
    .map(Into::into)
}

struct Hud {
    data: Entity<AppData>,
    _subscription: Subscription,
}
impl Hud {
    fn new(cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let subscription = cx.observe(&data, |_, _, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(80)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            data,
            _subscription: subscription,
        }
    }
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let snapshot = self.data.read(cx);
        let lines = snapshot
            .live_preview
            .lines
            .iter()
            .rev()
            .take(6)
            .map(|line| (line.text.clone(), line.translation.clone()))
            .collect::<Vec<_>>();
        gpui_kit::div()
            .id("dictation-hud")
            .size_full()
            .px(px(12.))
            .gap(px(2.))
            .flex()
            .flex_col()
            .justify_end()
            .rounded(px(20.))
            .bg(lb.elevated)
            .border_1()
            .border_color(lb.separator)
            .children(lines.into_iter().rev().map(|(text, translation)| {
                div()
                    .w_full()
                    .py(px(1.))
                    .text_size(px(13.))
                    .line_height(relative(1.25))
                    .text_color(lb.text)
                    .child(text)
                    .when(!translation.trim().is_empty(), |this| {
                        this.child(
                            div()
                                .text_size(px(12.))
                                .line_height(relative(1.2))
                                .text_color(lb.text_secondary)
                                .child(translation),
                        )
                    })
            }))
            .on_click(|event, window, cx| {
                if event.click_count() == 2 {
                    set_visible(false, cx);
                    window.remove_window();
                    crate::desktop::show_main_window(cx);
                }
            })
    }
}
