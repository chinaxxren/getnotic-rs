//! Keyword results while typing (`AskView.results`).

use crate::i18n::h_flex;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::scope::DateScope;
use super::search::MeetingGroup;
use super::{AskPage, history};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico, result_row};

/// Rows above the first result in the scroll list (status line, count line).
pub const HEADER_ROWS: usize = 2;

impl AskPage {
    pub(super) fn render_search_input(&self) -> impl IntoElement + use<> {
        h_flex()
            .w_full()
            .justify_center()
            .px(metric::DETAIL_PADDING)
            .pt(px(12.))
            .child(
                div()
                    .w_full()
                    .max_w(metric::READING_MAX_WIDTH + metric::DETAIL_PADDING * 2.)
                    .child(Input::new(&self.search_input).small().cleanable(true)),
            )
    }

    pub(super) fn render_results(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lb = cx.lb().clone();
        let count = self.results.count();
        let count_text = getnotic_i18n::format(
            "{base} · Select one meeting, then ask",
            &[(
                "base",
                history::count_label(count, "meeting result").to_string(),
            )],
        );
        let column = |element: AnyElement| {
            div()
                .w_full()
                .max_w(metric::READING_MAX_WIDTH + metric::DETAIL_PADDING * 2.)
                .px(metric::DETAIL_PADDING)
                .child(element)
                .into_any_element()
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(column(
            div()
                .pt(px(14.))
                .when(self.results.running, |this| {
                    this.child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .pb(px(4.))
                            .text_size(ty::SECONDARY)
                            .text_color(lb.text_secondary)
                            .child(Spinner::new().xsmall().color(lb.text_secondary))
                            .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                "Searching local sources…",
                            ))),
                    )
                })
                .into_any_element(),
        ));
        rows.push(column(
            div()
                .pb(px(6.))
                .text_size(ty::SECONDARY)
                .text_color(lb.supporting)
                .when(!self.results.running || count > 0, |this| {
                    this.child(count_text)
                })
                .into_any_element(),
        ));

        if count == 0 && !self.results.running {
            let message = getnotic_i18n::format(
                "No results for “{0}” in {1} · {2}.",
                &[
                    ("0", self.search_query.trim().to_string()),
                    ("1", getnotic_i18n::tr("Transcripts").to_string()),
                    ("2", self.date_scope.label().to_string()),
                ],
            );
            let filtered = self.date_scope != DateScope::AnyTime;
            rows.push(column(
                v_flex()
                    .gap(px(6.))
                    .py(px(6.))
                    .child(
                        div()
                            .text_size(ty::SECONDARY)
                            .text_color(lb.text_secondary)
                            .child(message),
                    )
                    .when(filtered, |this| {
                        let page = cx.entity();
                        this.child(div().text_size(ty::SECONDARY).child(ui::link(
                            "ask-clear-filters",
                            getnotic_i18n::tr("Clear search filters"),
                            move |window, cx| {
                                page.update(cx, |page, cx| page.clear_filters(window, cx))
                            },
                            cx,
                        )))
                    })
                    .into_any_element(),
            ));
        }

        let groups = self.results.meetings.clone();
        for group in &groups {
            rows.push(column(self.render_group(group, cx).into_any_element()));
        }
        rows.push(div().h(px(12.)).into_any_element());

        // Rows are direct children so the scroll handle can reveal a selected row.
        v_flex()
            .id("ask-results")
            .size_full()
            .items_center()
            .overflow_y_scroll()
            .track_scroll(&self.results_scroll)
            .children(rows)
    }

    fn render_group(
        &self,
        group: &MeetingGroup,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let lb = cx.lb().clone();
        let meeting_id = group.meeting.id;
        let key = history::element_key(meeting_id);
        let title = group.meeting.display_title();
        let date = group
            .meeting
            .started_at
            .with_timezone(&chrono::Local)
            .format_localized(
                getnotic_i18n::date_pattern("%b %-d, %Y"),
                getnotic_i18n::date_locale(),
            )
            .to_string();
        let selected_meeting = self.results.selected_meeting == Some(meeting_id);

        v_flex()
            .w_full()
            .gap(px(4.))
            .px(px(10.))
            .py(px(8.))
            .rounded(metric::ROW_RADIUS)
            .when(selected_meeting, |this| this.bg(lb.accent_wash))
            .when(!selected_meeting, |this| this.hover(|s| s.bg(lb.hover)))
            .child(
                h_flex()
                    .id(("ask-result", key))
                    .w_full()
                    .gap(px(10.))
                    .items_center()
                    .cursor_pointer()
                    .child(ui::icon(Ico::FileText, px(16.), lb.text_secondary))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(5.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(ty::BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(lb.text)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.supporting)
                                    .child(date),
                            )
                            .children(group.hits.iter().map(|hit| {
                                h_flex()
                                    .w_full()
                                    .gap(px(7.))
                                    .items_start()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.text_secondary)
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_color(lb.supporting)
                                            .child(format_transcript_time(hit.start)),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(2.))
                                            .when(
                                                hit.speaker
                                                    .as_deref()
                                                    .is_some_and(|s| !s.is_empty()),
                                                |this| {
                                                    this.child(
                                                        div().text_color(lb.supporting).child(
                                                            hit.speaker.clone().unwrap_or_default(),
                                                        ),
                                                    )
                                                },
                                            )
                                            .child(div().line_clamp(2).child(
                                                result_row::highlighted(&hit.snippet, lb.text),
                                            )),
                                    )
                                    .into_any_element()
                            })),
                    )
                    .when(selected_meeting, |row| {
                        row.child(ui::icon(Ico::CircleCheck, px(16.), lb.accent_text))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_result_meeting(meeting_id, cx)
                    })),
            )
    }
}

fn format_transcript_time(start: Option<f64>) -> String {
    let seconds = start.unwrap_or_default().max(0.0) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
