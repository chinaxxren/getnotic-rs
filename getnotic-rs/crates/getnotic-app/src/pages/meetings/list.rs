//! The meeting list column: header with Record, search, and day groups.

use crate::i18n::h_flex;
use getnotic_core::Meeting;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, ExternalPaths, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, list,
    px,
};

use super::{Entry, MeetingsPage, dialogs, model};
use crate::state::{AppData, ProcessingStage, day_label};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico};

impl MeetingsPage {
    /// Rebuilds the grouped rows when the library, query or recording changed.
    pub(super) fn rebuild_entries(&mut self, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        let live = data.recording.meeting().cloned();
        let key = (
            data.revision,
            self.query.clone(),
            live.as_ref().map(|m| m.id),
            data.meetings_loaded,
            data.meetings.len(),
            self.content_generation,
        );
        if self.entries_key.as_ref() == Some(&key) {
            return;
        }
        let needle = self.query.to_lowercase();
        let content = &self.content_matches;
        let matches = |m: &Meeting| {
            needle.is_empty()
                || m.display_title().to_lowercase().contains(&needle)
                || m.app_name.to_lowercase().contains(&needle)
                || content.contains(&m.id)
        };
        let mut entries = Vec::new();
        let live_id = live.as_ref().map(|m| m.id);
        if let Some(live) = live.filter(|m| matches(m)) {
            entries.push(Entry::Header(getnotic_i18n::tr("Recording Now").into()));
            entries.push(Entry::Meeting {
                meeting: Box::new(live),
                live: true,
            });
        }
        let mut current: Option<String> = None;
        for meeting in data
            .meetings
            .iter()
            .filter(|m| Some(m.id) != live_id && matches(m))
        {
            let label = day_label(meeting.started_at);
            if current.as_deref() != Some(label.as_str()) {
                entries.push(Entry::Header(label.clone().into()));
                current = Some(label);
            }
            entries.push(Entry::Meeting {
                meeting: Box::new(meeting.clone()),
                live: false,
            });
        }
        let old = self.list_state.item_count();
        self.list_state.splice(0..old, entries.len());
        self.entries = entries;
        self.entries_key = Some(key);
    }

    pub(super) fn meeting_ids(&self) -> Vec<uuid::Uuid> {
        self.entries
            .iter()
            .filter_map(|e| match e {
                Entry::Meeting { meeting, .. } => Some(meeting.id),
                Entry::Header(_) => None,
            })
            .collect()
    }

