//! Sheets of the meeting workspace: deletion, merging, and processing.

use crate::i18n::h_flex;
use getnotic_core::Meeting;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};

use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Window, div, px,
};
use uuid::Uuid;

use crate::state::{AppData, AppEvent, MeetingTab, ProcessingStage};
use crate::theme::{LbThemeExt as _, ty};

/// "Delete N meeting(s)?" with the macOS wording.
pub(crate) fn confirm_delete(
    data: Entity<AppData>,
    ids: Vec<Uuid>,
    window: &mut Window,
    cx: &mut App,
) {
    if ids.is_empty() {
        return;
    }
    let title: SharedString = if ids.len() == 1 {
        getnotic_i18n::tr("Delete 1 meeting?").into()
    } else {
        getnotic_i18n::format("Delete {0} meetings?", &[("0", format!("{}", ids.len()))]).into()
    };
    window.open_dialog(cx, move |dialog, _, cx| {
        let lb = cx.lb().clone();
        let ids = ids.clone();
        let data = data.clone();
        dialog
            .w(px(440.))
            .title(
                div()
                    .text_size(ty::COLUMN_TITLE)
                    .font_weight(FontWeight::BOLD)
                    .child(title.clone()),
            )
            .child(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                        "This permanently deletes the audio, transcript and summary files.",
                    ))),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_end()
                    .child(
                        crate::ui::controls::bordered("delete-cancel", getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        Button::new("delete-confirm")
                            .danger()
                            .label(getnotic_i18n::tr(
                                "Delete (removes recordings & transcripts)",
                            ))
                            .on_click(move |_, window, cx| {
                                let ids = ids.clone();
                                data.update(cx, |data, cx| {
                                    for id in ids {
                                        data.delete_meeting(id, cx);
                                    }
                                });
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

// ---------------------------------------------------------------- merge

/// "Merge meetings" (`MeetingMergeSheet.swift`): one new meeting from the
/// selected ones, with their originals folded into it.
pub(crate) struct MergeSheet {
    data: Entity<AppData>,
    meetings: Vec<Meeting>,
    title: Entity<InputState>,
    has_transcript: bool,
    summarize: bool,
    working: bool,
    error: Option<SharedString>,
}

impl MergeSheet {
    pub(crate) fn open(
        data: Entity<AppData>,
        mut meetings: Vec<Meeting>,
        window: &mut Window,
        cx: &mut App,
    ) {
        meetings.sort_by_key(|m| m.started_at);
        let library = data.read(cx).library.clone();
        let has_transcript = meetings
            .iter()
            .any(|meeting| library.transcript(meeting).ok().flatten().is_some());
        let first = meetings
            .first()
            .map(|m| m.display_title())
            .unwrap_or_default();
        let sheet = cx.new(|cx| Self {
            title: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(crate::i18n::placeholder("Merged meeting", window, cx))
                    .default_value(first)
            }),
            data,
            meetings,
            has_transcript,
            summarize: has_transcript,
            working: false,
            error: None,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.w(px(560.)).close_button(false).child(sheet.clone())
        });
    }

    fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.working {
            return;
        }
        let busy = self
            .meetings
            .iter()
            .find(|m| self.data.read(cx).is_processing(m.id));
        if let Some(meeting) = busy {
            self.error = Some(
                getnotic_core::merge::MergeError::ProcessingInProgress(meeting.display_title())
                    .localized()
                    .into(),
            );
            cx.notify();
            return;
        }
        self.working = true;
        self.error = None;
        cx.notify();
        let library = self.data.read(cx).library.clone();
        let meetings = self.meetings.clone();
        let title = self.title.read(cx).value().to_string();
        let summarize = self.summarize && self.has_transcript;
        let data = self.data.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_engine::library_ops::merge_meetings(&library, &meetings, &title)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(merged) => {
                    data.update(cx, |data, cx| {
                        if summarize {
                            // A partial merged transcript must never satisfy the
                            // summary: transcribe the joined audio first.
                            data.request(
                                AppEvent::ProcessMeeting {
                                    meeting_id: merged.meeting.id,
                                    transcribe: !merged.transcript_coverage_complete,
                                    summarize: true,
                                },
                                cx,
                            );
                        }
                        data.reload(cx);
                        data.open_meeting(merged.meeting.id, MeetingTab::Summary, None, cx);
                    });
                    window.close_dialog(cx);
                }
                Err(err) => {
                    this.working = false;
                    this.error = Some(err.localized().into());
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

impl Render for MergeSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let count = self.meetings.len().to_string();
        let total: f64 = self.meetings.iter().map(Meeting::duration_seconds).sum();
        let label = |text: &str| {
            div()
                .text_size(ty::SECONDARY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(lb.text_secondary)
                .child(crate::ui::text::paragraph(text.to_string()))
        };
        let sources = self.meetings.iter().enumerate().map(|(index, meeting)| {
            h_flex()
                .gap(px(10.))
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .size(px(22.))
                        .rounded_full()
                        .bg(lb.accent_fill.opacity(0.14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(ty::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(lb.accent_text)
                        .child((index + 1).to_string()),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(ty::BODY)
                                .text_color(lb.text)
                                .child(meeting.display_title()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(ty::CAPTION)
                                .text_color(lb.text_secondary)
                                .child(format!(
                                    "{} · {}",
                                    crate::state::day_label(meeting.started_at),
                                    super::model::row_detail(meeting, false)
                                )),
                        ),
                )
        });
        let summarize = self.summarize;
        v_flex()
            .gap(px(14.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(crate::ui::icon_tile(crate::ui::Ico::Group, lb.accent_fill, px(32.)))
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(ty::QUESTION)
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(lb.text)
                                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                        "Merge meetings",
                                    ))),
                            )
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.text_secondary)
                                    .child(crate::ui::text::paragraph(getnotic_i18n::format(
                                        "Create one reviewable timeline from {count} recordings.",
                                        &[("count", count.clone())],
                                    ))),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(label(getnotic_i18n::tr("New meeting name")))
                    .child(Input::new(&self.title)),
            )
            .child(
                v_flex()
                    .gap(px(8.))
                    .child(
                        h_flex()
                            .justify_between()
                            .child(label(getnotic_i18n::tr("Sources")))
                            .child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(lb.text_secondary)
                                    .child(getnotic_i18n::format(
                                        "{count} recordings · {duration}",
                                        &[
                                            ("count", count),
                                            (
                                                "duration",
                                                getnotic_core::time::meeting_duration_label(total),
                                            ),
                                        ],
                                    )),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap(px(8.))
                            .p(px(12.))
                            .rounded(px(10.))
                            .bg(lb.group_fill)
                            .border_1()
                            .border_color(lb.group_stroke)
                            .children(sources),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(ty::BODY)
                                    .text_color(lb.text)
                                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                        "Generate a fresh combined summary",
                                    ))),
                            )
                            .child(
                                div()
                                    .text_size(ty::CAPTION)
                                    .text_color(lb.text_secondary)
                                    .child(crate::ui::text::paragraph(if self.has_transcript {
                                        getnotic_i18n::tr(
                                            "Runs on the merged transcript after the new meeting is created.",
                                        )
                                    } else {
                                        getnotic_i18n::tr(
                                            "No source transcript is available, so there is nothing to summarize yet.",
                                        )
                                    })),
                            ),
                    )
                    .child(
                        gpui_kit::component::switch::Switch::new("merge-summarize")
                            .checked(summarize && self.has_transcript)
                            .disabled(!self.has_transcript)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.summarize = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_start()
                    .child(crate::ui::icon(crate::ui::Ico::ShieldCheck, px(14.), lb.accent_text))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ty::CAPTION)
                            .text_color(lb.text_secondary)
                            .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                "Original audio, transcripts, summaries, and speaker decisions stay preserved in their source folders. After the merge, those source rows are folded into one meeting, and each speaker keeps a source label so identities do not get mixed automatically.",
                            ))),
                    ),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.attention_text)
                        .child(crate::ui::text::paragraph(error)),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_end()
                    .child(
                        crate::ui::controls::bordered("merge-cancel", getnotic_i18n::tr("Cancel"))
                            .disabled(self.working)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(if self.working {
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .text_size(ty::SECONDARY)
                            .text_color(lb.text_secondary)
                            .child(gpui_kit::component::spinner::Spinner::new().small())
                            .child(getnotic_i18n::tr("Building merged meeting…"))
                            .into_any_element()
                    } else {
                        Button::new("merge-confirm")
                            .primary()
                            .label(getnotic_i18n::tr("Merge meetings"))
                            .on_click(cx.listener(|this, _, window, cx| this.merge(window, cx)))
                            .into_any_element()
                    }),
            )
    }
}

