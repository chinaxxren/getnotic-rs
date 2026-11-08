use crate::feishu_theme::Theme;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Div, ParentElement as _, Styled as _, div, px};

pub fn radio(on: bool) -> Div {
    div()
        .size(px(16.))
        .rounded_full()
        .border_1()
        .border_color(if on {
            Theme::primary()
        } else {
            Theme::todo_box()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |d| {
            d.bg(Theme::primary()).child(
                div()
                    .size(px(6.))
                    .rounded_full()
                    .bg(crate::theme::raised(Theme::bg_body())),
            )
        })
        .when(!on, |d| d.bg(crate::theme::raised(Theme::bg_body())))
}