    fn move_selection(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.meeting_ids();
        if ids.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|id| ids.iter().position(|m| *m == id));
        let next = match current {
            Some(ix) => (ix as isize + by).clamp(0, ids.len() as isize - 1) as usize,
            None => 0,
        };
        let id = ids[next];
        self.select(id, window, cx);
        if let Some(entry_ix) = self
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Meeting { meeting, .. } if meeting.id == id))
        {
            self.list_state.scroll_to_reveal_item(entry_ix);
        }
    }

    fn on_list_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "f"
            && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
        {
            self.open_find(window, cx);
            cx.stop_propagation();
            return;
        }
        match event.keystroke.key.as_str() {
            "space" => self.toggle_playback(cx),
            "left" => self.seek_by(-5., cx),
            "right" => self.seek_by(5., cx),
            "up" => self.move_selection(-1, window, cx),
            "down" => self.move_selection(1, window, cx),
            "delete" => {
                if self.list_kind == super::MeetingListKind::Official {
                    cx.stop_propagation();
                    return;
                }
                let ids: Vec<_> = self.selected_meetings(cx).iter().map(|m| m.id).collect();
                if !ids.is_empty() {
                    dialogs::confirm_delete(self.data.clone(), ids, window, cx);
                } else if let Some(id) = self.selected {
                    dialogs::confirm_delete(self.data.clone(), vec![id], window, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // Replaced by the EchoMind table in `history.rs`; kept for the shortcuts
    // and merge flow it still owns.
    #[allow(dead_code)]
    pub(super) fn render_list_column(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lb = cx.lb().clone();
        let data = self.data.read(cx);
        let loaded = data.meetings_loaded;
        let library_empty = data.meetings.is_empty() && data.recording.meeting().is_none();
        let failed: Vec<uuid::Uuid> = data
            .processing
            .iter()
            .filter(|(_, stage)| matches!(stage, ProcessingStage::Failed(_)))
            .map(|(id, _)| *id)
            .collect();
        let importing = data.importing.first().cloned();
        let selection = self.selected_meetings(cx);
        let can_merge = getnotic_core::merge::can_merge(&selection, |id| data.is_processing(id));
        let data_entity = self.data.clone();

        let header =
            v_flex()
                .flex_none()
                .px(metric::PANEL_PADDING)
                .pt(px(8.))
                .gap(px(10.))
                .when_some(importing, |this, name| {
                    this.child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .text_size(ty::SECONDARY)
                            .text_color(lb.text_secondary)
                            .child(Spinner::new().xsmall())
                            .child(div().flex_1().min_w_0().truncate().child(
                                getnotic_i18n::tr("Importing %@…").replacen("%@", &name, 1),
                            )),
                    )
                })
                .when(!failed.is_empty(), |this| {
                    let data_entity = data_entity.clone();
                    let failed = failed.clone();
                    this.child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .text_size(ty::SECONDARY)
                            .child(ui::icon(Ico::TriangleAlert, px(14.), lb.attention_text))
                            .child(div().flex_1().text_color(lb.attention_text).child(
                                crate::ui::text::paragraph(getnotic_i18n::format(
                                    "{0} failed",
                                    &[("0", format!("{}", failed.len()))],
                                )),
                            ))
                            .child(ui::link(
                                "meetings-retry-failed",
                                getnotic_i18n::tr("Retry"),
                                move |_, cx| {
                                    data_entity.update(cx, |data, cx| {
                                        for id in &failed {
                                            data.request(
                                                crate::state::AppEvent::ProcessMeeting {
                                                    meeting_id: *id,
                                                    transcribe: true,
                                                    summarize: true,
                                                },
                                                cx,
                                            );
                                        }
                                    })
                                },
                                cx,
                            )),
                    )
                });

        let body: AnyElement = if !loaded {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(Spinner::new().small())
                .child(
                    div()
                        .text_size(ty::BODY)
                        .text_color(lb.text_secondary)
                        .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                            "Loading your meeting library…",
                        ))),
                )
                .into_any_element()
        } else if self.entries.is_empty() {
            let (title, message) = if library_empty && self.query.is_empty() {
                (
                    getnotic_i18n::tr("No meetings yet"),
                    getnotic_i18n::tr("Start a recording to create your first meeting."),
                )
            } else {
                (
                    getnotic_i18n::tr("No matching meetings"),
                    getnotic_i18n::tr("Try different words, a meeting title, or app."),
                )
            };
            let start_data = data_entity.clone();
            v_flex()
                .flex_1()
                .justify_center()
                .child(
                    ui::empty_state(Ico::AudioLines, title, message, cx)
                        .w_full()
                        .when(library_empty && self.query.is_empty(), |this| {
                            this.child(
                                div().pt(px(10.)).child(
                                    Button::new("meetings-empty-start")
                                        .primary()
                                        .small()
                                        .label(getnotic_i18n::tr("Start live transcription"))
                                        .on_click(move |_, _, cx| {
                                            start_data.update(cx, |data, cx| {
                                                data.open_live_transcription(
                                                    getnotic_core::settings::ModelSource::Local,
                                                    cx,
                                                )
                                            })
                                        }),
                                ),
                            )
                        }),
                )
                .into_any_element()
        } else {
            div()
                .id("meetings-list")
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    h_flex()
                        .flex_none()
                        .h(px(42.))
                        .px(px(18.))
                        .items_center()
                        .border_b_1()
                        .border_color(lb.separator)
                        .text_size(ty::SECONDARY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(lb.text_secondary)
                        .child(div().flex_1().child(getnotic_i18n::tr("Text")))
                        .child(div().w(px(180.)).child(getnotic_i18n::tr("Time")))
                        .child(div().w(px(72.)).child(getnotic_i18n::tr("Actions"))),
                )
                .child(
                    list(
                        self.list_state.clone(),
                        cx.processor(|this, ix: usize, window, cx| {
                            this.render_entry(ix, window, cx)
                        }),
                    )
                    .size_full(),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .h(px(48.))
                        .px(px(18.))
                        .items_center()
                        .border_t_1()
                        .border_color(lb.separator)
                        .text_size(ty::SECONDARY)
                        .text_color(lb.text_secondary)
                        .child(
                            div().flex_1().child(getnotic_i18n::format(
                                "{0} records",
                                &[(
                                    "0",
                                    self.entries
                                        .iter()
                                        .filter(|entry| matches!(entry, Entry::Meeting { .. }))
                                        .count()
                                        .to_string(),
                                )],
                            )),
                        )
                        .child(
                            Button::new("meetings-prev")
                                .small()
                                .ghost()
                                .icon(ui::violet_icon(Ico::ChevronLeft))
                                .tooltip(getnotic_i18n::tr("Previous page"))
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.list_state.scroll_to_reveal_item(0);
                                })),
                        )
                        .child(div().px(px(10.)).text_color(lb.text).child("1"))
                        .child(
                            Button::new("meetings-next")
                                .small()
                                .ghost()
                                .icon(ui::violet_icon(Ico::ChevronRight))
                                .tooltip(getnotic_i18n::tr("Next page"))
                                .on_click(cx.listener(|this, _, _, _| {
                                    this.list_state.scroll_to_reveal_item(
                                        this.entries.len().saturating_sub(1),
                                    );
                                })),
                        ),
                )
                .vertical_scrollbar(&self.list_state)
                .into_any_element()
        };

        let merge_bar = (selection.len() > 1).then(|| {
            let page = cx.entity().downgrade();
            let meetings = selection.clone();
            // The column is narrow: the action shares the title row and the
            // explanation gets the full width below it.
            v_flex()
                .flex_none()
                .mx(px(10.))
                .mb(px(10.))
                .px(px(12.))
                .py(px(9.))
                .gap(px(4.))
                .rounded(metric::ROW_RADIUS)
                .border_1()
                .border_color(lb.accent_fill.opacity(0.22))
                .bg(lb.hover)
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(ui::icon(Ico::Group, px(16.), lb.accent_text))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ty::BODY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(lb.text)
                                .child(getnotic_i18n::format(
                                    "{count} meetings selected",
                                    &[("count", selection.len().to_string())],
                                )),
                        )
                        .child(
                            ui::controls::bordered("meetings-merge", getnotic_i18n::tr("Merge…"))
                                .small()
                                .disabled(!can_merge)
                                .on_click(move |_, window, cx| {
                                    let meetings = meetings.clone();
                                    let _ = page.update(cx, |this, cx| {
                                        dialogs::MergeSheet::open(
                                            this.data.clone(),
                                            meetings,
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.text_secondary)
                        .child(crate::ui::text::paragraph(if can_merge {
                            getnotic_i18n::tr("Create one timeline and fold the originals into it")
                        } else {
                            getnotic_i18n::tr("Select completed meetings that are not processing")
                        })),
                )
        });

        let drop_target = lb.accent_fill;
        let drop_data = data_entity.clone();
        v_flex()
            .id("meetings-column")
            .when(self.selected.is_some(), |this| {
                this.w(metric::CONTENT_COLUMN_WIDTH).flex_none()
            })
            .when(self.selected.is_none(), |this| this.flex_1().min_w_0())
            .h_full()
            .border_r_1()
            .border_color(lb.separator)
            .track_focus(&self.list_focus)
            .on_key_down(cx.listener(Self::on_list_key))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_target.opacity(0.08)))
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let files: Vec<_> = paths
                    .paths()
                    .iter()
                    .filter(|p| getnotic_core::import::is_importable(p))
                    .cloned()
                    .collect();
                drop_data.update(cx, |data, cx| data.import_recordings(files, cx));
            })
            .child(header)
            .child(body)
            .children(merge_bar)
    }

    fn render_entry(
        &mut self,
        ix: usize,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lb = cx.lb().clone();
        let Some(entry) = self.entries.get(ix).cloned() else {
            return div().into_any_element();
        };
        match entry {
            Entry::Header(label) => div()
                .px(px(18.))
                .pt(px(if ix == 0 { 4. } else { 12. }))
                .pb(px(5.))
                .text_size(ty::CAPTION)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(lb.text_secondary)
                .child(label)
                .into_any_element(),
            Entry::Meeting { meeting, live } => {
                let selected =
                    self.selected == Some(meeting.id) || self.selection.contains(&meeting.id);
                let next_selected = matches!(self.entries.get(ix + 1), Some(Entry::Meeting { meeting: next, .. }) if Some(next.id) == self.selected || self.selection.contains(&next.id));
                let next_is_meeting =
                    matches!(self.entries.get(ix + 1), Some(Entry::Meeting { .. }));
                let stage = self.data.read(cx).processing.get(&meeting.id).cloned();
                let live_level = match &self.data.read(cx).recording {
                    crate::state::RecordingState::Recording {
                        elapsed_seconds,
                        mic_level,
                        system_level,
                        ..
                    } if live => Some((mic_level.max(*system_level), *elapsed_seconds)),
                    _ => None,
                };
                let id = meeting.id;
                let date = model::date_label(meeting.started_at);
                let hover = lb.hover;
                let data = self.data.clone();
                let row = h_flex()
                    .id(("meeting-row", ix))
                    .w_full()
                    .px(px(8.))
                    .py(px(7.))
                    .gap(px(10.))
                    .items_center()
                    .rounded(metric::ROW_RADIUS)
                    .cursor_pointer()
                    .when(selected, |this| this.bg(lb.sidebar_selection))
                    .when(!selected, |this| this.hover(move |s| s.bg(hover)))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.))
                            .items_center()
                            .when(live, |this| {
                                this.child(ui::status_dot(lb.recording, px(8.)))
                            })
                            .child(div().size(px(8.)).rounded_full().bg(lb.accent_fill))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ty::BODY)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(lb.text)
                                    .child(meeting.display_title()),
                            )
                            .when_some(live_level, |this, (level, elapsed)| {
                                this.child(super::live::live_bars(level, elapsed, lb.recording))
                            }),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .text_size(ty::SECONDARY)
                            .text_color(lb.supporting)
                            .child(date),
                    )
                    .child(
                        Button::new("meeting-more")
                            .small()
                            .ghost()
                            .icon(ui::violet_icon(Ico::Ellipsis))
                            .tooltip(getnotic_i18n::tr("Meeting actions")),
                    )
                    .when_some(stage.filter(|_| !live), |this, stage| {
                        this.child(stage_badge(&stage, id, data, cx))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.list_focus.focus(window, cx);
                        }),
                    )
                    .on_click(
                        cx.listener(move |this, event: &gpui_kit::ClickEvent, window, cx| {
                            this.click_row(id, event.modifiers(), window, cx)
                        }),
                    )
                    .context_menu({
                        let data = self.data.clone();
                        let page = cx.entity().downgrade();
                        // A menu on a selected row acts on the whole selection.
                        let group: Vec<Meeting> = {
                            let selection = self.selected_meetings(cx);
                            if selection.len() > 1 && selection.iter().any(|m| m.id == id) {
                                selection
                            } else {
                                Vec::new()
                            }
                        };
                        let can_merge = getnotic_core::merge::can_merge(&group, |id| {
                            self.data.read(cx).is_processing(id)
                        });
                        move |menu, _, _| {
                            let data = data.clone();
                            if group.len() > 1 {
                                let ids: Vec<_> = group.iter().map(|m| m.id).collect();
                                let count = group.len().to_string();
                                let page = page.clone();
                                let meetings = group.clone();
                                let merge_data = data.clone();
                                menu.item(
                                    PopupMenuItem::new(getnotic_i18n::format(
                                        "Merge {count} meetings…",
                                        &[("count", count.clone())],
                                    ))
                                    .disabled(!can_merge)
                                    .on_click(
                                        move |_, window, cx| {
                                            let meetings = meetings.clone();
                                            let data = merge_data.clone();
                                            let _ = page.update(cx, |_, cx| {
                                                dialogs::MergeSheet::open(
                                                    data, meetings, window, cx,
                                                )
                                            });
                                        },
                                    ),
                                )
                                .item(
                                    PopupMenuItem::new(getnotic_i18n::format(
                                        "Delete {count} meetings…",
                                        &[("count", count)],
                                    ))
                                    .on_click(
                                        move |_, window, cx| {
                                            dialogs::confirm_delete(
                                                data.clone(),
                                                ids.clone(),
                                                window,
                                                cx,
                                            );
                                        },
                                    ),
                                )
                            } else {
                                menu.item(
                                    PopupMenuItem::new(getnotic_i18n::tr("Delete meeting…"))
                                        .on_click(move |_, window, cx| {
                                            dialogs::confirm_delete(
                                                data.clone(),
                                                vec![id],
                                                window,
                                                cx,
                                            );
                                        }),
                                )
                            }
                        }
                    });
                v_flex()
                    .w_full()
                    .px(px(10.))
                    .child(row)
                    .when(next_is_meeting && !selected && !next_selected, |this| {
                        this.child(div().mx(px(8.)).h(px(1.)).bg(lb.separator))
                    })
                    .when(!(next_is_meeting && !selected && !next_selected), |this| {
                        this.child(div().h(px(1.)))
                    })
                    .into_any_element()
            }
        }
    }
}