/// "Undo this merge?" (`MeetingWorkspaceView`'s confirmation).
pub(crate) fn confirm_undo_merge(
    data: Entity<AppData>,
    meeting: &Meeting,
    window: &mut Window,
    cx: &mut App,
) {
    let id = meeting.id;
    let count = meeting
        .merged_source_meeting_ids
        .as_ref()
        .map_or(0, |ids| ids.len())
        .to_string();
    window.open_dialog(cx, move |dialog, _, cx| {
        let lb = cx.lb().clone();
        let data = data.clone();
        dialog
            .w(px(440.))
            .title(
                div()
                    .text_size(ty::COLUMN_TITLE)
                    .font_weight(FontWeight::BOLD)
                    .child(getnotic_i18n::tr("Undo this merge?")),
            )
            .child(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(crate::ui::text::paragraph(getnotic_i18n::format(
                        "Remove this merged meeting and restore {count} original meetings? Their source folders will stay intact.",
                        &[("count", count.clone())],
                    ))),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap_2()
                    .justify_end()
                    .child(
                        crate::ui::controls::bordered("undo-merge-cancel", getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("undo-merge-confirm")
                            .danger()
                            .label(getnotic_i18n::tr("Undo merge"))
                            .on_click(move |_, window, cx| {
                                data.update(cx, |data, cx| data.undo_merge(id, cx));
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

pub(super) struct TranscriptionProgress {
    data: Entity<AppData>,
    meeting_id: Uuid,
    _subscription: Subscription,
}

impl TranscriptionProgress {
    pub(super) fn open(data: Entity<AppData>, meeting_id: Uuid, window: &mut Window, cx: &mut App) {
        data.update(cx, |data, cx| {
            if !data.is_processing(meeting_id) {
                data.processing.insert(meeting_id, ProcessingStage::Queued);
                data.request(
                    AppEvent::ProcessMeeting {
                        meeting_id,
                        transcribe: true,
                        summarize: false,
                    },
                    cx,
                );
                cx.notify();
            }
        });
        let sheet = cx.new(|cx| {
            let subscription = cx.observe_in(&data, window, |this: &mut Self, _, window, cx| {
                if !this.data.read(cx).processing.contains_key(&this.meeting_id) {
                    window.close_dialog(cx);
                }
                cx.notify();
            });
            Self {
                data,
                meeting_id,
                _subscription: subscription,
            }
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(420.))
                .title(getnotic_i18n::tr("Retranscribe"))
                .overlay_closable(false)
                .child(sheet.clone())
        });
    }
}

impl Render for TranscriptionProgress {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let data = self.data.read(cx);
        let stage = data
            .processing
            .get(&self.meeting_id)
            .cloned()
            .unwrap_or(ProcessingStage::Queued);
        let active = !matches!(
            stage,
            ProcessingStage::Failed(_) | ProcessingStage::WaitingForModels { .. }
        );
        let waiting_for_recording = active && data.recording.is_active();
        let background_id = format!("meeting:{}", self.meeting_id);
        let progress = transcription_percentage(
            &stage,
            data.background
                .iter()
                .find(|item| item.id.as_ref() == background_id)
                .and_then(|item| item.progress),
        );
        let label = if waiting_for_recording {
            getnotic_i18n::tr(
                "Recording takes priority. Retranscription will continue when recording ends.",
            )
            .to_string()
        } else if matches!(stage, ProcessingStage::PreparingModel(_)) {
            getnotic_i18n::tr("Preparing speech model").to_string()
        } else {
            super::detail::stage_label(&stage)
        };
        v_flex()
            .w_full()
            .gap(px(16.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .when(active, |this| {
                        this.child(gpui_kit::component::spinner::Spinner::new().small())
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(ty::BODY)
                            .text_color(if matches!(stage, ProcessingStage::Failed(_)) {
                                lb.attention_text
                            } else {
                                lb.text
                            })
                            .child(label),
                    )
                    .when_some(progress, |this, value| {
                        this.child(
                            div()
                                .text_size(ty::SECONDARY)
                                .text_color(lb.text_secondary)
                                .child(format!("{value:.0}%")),
                        )
                    }),
            )
            .when(active, |this| {
                this.child(
                    gpui_kit::component::progress::Progress::new("retranscription-progress")
                        .loading(progress.is_none())
                        .when_some(progress, |bar, value| bar.value(value)),
                )
            })
            .child(
                div()
                    .text_size(ty::SECONDARY)
                    .text_color(lb.text_secondary)
                    .child(getnotic_i18n::tr(
                        "Closing this dialog does not stop the background task.",
                    )),
            )
            .child(
                h_flex().justify_end().child(
                    crate::ui::controls::bordered(
                        "retranscription-close",
                        getnotic_i18n::tr("Close"),
                    )
                    .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}

fn transcription_percentage(stage: &ProcessingStage, fraction: Option<f32>) -> Option<f32> {
    if !matches!(stage, ProcessingStage::Transcribing) {
        return None;
    }
    fraction
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0., 1.) * 100.)
}

#[cfg(test)]
mod transcription_progress_tests {
    use super::*;

    #[test]
    fn progress_uses_real_transcription_fraction_without_stale_or_invalid_values() {
        assert_eq!(
            transcription_percentage(&ProcessingStage::Transcribing, Some(0.25)),
            Some(25.)
        );
        assert_eq!(
            transcription_percentage(&ProcessingStage::Queued, Some(0.9)),
            None
        );
        assert_eq!(
            transcription_percentage(&ProcessingStage::Transcribing, None),
            None
        );
        assert_eq!(
            transcription_percentage(&ProcessingStage::Transcribing, Some(f32::NAN)),
            None
        );
        assert_eq!(
            transcription_percentage(&ProcessingStage::Transcribing, Some(2.)),
            Some(100.)
        );
    }
}
