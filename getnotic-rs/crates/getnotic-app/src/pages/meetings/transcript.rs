//! The Transcript tab: a find bar and a virtualized list of speaker turns.

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{Context, IntoElement, ParentElement as _, Styled as _, div, px};

use super::MeetingsPage;
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico};

impl MeetingsPage {
    pub(super) fn render_find_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let total = self.find.matches.len();
        let status = if self.find.query.trim().is_empty() {
            None
        } else if total == 0 {
            Some(getnotic_i18n::tr("No matches").to_string())
        } else {
            Some(getnotic_i18n::format(
                "{0} of {total} · {tab}",
                &[
                    ("0", format!("{}", self.find.current + 1)),
                    ("total", format!("{}", total)),
                    (
                        "tab",
                        crate::ui::echo::detail_tabs(self.official.meeting.is_some())
                            .get(self.shown_tab())
                            .map_or("", |(label, _)| *label)
                            .to_string(),
                    ),
                ],
            ))
        };
        let has_matches = total > 0;
        h_flex()
            .w_full()
            .justify_end()
            .px(metric::DETAIL_PADDING)
            .py(px(10.))
            .child(
                ui::grouped_surface(cx)
                    .w_full()
                    .max_w(metric::READING_MAX_WIDTH)
                    .px(px(10.))
                    .py(px(4.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::icon(Ico::Search, px(15.), lb.text_secondary))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.find.input)
                                .appearance(false)
                                .small()
                                .cleanable(true),
                        ),
                    )
                    .when_some(status, |this, status| {
                        this.child(
                            div()
                                .flex_none()
                                .text_size(ty::SECONDARY)
                                .text_color(lb.text_secondary)
                                .child(status),
                        )
                    })
                    .child(div().w(px(1.)).h(px(18.)).bg(lb.separator))
                    .child(
                        Button::new("find-previous")
                            .ghost()
                            .small()
                            .icon(ui::violet_icon(Ico::ChevronUp))
                            .tooltip(getnotic_i18n::tr("Previous match"))
                            .disabled(!has_matches)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.move_find(-1, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("find-next")
                            .ghost()
                            .small()
                            .icon(ui::violet_icon(Ico::ChevronDown))
                            .tooltip(getnotic_i18n::tr("Next match"))
                            .disabled(!has_matches)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.move_find(1, window, cx)),
                            ),
                    )
                    .when(self.find.open, |this| {
                        this.child(
                            Button::new("find-close")
                                .ghost()
                                .small()
                                .icon(ui::violet_icon(Ico::X))
                                .tooltip(getnotic_i18n::tr("Close search"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                                ),
                        )
                    }),
            )
    }
}