/// Opens the same single-file upload sheet as the Web client.
pub(crate) fn choose_recordings(
    data: gpui_kit::Entity<AppData>,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let sheet = cx.new(|cx| ImportSheet::new(data.clone(), window, cx));
    show_import_sheet(sheet, 458., false, window, cx);
}

fn show_import_sheet(
    sheet: gpui_kit::Entity<ImportSheet>,
    height: f32,
    focus_link: bool,
    window: &mut Window,
    cx: &mut gpui_kit::App,
) {
    let margin_top = ((window.viewport_size().height - px(height)) / 2.).max(px(0.));
    let initial_focus = std::rc::Rc::new(std::cell::Cell::new(focus_link));
    window.open_dialog(cx, move |dialog, window, cx| {
        if initial_focus.replace(false) {
            let input = sheet.read(cx).link_input.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        dialog
            .w(px(860.))
            .p(px(0.))
            .margin_top(margin_top)
            .overlay_closable(false)
            .keyboard(false)
            .child(sheet.clone())
    });
}

#[derive(Clone, Copy)]
enum ImportPicker {
    Audio,
    Video,
    All,
}

struct ImportSheet {
    data: gpui_kit::Entity<AppData>,
    selected: Vec<SharedString>,
    busy: bool,
    progress_label: Option<SharedString>,
    error: Option<SharedString>,
    link_mode: bool,
    link_submitting: bool,
    link_error: Option<SharedString>,
    link_status: Option<SharedString>,
    link_input: gpui_kit::Entity<TextareaState>,
    tracked_task_id: Option<i64>,
    _subscription: Subscription,
}

impl ImportSheet {
    fn new(data: gpui_kit::Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe_in(&data, window, |this, _, window, cx| {
            let task = this.data.read(cx).import_task.clone();
            let post_processing = this.data.read(cx).import_post_processing;
            let importing_empty = this.data.read(cx).importing.is_empty();
            if let Some(task) = task {
                if this.tracked_task_id != Some(task.task_id) {
                    this.tracked_task_id = Some(task.task_id);
                    this.poll_task(task.task_id, window, cx);
                }
                this.busy =
                    !matches!(task.status.as_str(), "completed" | "failed") || post_processing;
                match task.status.as_str() {
                    "failed" => {
                        this.busy = false;
                        this.error = Some(task.error_code.clone().into());
                    }
                    "completed" => {
                        if task.post_processing_state == "failed" {
                            this.busy = false;
                            this.error = Some(task.post_processing_reason.clone().into());
                        } else if task.post_processing_state == "skipped" {
                            this.busy = false;
                            window.close_dialog(cx);
                        } else if post_processing {
                            this.progress_label =
                                Some(getnotic_i18n::tr("Generating summary").into());
                        } else {
                            this.busy = false;
                        }
                    }
                    _ => {
                        this.progress_label = Some(import_stage_label(&task.current_stage).into());
                    }
                }
            } else if importing_empty && this.busy {
                this.busy = false;
            }
            cx.notify();
        });
        if data.read(cx).import_task.is_none()
            && let Some(token) = getnotic_engine::secrets::getnotic_token()
        {
            let restore_data = data.clone();
            let base = getnotic_core::config::Config::global().base_url();
            cx.spawn(async move |_, cx| {
                let tasks = cx
                    .background_spawn(async move {
                        getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                            .import_tasks(10)
                    })
                    .await;
                if let Ok(tasks) = tasks
                    && let Some(task) = tasks
                        .into_iter()
                        .find(|task| !matches!(task.status.as_str(), "completed" | "failed"))
                {
                    let _ = restore_data.update(cx, |data, cx| {
                        data.import_task = Some(task);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Self {
            data,
            selected: Vec::new(),
            busy: false,
            progress_label: None,
            error: None,
            link_mode: false,
            link_submitting: false,
            link_error: None,
            link_status: None,
            link_input: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(12)
                    .placeholder(getnotic_i18n::tr("Paste video link"))
            }),
            tracked_task_id: None,
            _subscription: subscription,
        }
    }

    fn poll_task(&self, task_id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data.clone();
        let sheet = cx.entity();
        let handle = window.window_handle();
        let base = getnotic_core::config::Config::global().base_url();
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            return;
        };
        cx.spawn(async move |_, cx| {
            let mut consecutive_errors = 0u8;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(2500))
                    .await;
                let task_base = base.clone();
                let task_token = token.clone();
                let result = cx
                    .background_spawn(async move {
                        getnotic_ai::getnotic_summary::SummaryClient::new(&task_base, &task_token)
                            .import_task(task_id)
                    })
                    .await;
                let task = match result {
                    Ok(task) => {
                        consecutive_errors = 0;
                        task
                    }
                    Err(error) => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        log::warn!("import task polling failed task={task_id} consecutive_errors={consecutive_errors}: {error}");
                        if consecutive_errors < 3 {
                            continue;
                        }
                        let message = getnotic_i18n::tr("Import status could not be reached. Please try again.");
                        let _ = sheet.update(cx, |this, cx| {
                            this.busy = false;
                            this.error = Some(message.into());
                            cx.notify();
                        });
                        break;
                    }
                };
                log::info!(
                    "import task status task={} status={} stage={} error_code={} post_processing={} reason={}",
                    task_id,
                    task.status,
                    task.current_stage,
                    task.error_code,
                    task.post_processing_state,
                    task.post_processing_reason
                );
                let summary_pending = task.status == "completed"
                    && task.post_processing_state == "submitted"
                    && task.meeting_id.is_some();
                let summary_state = if summary_pending {
                    let summary_base = base.clone();
                    let summary_token = token.clone();
                    let meeting_id = task.meeting_id.unwrap().to_string();
                    Some(cx.background_spawn(async move {
                        getnotic_ai::getnotic_summary::SummaryClient::new(&summary_base, &summary_token)
                            .latest_job(&meeting_id)
                    }).await)
                } else {
                    None
                };
                let summary_done = summary_state.as_ref().is_some_and(|result| {
                    matches!(result, Ok(job) if matches!(job.state(), getnotic_ai::getnotic_summary::JobStatus::Success | getnotic_ai::getnotic_summary::JobStatus::Failed | getnotic_ai::getnotic_summary::JobStatus::Cancelled))
                });
                let post_processing_wait = task.status == "completed"
                    && matches!(task.post_processing_state.as_str(), "pending" | "submitted");
                let post_processing_done = matches!(
                    task.post_processing_state.as_str(),
                    "skipped" | "failed"
                ) || (summary_pending && summary_done);
                let terminal = task.status == "failed"
                    || (task.status == "completed"
                        && post_processing_done);
                let completed_meeting = task.meeting_id.filter(|_| task.status == "completed");
                let _ = cx.update_window(handle, |_, window, cx| {
                    let _ = data.update(cx, |data, cx| {
                        if data
                            .import_task
                            .as_ref()
                            .is_some_and(|current| current.task_id == task_id)
                        {
                            data.import_task = Some(task.clone());
                            data.import_post_processing = post_processing_wait && !post_processing_done;
                            if terminal {
                                data.importing.clear();
                            }
                            cx.notify();
                        }
                    });
                    if task.status == "failed" {
                        let reason = import_failure_message(&task.error_code);
                        let _ = sheet.update(cx, |sheet, cx| {
                            sheet.busy = false;
                            sheet.error = Some(reason.into());
                            sheet.progress_label = Some(import_stage_label("failed").into());
                            cx.notify();
                        });
                    }
                    if let Some(server_id) = completed_meeting.filter(|_| post_processing_done) {
                        let local = data
                            .read(cx)
                            .meetings
                            .iter()
                            .find(|meeting| {
                                meeting.getnotic_meeting_id().as_deref()
                                    == Some(&server_id.to_string())
                            })
                            .map(|meeting| meeting.id);
                        let meeting_id = local.or_else(|| {
                            let title = if task.source_name.trim().is_empty() {
                                "Imported recording"
                            } else {
                                &task.source_name
                            };
                            let library = data.read(cx).library.clone();
                            let mut meeting = library
                                .create_meeting(title, "Imported recording", chrono::Utc::now())
                                .ok()?;
                            meeting.ended_at = Some(chrono::Utc::now());
                            meeting.imported_file_names = Some(vec![task.source_name.clone()]);
                            meeting.set_getnotic_meeting_id(&server_id.to_string());
                            library.save_meeting(&meeting).ok()?;
                            Some(meeting.id)
                        });
                        if let Some(meeting_id) = meeting_id {
                            let _ = data.update(cx, |data, cx| {
                                data.reload(cx);
                                data.open_meeting(
                                    meeting_id,
                                    crate::state::MeetingTab::Summary,
                                    None,
                                    cx,
                                );
                            });
                            window.close_dialog(cx);
                        }
                    }
                });
                if terminal {
                    break;
                }
            }
        })
        .detach();
    }

    fn retry_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.data.read(cx).import_task.clone() else {
            return;
        };
        if task.status != "failed" {
            self.busy = true;
            self.error = None;
            self.progress_label = Some(import_stage_label(&task.current_stage).into());
            self.poll_task(task.task_id, window, cx);
            cx.notify();
            return;
        }
        let task_id = task.task_id;
        let sheet = cx.entity();
        let base = getnotic_core::config::Config::global().base_url();
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                        .retry_import_task(task_id)
                })
                .await;
            let _ = sheet.update(cx, |this, cx| {
                match result {
                    Ok(task) => {
                        this.tracked_task_id = None;
                        this.data.update(cx, |data, cx| {
                            data.import_task = Some(task);
                            cx.notify();
                        });
                    }
                    Err(error) => {
                        this.busy = false;
                        this.error = Some(error.to_string().into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick(&mut self, picker: ImportPicker, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let receiver = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(getnotic_i18n::tr("Import Recording").into()),
        });
        let sheet = cx.entity();
        cx.spawn(async move |_, cx| {
            let picked = receiver.await;
            let _ = sheet.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.submit(paths, picker, cx),
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(err)) => {
                    this.error = Some(
                        getnotic_i18n::format(
                            "No file chooser is available: {err}",
                            &[("err", format!("{err:#}"))],
                        )
                        .into(),
                    );
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn submit(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        picker: ImportPicker,
        cx: &mut Context<Self>,
    ) {
        let files: Vec<_> = paths
            .into_iter()
            .filter(|path| getnotic_core::import::is_importable(path))
            .filter(|path| match picker {
                ImportPicker::Audio => !matches!(
                    path.extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some("mp4" | "m4v" | "mov" | "mkv")
                ),
                ImportPicker::Video => matches!(
                    path.extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some("mp4" | "m4v" | "mov" | "mpeg" | "mkv")
                ),
                ImportPicker::All => true,
            })
            .collect();
        if files.is_empty() {
            self.error =
                Some(getnotic_i18n::tr("Please choose a supported audio or video file.").into());
            cx.notify();
            return;
        }
        let files: Vec<_> = files.into_iter().take(1).collect();
        self.selected = files
            .iter()
            .filter_map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned().into())
            })
            .collect();
        self.error = None;
        self.busy = true;
        self.progress_label = Some(getnotic_i18n::tr("Importing recording").into());
        self.data
            .update(cx, |data, cx| data.import_recordings(files, cx));
        cx.notify();
    }

    fn submit_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.link_input.read(cx).value().trim().to_string();
        if url.is_empty() || self.link_submitting {
            return;
        }
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            self.link_error =
                Some(getnotic_i18n::tr("Please sign in to import a video link.").into());
            cx.notify();
            return;
        };
        self.link_submitting = true;
        self.link_error = None;
        self.link_status = None;
        let base = getnotic_core::config::Config::global().base_url();
        let client = getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token);
        let sheet = cx.entity();
        let data = self.data.clone();
        let library = self.data.read(cx).library.clone();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let result = cx.background_spawn(async move { client.create_import_url(&url) }).await;
            match result {
                Ok(task) if task.task_id > 0 => {
                    let task_id = task.task_id;
                    let poll_data = data.clone();
                    let poll_sheet = sheet.clone();
                    let poll_library = library.clone();
                    let source_name = task.source_name.clone();
                    let (token, base) = (token.clone(), base.clone());
                    cx.spawn(async move |cx| {
                        let mut interval = std::time::Duration::from_millis(2500);
                        loop {
                            cx.background_executor().timer(interval).await;
                            let (task_base, task_token) = (base.clone(), token.clone());
                            match cx.background_spawn(async move {
                                getnotic_ai::getnotic_summary::SummaryClient::new(&task_base, &task_token)
                                    .import_task(task_id)
                            }).await {
                                Ok(task) if task.status == "completed" => {
                                    if let Some(remote_id) = task.meeting_id {
                                        if task.post_processing_state == "submitted" {
                                            let (base, token) = (base.clone(), token.clone());
                                            let remote = remote_id.to_string();
                                            let _ = cx.background_spawn(async move {
                                                getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                                                    .wait_for_summary(&remote, || {})
                                            }).await;
                                        }
                                        let title = if task.source_name.trim().is_empty() { source_name.clone() } else { task.source_name.clone() };
                                        let local = cx.background_spawn(async move {
                                            let mut meeting = poll_library.create_meeting(
                                                &title,
                                                "Imported video",
                                                chrono::Utc::now(),
                                            )?;
                                            meeting.ended_at = Some(chrono::Utc::now());
                                            meeting.set_getnotic_meeting_id(&remote_id.to_string());
                                            poll_library.save_meeting(&meeting)?;
                                            anyhow::Ok(meeting.id)
                                        }).await;
                                        match local {
                                            Ok(id) => {
                                                let _ = cx.update_window(window_handle, |_, window, cx| {
                                                    let _ = poll_data.update(cx, |data, cx| {
                                                        data.reload(cx);
                                                        data.open_meeting(id, crate::state::MeetingTab::Summary, None, cx);
                                                    });
                                                    window.close_dialog(cx);
                                                });
                                            }
                                            Err(err) => log::error!("could not save imported video meeting index: {err:#}"),
                                        }
                                    }
                                    let _ = poll_sheet.update(cx, |this, cx| {
                                        this.link_submitting = false;
                                        this.link_mode = false;
                                        cx.notify();
                                    });
                                    break;
                                }
                                Ok(task) if task.status == "failed" => {
                                    let message = task.error_code;
                                    log::warn!("video URL import failed task={task_id}: {message}");
                                    let _ = poll_sheet.update(cx, |this, cx| {
                                        this.link_submitting = false;
                                        this.link_error = Some(if message.is_empty() { getnotic_i18n::tr("Import failed. Please try again.").into() } else { message.into() });
                                        cx.notify();
                                    });
                                    break;
                                }
                                Err(err) => {
                                    log::warn!("video URL import status failed task={task_id}: {err}");
                                    let message: SharedString = err.to_string().into();
                                    let _ = poll_sheet.update(cx, |this, cx| {
                                        this.link_submitting = false;
                                        this.link_error = Some(message);
                                        cx.notify();
                                    });
                                    break;
                                }
                                _ => interval = std::time::Duration::from_millis(2500),
                            }
                        }
                    }).detach();
                    let _ = sheet.update(cx, |this, cx| {
                        this.link_status = Some(getnotic_i18n::format("Import task {0} is processing.", &[("0", task_id.to_string())]).into());
                        cx.notify();
                    });
                }
                Ok(_) => {
                    let _ = sheet.update(cx, |this, cx| {
                        this.link_submitting = false;
                        this.link_error = Some(getnotic_i18n::tr("The server returned an invalid import task.").into());
                        cx.notify();
                    });
                }
                Err(err) => {
                    let message: SharedString = err.to_string().into();
                    let _ = sheet.update(cx, |this, cx| {
                        this.link_submitting = false;
                        this.link_error = Some(message);
                        cx.notify();
                    });
                }
            }
        }).detach();
    }
}

