//! The meeting workspace: header, audio bar, status lines and the Summary,
//! Notes tabs (the Transcript tab is in `transcript.rs`).

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollDelta, ScrollEvent, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, white,
};

use super::MeetingsPage;
use super::model::MeetingDoc;
use crate::state::ProcessingStage;
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico};

impl MeetingsPage {
    pub(super) fn render_detail(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(doc) = self
            .doc
            .clone()
            .filter(|d| Some(d.meeting.id) == self.selected)
        else {
            return if self.selected.is_some() && self.doc_loading {
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(Spinner::new())
                    .child(
                        div()
                            .text_size(ty::BODY)
                            .text_color(cx.lb().text_secondary)
                            .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                "Loading meeting…",
                            ))),
                    )
                    .into_any_element()
            } else {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::empty_state(
                        Ico::AudioLines,
                        getnotic_i18n::tr("No meeting selected"),
                        getnotic_i18n::tr("Select a meeting to review its outcomes and evidence."),
                        cx,
                    ))
                    .into_any_element()
            };
        };

        let e = crate::ui::echo::echo(cx);
        let lb = cx.lb().clone();
        let show_find = self.find.open && self.shown_tab() <= 4;
        let on_transcript = self.shown_tab() <= 2;
        // EchoMind: transcript modes (0–2), manual notes (3), summary (4), classroom bookmarks (5), mind map (6).
        // 思维导图 fills the whole content area instead of scrolling with the page.
        let mindmap_tab = self.shown_tab() == 6;
        let body: AnyElement = match self.shown_tab() {
            mode @ 0..=2 => self.render_echo_transcript(&doc, mode, cx),
            3 => self.render_manual_notes(&doc, cx),
            4 => self.render_echo_summary(&doc, cx),
            5 => self.render_classroom_bookmarks(cx),
            _ => self.render_echo_mindmap(cx),
        };
        // Absolute inside the flex slot, so the scroll area fills what the
        // player at the foot leaves instead of pushing it out of the window.
        let content = if mindmap_tab {
            div()
                .id("meeting-mindmap")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .px(px(40.))
                .py(px(24.))
                .child(body)
                .into_any_element()
        } else {
            div()
                .id("meeting-scroll")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.detail_scroll)
                .vertical_scrollbar(&self.detail_scroll)
                .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                    let dy = match event.delta {
                        ScrollDelta::Pixels(point) => f32::from(point.y),
                        ScrollDelta::Lines(point) => point.y,
                    };
                    if dy < 0. {
                        this.detail_title_visible = false;
                    } else if dy > 0. {
                        this.detail_title_visible = true;
                    }
                    cx.notify();
                }))
                .child(
                    v_flex()
                        .w_full()
                        .px(px(40.))
                        .pt(px(40.))
                        .pb(px(56.))
                        .gap(px(20.))
                        .children(self.render_status(&doc, cx))
                        .child(body),
                )
                .into_any_element()
        };

        let title_visible = self.detail_title_visible;
        let floating_title = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .max_w(px(560.))
                    .min_w_0()
                    .px(px(16.))
                    .py(px(8.))
                    .bg(e.page_detail)
                    .border_1()
                    .border_color(e.border)
                    .rounded(px(6.))
                    .text_center()
                    .text_size(ty::BODY)
                    .text_color(lb.text)
                    .truncate()
                    .child(doc.meeting.display_title()),
            )
            .opacity(if self.detail_title_visible { 1. } else { 0. })
            .with_animation(
                "floating-meeting-title",
                Animation::new(std::time::Duration::from_millis(180)),
                move |this, delta| this.opacity(if title_visible { delta } else { 1. - delta }),
            );
        let detail = v_flex()
            .size_full()
            .bg(e.page_detail)
            .when(show_find, |this| {
                this.child(self.render_find_bar(cx))
                    .child(div().h(px(1.)).w_full().bg(lb.separator))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
                    .child(floating_title),
            )
            // EchoMind has no player; GetNotic keeps playback at the foot of
            // the transcript tabs only.
            .when(doc.has_audio && on_transcript, |this| {
                this.child(
                    div()
                        .flex_none()
                        .w_full()
                        .border_t_1()
                        .border_color(e.border)
                        .child(
                            div()
                                .w_full()
                                .px(px(40.))
                                .py(px(12.))
                                .child(self.render_audio_bar(&doc, cx)),
                        ),
                )
            })
            .into_any_element();
        if self.ask_ai.is_expanded() {
            if let Some(panel) = self.ask_ai.render(cx) {
                return panel;
            }
        } else if let Some(panel) = self.ask_ai.render(cx) {
            return h_flex()
                .size_full()
                .child(detail)
                .child(panel)
                .into_any_element();
        }
        detail
    }

    fn render_audio_bar(&self, doc: &MeetingDoc, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        if !doc.has_audio {
            return ui::grouped_surface(cx)
                .h(px(64.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(lb.text_secondary)
                .child(
                    div()
                        .size(px(30.))
                        .rounded_full()
                        .bg(lb.text_tertiary.opacity(0.7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::waveform::play_glyph(px(12.), white())),
                )
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                            "No recording available",
                        ))),
                )
                .into_any_element();
        }
        if self.player.is_none() {
            let label = if self.player_loading {
                getnotic_i18n::tr("Loading recording…")
            } else {
                getnotic_i18n::tr("No recording available")
            };
            return ui::grouped_surface(cx)
                .h(px(64.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(lb.text_secondary)
                .child(
                    div()
                        .size(px(30.))
                        .rounded_full()
                        .bg(lb.text_tertiary.opacity(0.7))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::ui::waveform::play_glyph(px(12.), white())),
                )
                .child(div().text_size(ty::SECONDARY).child(label))
                .into_any_element();
        }
        let (current, duration) = self.playback_times(doc.meeting.duration_seconds());
        let page = cx.entity().downgrade();
        let hover_page = page.clone();
        let speed_target = page.clone();
        let speed = self.speed;
        ui::grouped_surface(cx)
            .px(px(12.))
            .py(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("audio-play")
                    .flex_none()
                    .size(px(30.))
                    .rounded_full()
                    .bg(lb.accent_fill)
                    .hover(|s| s.opacity(0.9))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if self.playing {
                        h_flex()
                            .gap(px(3.))
                            .child(div().w(px(3.)).h(px(11.)).rounded(px(1.)).bg(white()))
                            .child(div().w(px(3.)).h(px(11.)).rounded(px(1.)).bg(white()))
                            .into_any_element()
                    } else {
                        crate::ui::waveform::play_glyph(px(12.), white()).into_any_element()
                    })
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(getnotic_i18n::tr(
                            "Play / pause (Space)",
                        ))
                        .build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_playback(cx))),
            )
            .child(crate::ui::waveform::waveform(
                "meeting-waveform",
                doc.peaks.clone(),
                self.playhead,
                self.hover,
                duration,
                move |hover, _, cx| {
                    let _ = hover_page.update(cx, |this, cx| {
                        if this.hover != hover {
                            this.hover = hover;
                            cx.notify();
                        }
                    });
                },
                move |at, _, cx| {
                    let _ = page.update(cx, |this, cx| this.seek(at, cx));
                },
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .text_size(ty::SECONDARY)
                    .text_color(lb.supporting)
                    .child(format!(
                        "{} / {}",
                        getnotic_core::time::stamp(current),
                        getnotic_core::time::stamp(duration)
                    )),
            )
            .child(
                Button::new("audio-speed")
                    .ghost()
                    .small()
                    .label(speed_label(speed))
                    .dropdown_caret(true)
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu;
                        for value in [0.75f32, 1., 1.25, 1.5, 1.75, 2.] {
                            let target = speed_target.clone();
                            menu = menu.item(
                                PopupMenuItem::new(speed_label(value))
                                    .checked((speed - value).abs() < 0.01)
                                    .on_click(move |_, _, cx| {
                                        let _ =
                                            target.update(cx, |this, cx| this.set_speed(value, cx));
                                    }),
                            );
                        }
                        let target = speed_target.clone();
                        menu.separator().item(
                            PopupMenuItem::new(getnotic_i18n::tr("Reset to 1x")).on_click(
                                move |_, _, cx| {
                                    let _ = target.update(cx, |this, cx| this.set_speed(1., cx));
                                },
                            ),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Processing and empty-speech status above the tab content.
    pub(super) fn render_status(
        &self,
        doc: &MeetingDoc,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let lb = cx.lb().clone();
        let mut out = Vec::new();
        if let Some(stage) = self.data.read(cx).processing.get(&doc.meeting.id).cloned() {
            let (icon, color) = match &stage {
                ProcessingStage::Failed(_) => (Ico::TriangleAlert, lb.attention_text),
                ProcessingStage::WaitingForModels { .. } => {
                    (Ico::CircleArrowDown, lb.text_secondary)
                }
                _ => (Ico::Sparkles, lb.text_secondary),
            };
            let button = match &stage {
                ProcessingStage::Failed(_) => Some((getnotic_i18n::tr("Retry"), "status-retry")),
                ProcessingStage::WaitingForModels { .. } => {
                    Some((getnotic_i18n::tr("Download & process"), "status-download"))
                }
                _ => None,
            };
            // EchoMind-style notice: a rounded card with the text on its own
            // lines and the action below, so long messages wrap cleanly.
            let e = crate::ui::echo::echo(cx);
            out.push(
                v_flex()
                    .w_full()
                    .gap(px(10.))
                    .px(px(14.))
                    .py(px(12.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(e.border)
                    .bg(e.card)
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.))
                            .items_start()
                            .text_size(px(13.))
                            .line_height(px(20.))
                            .text_color(color)
                            .child(div().pt(px(3.)).child(ui::icon(icon, px(14.), color)))
                            .child(div().flex_1().min_w_0().child(stage_label(&stage))),
                    )
                    .when_some(button, |this, (label, id)| {
                        this.child(h_flex().pl(px(22.)).child(
                            Button::new(id).outline().small().label(label).on_click(
                                cx.listener(|this, _, _, cx| this.process(true, true, cx)),
                            ),
                        ))
                    })
                    .into_any_element(),
            );
        }
        if doc
            .transcript
            .as_ref()
            .is_some_and(|t| t.segments.is_empty())
        {
            out.push(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr("No speech detected. Saved audio remains available for playback and export.")))
                    .into_any_element(),
            );
        }
        out
    }
}

