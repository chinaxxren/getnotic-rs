//! The meeting workspace: header, audio bar, status lines and the Summary,
//! Notes and Review tabs (the Transcript tab is in `transcript.rs`).

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, white,
};
use getnotic_core::ActionStatus;

use super::dialogs::{CorrectionSheet, NameSpeakerSheet};
use super::model::{self, MeetingAction, MeetingDoc};
use super::MeetingsPage;
use crate::state::{MeetingTab, ProcessingStage};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico, action_row};

impl MeetingsPage {
    pub(super) fn render_detail(
        &mut self,
        window: &mut Window,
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

        let _ = window;
        let e = crate::ui::echo::echo(cx);
        let lb = cx.lb().clone();
        let show_find = self.find.open;
        let on_transcript = self.tab != MeetingTab::Review && self.shown_tab() <= 2;
        // EchoMind: 转录 / 翻译 / 转录和翻译 (0–2), 会议总结 (3), 思维导图 (4).
        // Review Speakers still opens GetNotic's speaker review.
        // 思维导图 fills the whole content area instead of scrolling with the page.
        let mindmap_tab = self.tab != MeetingTab::Review && self.shown_tab() == 4;
        let body: AnyElement = match (self.tab, self.shown_tab()) {
            (MeetingTab::Review, _) => self.render_review(&doc, cx),
            (_, mode @ 0..=2) => self.render_echo_transcript(&doc, mode, cx),
            (_, 3) => self.render_echo_summary(&doc, cx),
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
            .overflow_y_scrollbar()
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

        v_flex()
            .size_full()
            .bg(e.page_detail)
            .when(show_find, |this| {
                this.child(self.render_find_bar(cx))
                    .child(div().h(px(1.)).w_full().bg(lb.separator))
            })
            .child(div().flex_1().min_h_0().relative().child(content))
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
            .into_any_element()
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

    /// Processing, empty-speech and speaker-review lines above the tab content.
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
                ProcessingStage::WaitingForModels => (Ico::CircleArrowDown, lb.text_secondary),
                _ => (Ico::Sparkles, lb.text_secondary),
            };
            let button = match &stage {
                ProcessingStage::Failed(_) => Some((getnotic_i18n::tr("Retry"), "status-retry")),
                ProcessingStage::WaitingForModels => {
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
                        this.child(
                            h_flex().pl(px(22.)).child(
                                Button::new(id).outline().small().label(label).on_click(
                                    cx.listener(|this, _, _, cx| this.process(true, true, cx)),
                                ),
                            ),
                        )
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
        let unnamed = doc.unnamed_remote;
        if self.tab == MeetingTab::Summary && unnamed > 0 {
            let text = if unnamed == 1 {
                getnotic_i18n::tr("1 speaker needs a name. Review action-linked voices first.")
                    .to_string()
            } else {
                getnotic_i18n::format(
                    "{unnamed} speakers need names. Review action-linked voices first.",
                    &[("unnamed", format!("{}", unnamed))],
                )
            };
            out.push(
                ui::status_surface(lb.attention, cx)
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(ui::icon(Ico::Users, px(16.), lb.attention_text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ty::BODY)
                            .text_color(lb.text)
                            .child(text),
                    )
                    .child(
                        Button::new("review-speakers")
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Review Speakers…"))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.set_tab(MeetingTab::Review, cx)),
                            ),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    pub(super) fn render_action_items(
        &self,
        doc: &MeetingDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lb = cx.lb().clone();
        let content: AnyElement = if doc.actions.is_empty() {
            empty_row(
                getnotic_i18n::tr("No action items were extracted from this meeting."),
                cx,
            )
        } else {
            let count = doc.actions.len();
            v_flex()
                .children(doc.actions.iter().enumerate().map(|(ix, action)| {
                    let row = self.render_action(ix, action, doc, cx);
                    v_flex()
                        .child(row)
                        .when(ix + 1 < count, |this| {
                            this.child(div().h(px(1.)).bg(lb.separator))
                        })
                        .into_any_element()
                }))
                .into_any_element()
        };
        card(getnotic_i18n::tr("Action Items"), content, cx)
    }

    fn render_action(
        &self,
        ix: usize,
        action: &MeetingAction,
        doc: &MeetingDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lb = cx.lb().clone();
        let done = action.status == ActionStatus::Done;
        let toggle_id = action.id.clone();
        let toggle = action_row::status_toggle(
            ("action-toggle", ix),
            action.status,
            false,
            {
                let page = cx.entity().downgrade();
                move |_, cx| {
                    let id = toggle_id.clone();
                    let _ = page.update(cx, |this, cx| {
                        this.set_action_status(
                            id,
                            if done {
                                ActionStatus::Open
                            } else {
                                ActionStatus::Done
                            },
                            cx,
                        )
                    });
                }
            },
            cx,
        );
        let mut meta: Vec<AnyElement> = Vec::new();
        let owner_text = action
            .owner_label
            .clone()
            .unwrap_or_else(|| getnotic_i18n::tr("Owner unclear").into());
        let owner_color = if action.owner_label.is_some() {
            lb.text_secondary
        } else {
            lb.attention_text
        };
        let correct_page = cx.entity().downgrade();
        let correct_action = action.clone();
        meta.push(
            div()
                .id(("action-owner", ix))
                .text_size(ty::SECONDARY)
                .text_color(owner_color)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(owner_text)
                .on_click(move |_, window, cx| {
                    let action = correct_action.clone();
                    let _ = correct_page
                        .update(cx, |this, cx| this.open_correction(action, window, cx));
                })
                .into_any_element(),
        );
        if let Some(due) = action.due.clone() {
            let label: gpui_kit::SharedString = action
                .due_label
                .clone()
                .unwrap_or_else(|| due.clone())
                .into();
            meta.push(
                action_row::due_chip(due, false, cx)
                    .id(("action-due", ix))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                    })
                    .into_any_element(),
            );
        }
        if let Some(citation) = action.citation.clone() {
            let start = citation.start;
            let page = cx.entity().downgrade();
            meta.push(
                action_row::evidence_pill(
                    ("action-evidence", ix),
                    start,
                    Some(citation.excerpt.into()),
                    move |_, cx| {
                        let _ = page.update(cx, |this, cx| this.show_evidence(start, cx));
                    },
                    cx,
                )
                .into_any_element(),
            );
        }
        let status = action.status;
        let menu_page = cx.entity().downgrade();
        let menu_action = action.clone();
        let menu = action_row::options_menu(("action-menu", ix), move |menu, _, _| {
            let mut menu = menu;
            for option in [
                ActionStatus::Open,
                ActionStatus::Done,
                ActionStatus::Deferred,
            ] {
                let page = menu_page.clone();
                let id = menu_action.id.clone();
                menu = menu.item(
                    PopupMenuItem::new(getnotic_i18n::tr(option.label()))
                        .checked(option == status)
                        .on_click(move |_, _, cx| {
                            let id = id.clone();
                            let _ =
                                page.update(cx, |this, cx| this.set_action_status(id, option, cx));
                        }),
                );
            }
            let page = menu_page.clone();
            let action = menu_action.clone();
            menu.separator().item(
                PopupMenuItem::new(getnotic_i18n::tr("Correct owner or due date")).on_click(
                    move |_, window, cx| {
                        let action = action.clone();
                        let _ =
                            page.update(cx, |this, cx| this.open_correction(action, window, cx));
                    },
                ),
            )
        });
        let _ = doc;
        action_row::action_row(toggle, action.text.clone(), done, meta, None, menu, cx)
            .into_any_element()
    }

    fn open_correction(
        &mut self,
        action: MeetingAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.doc.clone() else { return };
        CorrectionSheet::open(
            self.data.clone(),
            doc.meeting.clone(),
            action,
            &doc.review,
            window,
            cx,
        );
    }

    // --------------------------------------------------------------- review

    fn render_review(&mut self, doc: &MeetingDoc, cx: &mut Context<Self>) -> AnyElement {
        let lb = cx.lb().clone();
        let total = doc.review.len();
        let shown = if self.speakers_expanded {
            total
        } else {
            total.min(5)
        };
        let mut speaker_rows: Vec<AnyElement> = vec![
            div()
                .text_size(ty::BODY)
                .text_color(lb.text_secondary)
                .child("Listen to a short excerpt, then confirm a name or whether the speaker is you. Leave uncertain voices unresolved.")
                .into_any_element(),
        ];
        if doc.review.is_empty() {
            speaker_rows.push(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                        "No transcript speakers are available yet.",
                    )))
                    .into_any_element(),
            );
        }
        for (ix, speaker) in doc.review.iter().take(shown).enumerate() {
            let named = speaker.is_named;
            let review_speaker = speaker.clone();
            let page = cx.entity().downgrade();
            let row = v_flex()
                .gap(px(8.))
                .py(px(8.))
                .child(
                    h_flex()
                        .gap(px(12.))
                        .items_start()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.))
                                .child(
                                    h_flex()
                                        .gap(px(6.))
                                        .items_center()
                                        .child(ui::status_dot(super::speaker_color(speaker.color, cx), px(7.)))
                                        .child(
                                            div()
                                                .text_size(ty::BODY)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(lb.text)
                                                .child(speaker.name.clone()),
                                        ),
                                )
                                .child(div().text_size(ty::SECONDARY).text_color(lb.text_secondary).child(speaker.status()))
                                .when(speaker.action_count > 0, |this| {
                                    this.child(div().text_size(ty::SECONDARY).text_color(lb.text_secondary).child(crate::ui::text::paragraph(getnotic_i18n::format("Linked actions: {count}", &[("count", speaker.action_count.to_string())]))))
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .gap(px(8.))
                                .when(speaker.sample.is_some(), |this| {
                                    this.child(
                                        Button::new(("speaker-listen", ix))
                                            .outline()
                                            .small()
                                            .icon(Icon::new(Ico::Play))
                                            .label(getnotic_i18n::tr("Listen"))
                                            .disabled(self.player.is_none())
                                            .on_click({
                                                let sample = speaker.sample.as_ref().map(|(start, _)| *start).unwrap_or(0.);
                                                cx.listener(move |this, _, _, cx| this.play_excerpt(sample, sample + 12., cx))
                                            }),
                                    )
                                })
                                .child(
                                    Button::new(("speaker-name", ix))
                                        .outline()
                                        .small()
                                        .label(if named { getnotic_i18n::tr("Review Name…") } else { getnotic_i18n::tr("Name Speaker…") })
                                        .on_click(move |_, window, cx| {
                                            let speaker = review_speaker.clone();
                                            let _ = page.update(cx, |this, cx| this.open_name_speaker(speaker, window, cx));
                                        }),
                                ),
                        ),
                )
                .child(match &speaker.sample {
                    Some((_, text)) => div()
                        .text_size(ty::BODY)
                        .text_color(lb.text_secondary)
                        .line_clamp(3)
                        .child(format!("“{text}”"))
                        .into_any_element(),
                    None => div()
                        .text_size(ty::BODY)
                        .text_color(lb.text_secondary)
                        .child(crate::ui::text::paragraph(getnotic_i18n::tr("No clear voice excerpt available. Review the transcript before assigning a name.")))
                        .into_any_element(),
                });
            if ix > 0 {
                speaker_rows.push(div().h(px(1.)).bg(lb.separator).into_any_element());
            }
            speaker_rows.push(row.into_any_element());
        }
        if total > 5 {
            let label = if self.speakers_expanded {
                getnotic_i18n::tr("Show Fewer Speakers").to_string()
            } else {
                getnotic_i18n::format("Show {0} More Speakers", &[("0", format!("{}", total - 5))])
            };
            speaker_rows.push(
                ui::link(
                    "speakers-more",
                    label,
                    {
                        let page = cx.entity().downgrade();
                        move |_, cx| {
                            let _ = page.update(cx, |this, cx| {
                                this.speakers_expanded = !this.speakers_expanded;
                                cx.notify();
                            });
                        }
                    },
                    cx,
                )
                .text_size(ty::SECONDARY)
                .into_any_element(),
            );
        }