impl Render for ImportSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        if self.link_mode {
            return self.render_link(cx).into_any_element();
        }
        let importing_label = self.progress_label.clone();
        let (upload_progress, task) = {
            let data = self.data.read(cx);
            (data.import_progress, data.import_task.clone())
        };
        let supported = getnotic_i18n::tr(
            "Supported formats: FLAC, MP3, MPEG, MPGA, M4A, OGG, WAV, AIFF, CAF, MP4, MOV, M4V, MKV",
        );
        let accent = lb.accent_fill;
        let sheet = cx.entity();
        let choose = |id: &'static str, icon: Ico, label: &'static str, picker: ImportPicker| {
            let sheet = sheet.clone();
            Button::new(id)
                .outline()
                .small()
                .rounded_full()
                .border_color(lb.separator)
                .text_color(lb.text_secondary)
                .icon(ui::violet_icon(icon))
                .label(getnotic_i18n::tr(label))
                .disabled(self.busy)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    sheet.update(cx, |this, cx| this.pick(picker, cx));
                })
        };
        v_flex()
            .items_center()
            .text_center()
            .bg(lb.elevated)
            .pt(px(37.))
            .px(px(28.))
            .pb(px(28.))
            .child(
                div()
                    .size(px(48.))
                    .rounded_full()
                    .bg(lb.accent_wash)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(ui::icon(Ico::CloudUpload, px(24.), accent)),
            )
            .child(
                div()
                    .mt(px(23.))
                    .text_size(px(16.))
                    .line_height(px(24.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(lb.text)
                    .child(getnotic_i18n::tr("Based on your uploads")),
            )
            .child(
                div()
                    .mt(px(6.))
                    .max_w(px(520.))
                    .text_size(px(14.))
                    .line_height(px(24.))
                    .text_color(lb.supporting)
                    .child(getnotic_i18n::tr(
                        "Automatically generate sentence-aligned translations, summaries, and mind maps.",
                    )),
            )
            .child(
                v_flex()
                    .id("import-recording-drop-zone")
                    .mt(px(23.))
                    .h(px(245.))
                    .w_full()
                    .gap(px(8.))
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_dashed()
                    .border_color(lb.separator)
                    .bg(lb.group_fill)
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(lb.hover))
                    .on_click(cx.listener(|this, _, _, cx| this.pick(ImportPicker::All, cx)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.submit(paths.paths().to_vec(), ImportPicker::All, cx)
                    }))
                    .child(
                        div()
                            .text_size(px(20.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Click to upload or drop files")),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .text_color(lb.text_secondary)
                            .child(supported),
                    )
                    .child(h_flex().text_size(px(14.)).line_height(px(20.)).text_color(lb.supporting)
                        .child(getnotic_i18n::tr("Have both audio and video for the same course? Upload the "))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(lb.text).child(getnotic_i18n::tr("audio")))
                        .child(getnotic_i18n::tr(" for faster processing.")))
                    .child(
                        h_flex()
                            .mt(px(16.))
                            .gap(px(12.))
                            .justify_center()
                            .child(choose("import-audio", Ico::Mic, "Upload audio", ImportPicker::Audio))
                            .child(choose("import-video", Ico::Video, "Upload video", ImportPicker::Video))
                            .child({
                                let sheet = sheet.clone();
                                Button::new("import-paste-link")
                                    .outline()
                                    .small()
                                    .rounded_full()
                                    .border_color(lb.separator)
                                    .text_color(lb.text_secondary)
                                    .icon(ui::violet_icon(Ico::Link))
                                    .label(getnotic_i18n::tr("Paste link"))
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        sheet.update(cx, |this, cx| {
                                            this.link_mode = true;
                                            cx.notify();
                                        });
                                        window.close_dialog(cx);
                                        show_import_sheet(sheet.clone(), 538., true, window, cx);
                                    })
                            }),
                    ),
            )
            .when(!self.selected.is_empty(), |this| {
                this.child(
                    div()
                        .max_w(px(560.))
                        .truncate()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.accent_text)
                        .child(getnotic_i18n::format(
                            "Selected files: {0}",
                            &[("0", self.selected.iter().map(|name| name.as_ref()).collect::<Vec<_>>().join(", "))],
                        )),
                )
            })
            .when(self.busy, |this| {
                this.child(
                    v_flex()
                        .w_full()
                        .mt(px(12.))
                        .gap(px(8.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .text_size(ty::SECONDARY)
                                .text_color(lb.text_secondary)
                                .child(Spinner::new().xsmall())
                                .child(importing_label.unwrap_or_else(|| {
                                    getnotic_i18n::tr("Processing locally").into()
                                })),
                        )
                        .child(
                            gpui_kit::component::progress::Progress::new("import-recording-progress")
                                .when_some(upload_progress, |progress, value| progress.value(value))
                                .when(upload_progress.is_none() && task.as_ref().is_some_and(|task| !matches!(task.status.as_str(), "failed" | "completed")), |progress| {
                                    progress.value(import_stage_progress(task.as_ref().map(|task| task.current_stage.as_str()).unwrap_or("pending")))
                                })
                                .when(upload_progress.is_none() && task.as_ref().is_some_and(|task| task.status == "completed") && self.data.read(cx).import_post_processing, |progress| progress.value(96.))
                                .when(upload_progress.is_none() && task.is_none(), |progress| progress.loading(true))
                                .color(accent),
                        ),
                )
            })
            .when_some(self.error.clone(), |this, error| {
                let failed = task.as_ref().is_some_and(|task| task.status == "failed");
                this.child(
                    h_flex().w_full().items_center().justify_between()
                        .child(div().flex_1().min_w_0().text_size(ty::SECONDARY).text_color(lb.attention_text).child(error))
                        .when(task.is_some(), |row| row.child(Button::new("import-retry-task").small().ghost().icon(ui::violet_icon(Ico::Undo2)).label(getnotic_i18n::tr(if failed { "Retry" } else { "Check again" })).on_click(cx.listener(|this, _, window, cx| this.retry_task(window, cx))))),
                )
            })
            .into_any_element()
    }
}