fn speed_label(speed: f32) -> String {
    let text = format!("{speed}");
    format!("{}x", text.trim_end_matches(".0"))
}

pub(super) fn stage_label(stage: &ProcessingStage) -> String {
    match stage {
        ProcessingStage::Queued => getnotic_i18n::tr("Queued…").into(),
        ProcessingStage::WaitingForModels { kind, models } => {
            let models = super::waiting_model_names(models);
            match kind {
                getnotic_engine::ModelWaitKind::Transcription => getnotic_i18n::format(
                    "Transcription model required: {models}. The recording is saved. Download it to finish transcription; the summary will continue automatically.",
                    &[("models", models)],
                ),
                getnotic_engine::ModelWaitKind::Summary => getnotic_i18n::format(
                    "Summary model required: {models}. The transcript is saved. Download it to continue the summary.",
                    &[("models", models)],
                ),
                getnotic_engine::ModelWaitKind::Translation => getnotic_i18n::format(
                    "Local text model or runtime required: {models}. The transcript is saved. Download the resources to continue translation.",
                    &[("models", models)],
                ),
            }
        }
        ProcessingStage::PreparingModel(name) => {
            getnotic_i18n::format("Preparing {name}…", &[("name", format!("{}", name))])
        }
        ProcessingStage::Transcribing => getnotic_i18n::tr("Transcribing…").into(),
        ProcessingStage::IdentifyingSpeakers => getnotic_i18n::tr("Identifying speakers…").into(),
        ProcessingStage::Summarizing => getnotic_i18n::tr("Summarizing…").into(),
        ProcessingStage::Failed(reason) => {
            getnotic_i18n::format("Failed: {reason}", &[("reason", format!("{}", reason))])
        }
    }
}