        let think_local = self.data.read(cx).settings.think_is_local();
        let processing = self
            .data
            .read(cx)
            .processing
            .get(&doc.meeting.id)
            .is_some_and(|stage| !matches!(stage, ProcessingStage::Failed(_)));
        let has_summary = doc.has_summary();
        let (freshness, freshness_icon) = if has_summary {
            (
                getnotic_i18n::tr("Notes use the latest saved speaker details"),
                Ico::CircleCheck,
            )
        } else {
            (getnotic_i18n::tr("No derived notes yet"), Ico::FileText)
        };
        let refresh = v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_size(ty::BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(lb.text)
                    .child(ui::icon(freshness_icon, px(15.), lb.text_secondary))
                    .child(freshness),
            )
            .child(div().text_size(ty::BODY).text_color(lb.text_secondary).child(crate::ui::text::paragraph(getnotic_i18n::tr("Refresh the summary and extracted owners after reviewing speakers. Saved action corrections stay separate; unmatched edits remain available for review."))))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_size(ty::SECONDARY)
                    .text_color(lb.text_secondary)
                    .child(ui::icon(Ico::ShieldCheck, px(14.), lb.accent_text))
                    .child(if think_local {
                        getnotic_i18n::tr("Refreshing processes the transcript on this PC.")
                    } else {
                        getnotic_i18n::tr("Refreshing sends the transcript and confirmed names to your approved model server.")
                    }),
            )
            .child(
                h_flex().pt(px(4.)).child(
                    Button::new("refresh-notes")
                        .primary()
                        .label(if processing { getnotic_i18n::tr("Processing…") } else { getnotic_i18n::tr("Refresh Notes and Owners") })
                        .disabled(processing || !doc.has_transcript())
                        .on_click(cx.listener(|this, _, _, cx| this.process(false, true, cx))),
                ),
            );

        v_flex()
            .gap(metric::SECTION_SPACING)
            .child(card(getnotic_i18n::tr("Review Speakers"), v_flex().gap(px(8.)).children(speaker_rows), cx))
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .text_size(ty::SECTION)
                            .font_weight(FontWeight::BOLD)
                            .text_color(lb.text)
                            .child(ui::icon(Ico::UserRoundCheck, px(16.), lb.accent_text))
                            .child(crate::ui::text::paragraph(getnotic_i18n::tr("2. Review action owners"))),
                    )
                    .child(div().text_size(ty::BODY).text_color(lb.text_secondary).child(crate::ui::text::paragraph(getnotic_i18n::tr("All actions from this meeting. Only yours appear in My actions. Choose an owner to correct it, or a timestamp to check the source."))))
                    .child(self.render_action_items(doc, cx)),
            )
            .child(card(getnotic_i18n::tr("Refresh Notes"), refresh, cx))
            .into_any_element()
    }

    pub(super) fn open_name_speaker(
        &mut self,
        speaker: model::ReviewSpeaker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(doc) = self.doc.clone() else { return };
        let Some(transcript) = doc.transcript.clone() else {
            return;
        };
        NameSpeakerSheet::open(
            self.data.clone(),
            doc.meeting.clone(),
            transcript,
            speaker,
            window,
            cx,
        );
    }
}