fn import_stage_progress(stage: &str) -> f32 {
    match stage {
        "pending" => 5.,
        "fetching_source" => 15.,
        "extracting" => 25.,
        "uploading_temporary_asset" => 35.,
        "transcribing" => 50.,
        "translating" => 65.,
        "persisting" => 78.,
        "checking_quota" => 84.,
        "billing" => 90.,
        "submitting_post_processing" => 96.,
        "completed" => 100.,
        _ => 0.,
    }
}

fn import_stage_label(stage: &str) -> String {
    let key = match stage {
        "pending" => "Queued",
        "fetching_source" => "Fetching source",
        "extracting" => "Extracting audio",
        "uploading_temporary_asset" => "Uploading audio",
        "transcribing" => "Transcribing",
        "translating" => "Translating",
        "persisting" => "Saving transcript",
        "checking_quota" => "Checking import quota",
        "billing" => "Settling import quota",
        "submitting_post_processing" => "Submitting post-processing",
        "completed" => "Import complete",
        "failed" => "Failed",
        _ => "Processing",
    };
    getnotic_i18n::tr(key).into()
}

fn import_failure_message(error_code: &str) -> String {
    match error_code {
        "processing_failed" => {
            getnotic_i18n::tr("The server could not process this recording.").into()
        }
        "" => getnotic_i18n::tr("Import failed. Please try again.").into(),
        reason => {
            getnotic_i18n::format("Import failed: {reason}", &[("reason", reason.to_string())])
        }
    }
}

#[cfg(test)]
mod import_failure_tests {
    use super::import_failure_message;

    #[test]
    fn server_processing_failure_has_a_localized_message() {
        assert_eq!(
            import_failure_message("processing_failed"),
            getnotic_i18n::tr("The server could not process this recording.")
        );
    }
}

impl ImportSheet {
    fn render_link(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let sheet = cx.entity();
        let accent = lb.accent_fill;
        let link_disabled =
            self.link_input.read(cx).value().trim().is_empty() || self.link_submitting;
        let rules = [
            "Only one URL at a time;",
            "Only publicly accessible URLs are supported;",
            "Copyright-protected videos aren't supported;",
            "If import fails, contact us via our official WeChat account.",
        ];
        v_flex()
            .h(px(538.))
            .w_full()
            .bg(lb.elevated)
            .px(px(32.))
            .pt(px(28.))
            .pb(px(28.))
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        Button::new("import-link-back")
                            .outline()
                            .small()
                            .icon(ui::violet_icon(Ico::ArrowLeft))
                            .label(getnotic_i18n::tr("Back"))
                            .on_click(move |_, window, cx| {
                                sheet.update(cx, |this, cx| {
                                    this.link_mode = false;
                                    cx.notify();
                                });
                                window.close_dialog(cx);
                                show_import_sheet(sheet.clone(), 458., false, window, cx);
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(16.))
                            .line_height(px(24.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Import video")),
                    ),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(lb.supporting)
                    .child(getnotic_i18n::tr(
                        "Paste a video link. Notic will transcribe, translate, and summarize it.",
                    )),
            )
            .child(
                div()
                    .mt(px(16.))
                    .h(px(240.))
                    .w_full()
                    .rounded(px(8.))
                    .border_2()
                    .border_color(lb.accent_wash)
                    .p(px(1.))
                    .child(
                        div()
                            .h(px(236.))
                            .w_full()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(accent)
                            .bg(lb.group_fill)
                            .child(
                                Textarea::new(&self.link_input)
                                    .appearance(false)
                                    .h(px(234.))
                                    .px(px(16.))
                                    .py(px(14.))
                                    .text_size(px(16.))
                                    .text_color(lb.text),
                            ),
                    ),
            )
            .child(v_flex().mt(px(24.)).children(rules.into_iter().map(|rule| {
                div()
                    .text_size(px(12.))
                    .line_height(px(24.))
                    .text_color(lb.text_secondary)
                    .child(format!("- {}", getnotic_i18n::tr(rule)))
            })))
            .when_some(self.link_error.clone(), |this, error| {
                this.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(lb.attention_text)
                        .child(error),
                )
            })
            .when_some(self.link_status.clone(), |this, status| {
                this.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(lb.text_secondary)
                        .child(status),
                )
            })
            .when(self.link_submitting, |this| {
                this.child(
                    div()
                        .mt(px(8.))
                        .text_size(px(12.))
                        .text_color(lb.text_secondary)
                        .child(getnotic_i18n::tr("Submitting import task…")),
                )
            })
            .child(
                h_flex().mt_auto().w_full().justify_end().child(
                    Button::new("import-link-confirm")
                        .primary()
                        .h(px(36.))
                        .w(px(128.))
                        .rounded(px(6.))
                        .label(getnotic_i18n::tr("Confirm"))
                        .disabled(link_disabled)
                        .on_click(cx.listener(|this, _, window, cx| this.submit_link(window, cx))),
                ),
            )
            .into_any_element()
    }
}