fn speed_label(speed: f32) -> String {
    let text = format!("{speed}");
    format!("{}x", text.trim_end_matches(".0"))
}

fn stage_label(stage: &ProcessingStage) -> String {
    match stage {
        ProcessingStage::Queued => getnotic_i18n::tr("Queued…").into(),
        ProcessingStage::WaitingForModels => getnotic_i18n::tr("Waiting for models — the recording is saved. Download the selected models in Settings → Models, or use Download & process to fetch them now.").into(),
        ProcessingStage::PreparingModel(name) => getnotic_i18n::format("Preparing {name}…", &[("name", format!("{}", name))]),
        ProcessingStage::Transcribing => getnotic_i18n::tr("Transcribing…").into(),
        ProcessingStage::IdentifyingSpeakers => getnotic_i18n::tr("Identifying speakers…").into(),
        ProcessingStage::Summarizing => getnotic_i18n::tr("Summarizing…").into(),
        ProcessingStage::Failed(reason) => getnotic_i18n::format("Failed: {reason}", &[("reason", format!("{}", reason))]),
    }
}

/// `WorkspaceSection`: bold title, 8px gap, padded grouped panel.
pub(super) fn card(
    title: &'static str,
    content: impl IntoElement,
    cx: &mut Context<MeetingsPage>,
) -> AnyElement {
    ui::section(title, v_flex().gap(px(8.)).child(content), cx).into_any_element()
}

fn empty_row(text: &'static str, cx: &mut Context<MeetingsPage>) -> AnyElement {
    div()
        .py(px(6.))
        .text_size(ty::BODY)
        .text_color(cx.lb().text_secondary)
        .child(text)
        .into_any_element()
}