/// Processing status at the trailing edge of a row.
pub(super) fn stage_badge(
    stage: &ProcessingStage,
    meeting_id: uuid::Uuid,
    data: gpui_kit::Entity<AppData>,
    cx: &mut Context<MeetingsPage>,
) -> AnyElement {
    let lb = cx.lb().clone();
    let retry = move |label: &'static str, id: &'static str| {
        let data = data.clone();
        div()
            .id(id)
            .text_size(ty::SECONDARY)
            .text_color(lb.accent_text)
            .cursor_pointer()
            .hover(|s| s.underline())
            .child(label)
            .on_click(move |_, _, cx| {
                data.update(cx, |data, cx| {
                    data.request(
                        crate::state::AppEvent::ProcessMeeting {
                            meeting_id,
                            transcribe: true,
                            summarize: true,
                        },
                        cx,
                    )
                })
            })
    };
    match stage {
        ProcessingStage::Failed(reason) => v_flex()
            .flex_none()
            .items_end()
            .gap(px(2.))
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .text_size(ty::SECONDARY)
                    .text_color(lb.attention_text)
                    .child(ui::icon(Ico::TriangleAlert, px(13.), lb.attention_text))
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr("Failed"))),
            )
            .child(retry(getnotic_i18n::tr("Retry"), "row-retry"))
            .id(("row-failed", meeting_id.as_u128() as u64))
            .tooltip({
                let reason = reason.clone();
                move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
                }
            })
            .into_any_element(),
        ProcessingStage::WaitingForModels { models, .. } => v_flex()
            .flex_none()
            .items_end()
            .gap(px(2.))
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .text_size(ty::SECONDARY)
                    .text_color(lb.text_secondary)
                    .child(ui::icon(Ico::CircleArrowDown, px(13.), lb.text_secondary))
                    .child(crate::ui::text::paragraph(getnotic_i18n::format(
                        "Waiting for {models}",
                        &[("models", super::waiting_model_names(models))],
                    ))),
            )
            .child(retry(
                getnotic_i18n::tr("Download & process"),
                "row-download",
            ))
            .into_any_element(),
        other => h_flex()
            .flex_none()
            .gap(px(5.))
            .items_center()
            .text_size(ty::CAPTION)
            .text_color(lb.text_secondary)
            .child(Spinner::new().xsmall())
            .child(row_stage_label(other))
            .into_any_element(),
    }
}

/// `ProcessingPipeline.Stage.rowLabel`.
fn row_stage_label(stage: &ProcessingStage) -> String {
    match stage {
        ProcessingStage::Queued => getnotic_i18n::tr("Queued").into(),
        ProcessingStage::PreparingModel(name) => {
            let lower = name.to_lowercase();
            if lower.contains("speaker") {
                getnotic_i18n::tr("Preparing speaker model").into()
            } else if lower.contains("think") || lower.contains("summar") {
                getnotic_i18n::tr("Preparing summary model").into()
            } else {
                getnotic_i18n::tr("Preparing speech model").into()
            }
        }
        ProcessingStage::Transcribing => getnotic_i18n::tr("Transcribing").into(),
        ProcessingStage::IdentifyingSpeakers => getnotic_i18n::tr("Identifying speakers").into(),
        ProcessingStage::Summarizing => getnotic_i18n::tr("Summarizing").into(),
        ProcessingStage::WaitingForModels { models, .. } => getnotic_i18n::format(
            "Waiting for {models}",
            &[("models", super::waiting_model_names(models))],
        ),
        ProcessingStage::Failed(_) => getnotic_i18n::tr("Failed").into(),
    }
}
