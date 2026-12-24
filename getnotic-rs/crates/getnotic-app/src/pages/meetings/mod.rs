//! Meetings: the library list beside the meeting workspace
//! (`MeetingListView.swift`, `MeetingWorkspaceView.swift`,
//! `LiveMeetingDetailView.swift`).

mod ask_ai;
mod detail;
mod detail_echo;
pub(crate) mod dialogs;
mod folders;
mod history;
pub(crate) mod list;
mod live;
mod manual_summary;
mod mindmap;
pub mod model;
mod official;
pub(crate) mod pdf;
mod playback;
mod transcript;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use crate::i18n::h_flex;
use getnotic_core::Meeting;
use getnotic_core::settings::ModelSource;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Bounds, ClipboardItem, Context, Entity, FocusHandle,
    IntoElement, ListAlignment, ListOffset, ListState, ParentElement as _, Pixels, Render,
    ScrollAnchor, ScrollHandle, SharedString, Styled as _, Subscription, Task, Window, anchored,
    canvas, deferred, div, point, px,
};
use uuid::Uuid;

use self::model::MeetingDoc;
use crate::pages::Page;
use crate::pages::folders::{FolderPage, FolderView, NoteFolder};
use crate::state::{AppData, AppEvent, MeetingTab, RecordingState};
use crate::theme::{LbThemeExt as _, metric};
use crate::ui::{self, Ico};

fn waiting_model_names(models: &[SharedString]) -> String {
    let mut names = models
        .iter()
        .map(|id| crate::pages::settings::models::model_name(id))
        .collect::<Vec<_>>();
    names.dedup();
    if names.is_empty() {
        getnotic_i18n::tr("selected model").into()
    } else {
        names.join(", ")
    }
}

// EchoMind's detail navigation is five visual modes. Modes without a native
// data model currently reuse the closest existing panel until their data is wired.

fn tab_index(tab: MeetingTab) -> usize {
    match tab {
        MeetingTab::Transcript => 0,
        MeetingTab::ManualNotes => 3,
        MeetingTab::Summary => 4,
        MeetingTab::ClassroomBookmarks => 5,
        MeetingTab::Notes => 6,
    }
}

fn tab_at(index: usize) -> MeetingTab {
    match index {
        0 | 1 | 2 => MeetingTab::Transcript,
        3 => MeetingTab::ManualNotes,
        4 => MeetingTab::Summary,
        5 => MeetingTab::ClassroomBookmarks,
        _ => MeetingTab::Notes,
    }
}

/// One row of the meeting list.
#[derive(Clone)]
pub(crate) enum Entry {
    Header(SharedString),
    Meeting { meeting: Box<Meeting>, live: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum MeetingListKind {
    Local,
    #[default]
    Official,
}

impl MeetingListKind {
    fn notes_label(self) -> &'static str {
        match self {
            Self::Official => "Official notes",
            Self::Local => "Local notes",
        }
    }
}

/// Notes save state shown beside "Your notes".
#[derive(Clone, PartialEq)]
pub(crate) enum NotesStatus {
    Saved,
    Saving,
    Failed(SharedString),
}

pub(crate) struct NotesEditor {
    pub input: Entity<TextareaState>,
    pub meeting: Option<Uuid>,
    pub saved: String,
    pub status: NotesStatus,
    pub save_task: Option<Task<()>>,
    /// Set while the editor's text is replaced programmatically.
    pub loading: bool,
}

pub(crate) struct FindBar {
    pub input: Entity<InputState>,
    /// Opened with Find and kept visible while switching detail tabs.
    pub open: bool,
    pub query: String,
    /// (visible text segment, byte range) of every occurrence in the active tab.
    pub matches: Vec<(usize, std::ops::Range<usize>)>,
    pub current: usize,
}

pub struct MeetingsPage {
    data: Entity<AppData>,
    list_focus: FocusHandle,
    search: Entity<InputState>,
    query: String,
    entries: Vec<Entry>,
    entries_key: Option<(u64, String, Option<Uuid>, bool, usize, u64)>,
    /// Meetings whose transcript or notes match the query (full-text, debounced).
    content_matches: std::collections::HashSet<Uuid>,
    content_generation: u64,
    content_task: Option<Task<()>>,
    list_state: ListState,
    /// The meeting the workspace shows.
    selected: Option<Uuid>,
    model_source: ModelSource,
    pub(crate) list_kind: MeetingListKind,
    /// Every selected meeting, for merging and deleting several at once;
    /// just `selected` unless Ctrl- or Shift-clicked.
    selection: Vec<Uuid>,
    /// Where a Shift-click range starts.
    selection_anchor: Option<Uuid>,
    doc: Option<Rc<MeetingDoc>>,
    doc_loading: bool,
    load_generation: u64,
    loaded_revision: u64,
    /// The server copy of an official meeting (transcript, summary, mind map).
    official: official::Official,
    /// 手动总结: the template picker for an official meeting.
    manual: manual_summary::Manual,
    tab: MeetingTab,
    /// The detail tab last picked (转录, 翻译 and 转录和翻译 share `tab`).
    tab_ix: usize,
    /// Transcript moment to highlight and reveal (evidence, find).
    focus_at: Option<f64>,
    pending_reveal: bool,
    transcript_state: ListState,
    find: FindBar,
    detail_scroll: ScrollHandle,
    detail_title_visible: bool,
    find_anchors: Rc<std::cell::RefCell<Vec<Option<ScrollAnchor>>>>,
    notes: NotesEditor,
    live_notes: NotesEditor,
    /// The live transcript list: follows new lines until the user scrolls up.
    live_scroll: gpui_kit::ScrollHandle,
    live_follow: bool,
    live_seen_lines: usize,
    hover: Option<f32>,
    playhead: f32,
    speed: f32,
    player: Option<std::sync::Arc<getnotic_audio::Player>>,
    player_loading: bool,
    playing: bool,
    poll: Option<Task<()>>,
    page_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    tick: Option<Task<()>>,
    /// The meeting list page, starting at 1.
    history_page: usize,
    folder_page: usize,
    /// Official meetings returned by the API, projected into the existing
    /// detail model so transcript and summary data can load remotely.
    remote_meetings: Option<Vec<Meeting>>,
    remote_meetings_loading: bool,
    remote_meetings_error: Option<String>,
    folders: Option<Vec<NoteFolder>>,
    folders_loading: bool,
    folder_view: FolderView,
    ask_ai: ask_ai::Panel,
    _subscriptions: Vec<Subscription>,
}

impl MeetingsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let model_source = data.read(cx).settings.model_source;
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search my notes\u{2026}"))
        });
        let find_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(crate::i18n::placeholder(
                "Search current tab",
                window,
                cx,
            ))
        });
        let notes_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(18)
                .placeholder(crate::i18n::placeholder(
                    "Add context, reminders, or your own wording. Notes save automatically.",
                    window,
                    cx,
                ))
        });
        let live_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(12)
                .placeholder(crate::i18n::placeholder("Meeting notes", window, cx))
        });

        let mut subscriptions = vec![
            cx.observe_in(&data, window, |this, _, window, cx| {
                this.on_data_changed(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&search, window, |this, input, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.query = input.read(cx).value().trim().to_string();
                    this.history_page = 1;
                    this.search_content(cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &find_input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => {
                        this.find.query = input.read(cx).value().to_string();
                        this.update_find_matches();
                        this.move_find(0, window, cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        this.move_find(if *shift { -1 } else { 1 }, window, cx)
                    }
                    _ => {}
                },
            ),
        ];
        subscriptions.push(cx.subscribe_in(
            &notes_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.schedule_notes_save(false, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &live_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.schedule_notes_save(true, cx);
                }
            },
        ));

        let mut this = Self {
            data,
            list_focus: cx.focus_handle(),
            search,
            query: String::new(),
            entries: Vec::new(),
            entries_key: None,
            content_matches: Default::default(),
            content_generation: 0,
            content_task: None,
            list_state: ListState::new(0, ListAlignment::Top, px(400.)),
            selected: None,
            model_source,
            list_kind: MeetingListKind::Official,
            selection: Vec::new(),
            selection_anchor: None,
            doc: None,
            doc_loading: false,
            load_generation: 0,
            loaded_revision: 0,
            official: Default::default(),
            manual: Default::default(),
            tab: MeetingTab::Summary,
            tab_ix: tab_index(MeetingTab::Summary),
            focus_at: None,
            pending_reveal: false,
            transcript_state: ListState::new(0, ListAlignment::Top, px(600.)),
            detail_scroll: ScrollHandle::new(),
            detail_title_visible: true,
            find: FindBar {
                input: find_input,
                open: false,
                query: String::new(),
                matches: Vec::new(),
                current: 0,
            },
            find_anchors: Rc::default(),
            notes: NotesEditor {
                input: notes_input,
                meeting: None,
                saved: String::new(),
                status: NotesStatus::Saved,
                save_task: None,
                loading: false,
            },
            live_notes: NotesEditor {
                input: live_input,
                meeting: None,
                saved: String::new(),
                status: NotesStatus::Saved,
                save_task: None,
                loading: false,
            },
            live_scroll: gpui_kit::ScrollHandle::new(),
            live_follow: true,
            live_seen_lines: 0,
            hover: None,
            playhead: 0.,
            speed: 1.,
            player: None,
            player_loading: false,
            playing: false,
            poll: None,
            page_bounds: Rc::new(Cell::new(None)),
            tick: None,
            history_page: 1,
            folder_page: 1,
            remote_meetings: None,
            remote_meetings_loading: false,
            remote_meetings_error: None,
            folders: None,
            folders_loading: false,
            folder_view: FolderView::Notes,
            ask_ai: ask_ai::Panel::new(window, cx),
            _subscriptions: subscriptions,
        };
        this.on_data_changed(window, cx);
        this
    }

    pub(crate) fn set_list_kind(&mut self, kind: MeetingListKind, cx: &mut Context<Self>) {
        if self.list_kind == kind {
            return;
        }
        self.flush_notes(cx);
        self.stop_playback();
        self.selected = None;
        self.selection.clear();
        self.doc = None;
        self.history_page = 1;
        self.folder_page = 1;
        self.remote_meetings_error = None;
        self.folders = None;
        self.folders_loading = false;
        self.folder_view = FolderView::Notes;
        self.list_kind = kind;
        cx.notify();
    }

    // ------------------------------------------------------------ data flow

    /// Applies navigation requests and reloads after library changes.
    fn on_data_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model_source = self.data.read(cx).settings.model_source;
        if model_source != self.model_source {
            self.flush_notes(cx);
            self.stop_playback();
            self.selected = None;
            self.selection.clear();
            self.selection_anchor = None;
            self.doc = None;
            self.doc_loading = false;
            self.load_generation += 1;
            self.official = Default::default();
            self.model_source = model_source;
            self.history_page = 1;
            cx.notify();
        }
        let show_list = self.data.update(cx, |data, _| {
            std::mem::take(&mut data.meeting_list_requested)
        });
        if show_list && self.selected.is_some() {
            self.flush_notes(cx);
            self.stop_playback();
            self.selected = None;
            self.selection.clear();
            self.doc = None;
            cx.notify();
        }
        let focus = self.data.update(cx, |data, _| data.meeting_focus.take());
        if let Some(focus) = focus {
            self.tab = focus.tab;
            self.focus_at = focus.at;
            self.pending_reveal = focus.at.is_some();
            self.selection = vec![focus.meeting_id];
            self.selection_anchor = Some(focus.meeting_id);
            if self.selected != Some(focus.meeting_id) {
                self.selected = Some(focus.meeting_id);
                self.detail_title_visible = true;
                self.doc_loading = true;
                self.load_doc(window, cx);
            } else {
                // The meeting is already open (a citation from Ask about the
                // meeting shown before): no load follows to reveal the moment.
                self.reveal_focus();
            }
            if focus.tab == MeetingTab::Transcript && focus.at.is_some() {
                self.find.open = false;
            }
            self.update_find_matches();
            cx.notify();
        }
        if self.playing && self.data.read(cx).section != crate::state::Section::Meetings {
            self.pause_playback();
        }
        let revision = self.data.read(cx).revision;
        if revision != self.loaded_revision {
            self.loaded_revision = revision;
            self.ensure_selection(window, cx);
            self.load_doc(window, cx);
        }
    }

    /// Selects the newest meeting when nothing (or a deleted meeting) is selected.
    fn ensure_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        if !data.meetings_loaded {
            return;
        }
        let live = data.recording.meeting().map(|m| m.id);
        self.selection.retain(|id| {
            data.meeting(*id).is_some()
                || Some(*id) == live
                || (self.list_kind == MeetingListKind::Official
                    && self
                        .remote_meetings
                        .as_ref()
                        .is_some_and(|meetings| meetings.iter().any(|meeting| meeting.id == *id)))
        });
        let exists = self.selected.is_some_and(|id| {
            data.meeting(id).is_some()
                || Some(id) == live
                || (self.list_kind == MeetingListKind::Official
                    && self
                        .remote_meetings
                        .as_ref()
                        .is_some_and(|meetings| meetings.iter().any(|meeting| meeting.id == id)))
        });
        if !exists && self.selected.is_some() {
            // EchoMind opens on the meeting list; a deleted meeting returns there.
            self.selected = None;
            self.selection = self.selected.into_iter().collect();
            self.selection_anchor = self.selected;
            self.doc = None;
            self.doc_loading = self.selected.is_some();
            self.load_doc(window, cx);
        }
    }

    pub(crate) fn selected_meeting_id(&self) -> Option<Uuid> {
        self.doc.as_ref().map(|doc| doc.meeting.id)
    }

    fn selected_meeting(&self, cx: &App) -> Option<Meeting> {
        let id = self.selected?;
        let data = self.data.read(cx);
        data.recording
            .meeting()
            .filter(|m| m.id == id)
            .cloned()
            .or_else(|| {
                self.remote_meetings
                    .as_ref()?
                    .iter()
                    .find(|meeting| meeting.id == id)
                    .cloned()
            })
            .or_else(|| data.meeting(id).cloned())
    }

    fn is_live_selected(&self, cx: &App) -> bool {
        let data = self.data.read(cx);
        matches!(&data.recording, RecordingState::Recording { meeting, .. } if Some(meeting.id) == self.selected)
    }

    pub(crate) fn select(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        self.data.update(cx, |data, _| {
            data.auto_summary_expected_meeting = None;
        });
        self.set_tab(MeetingTab::Transcript, cx);
        if self.selection != [id] {
            self.selection = vec![id];
            cx.notify();
        }
        self.selection_anchor = Some(id);
        self.show(id, window, cx);
    }

    /// A row click: Ctrl (Cmd on macOS) adds or removes one meeting, Shift
    /// selects the rows from the last plain click, anything else selects one.
    pub(crate) fn click_row(
        &mut self,
        id: Uuid,
        modifiers: gpui_kit::Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let live = self.data.read(cx).recording.meeting().map(|m| m.id);
        if Some(id) == live || !(modifiers.control || modifiers.platform || modifiers.shift) {
            self.select(id, window, cx);
            return;
        }
        if modifiers.shift {
            let ids = self.meeting_ids();
            let anchor = self.selection_anchor.unwrap_or(id);
            let (Some(from), Some(to)) = (
                ids.iter().position(|m| *m == anchor),
                ids.iter().position(|m| *m == id),
            ) else {
                self.select(id, window, cx);
                return;
            };
            let (from, to) = (from.min(to), from.max(to));
            self.selection = ids[from..=to]
                .iter()
                .copied()
                .filter(|m| Some(*m) != live)
                .collect();
        } else if let Some(at) = self.selection.iter().position(|m| *m == id) {
            if self.selection.len() == 1 {
                return;
            }
            self.selection.remove(at);
            if self.selected == Some(id)
                && let Some(last) = self.selection.last().copied()
            {
                self.show(last, window, cx);
            }
            cx.notify();
            return;
        } else {
            self.selection.retain(|m| Some(*m) != live);
            self.selection.push(id);
            self.selection_anchor = Some(id);
        }
        self.show(id, window, cx);
        cx.notify();
    }

    /// The selected meetings that exist, in list order.
    pub(crate) fn selected_meetings(&self, cx: &App) -> Vec<Meeting> {
        if self.list_kind == MeetingListKind::Official {
            return Vec::new();
        }
        let data = self.data.read(cx);
        data.meetings
            .iter()
            .filter(|m| self.selection.contains(&m.id))
            .cloned()
            .collect()
    }

    /// Shows one meeting in the workspace without changing the selection.
    fn show(&mut self, id: Uuid, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected == Some(id) {
            return;
        }
        self.flush_notes(cx);
        self.stop_playback();
        self.selected = Some(id);
        self.data
            .update(cx, |data, _| data.track_meeting(id, self.tab));
        self.detail_title_visible = true;
        self.focus_at = None;
        self.playhead = 0.;
        self.hover = None;
        self.doc_loading = true;
        self.load_doc(window, cx);
        cx.notify();
    }

    fn load_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(meeting) = self.selected_meeting(cx) else {
            self.doc = None;
            self.doc_loading = false;
            return;
        };
        let library = self.data.read(cx).library.clone();
        self.load_generation += 1;
        let generation = self.load_generation;
        cx.spawn_in(window, async move |this, cx| {
            let doc = cx
                .background_spawn(async move { model::load(&library, meeting) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.load_generation != generation {
                    return;
                }
                let switched = this.doc.as_ref().map(|d| d.meeting.id) != Some(doc.meeting.id);
                // A recording that just ended has new audio: a player opened
                // while it was still being written knows only its first part.
                let audio_changed = this.doc.as_ref().is_some_and(|d| {
                    d.meeting.ended_at != doc.meeting.ended_at || d.has_audio != doc.has_audio
                });
                let doc = Rc::new(doc);
                if switched || this.transcript_state.item_count() != doc.rows.len() + 1 {
                    this.transcript_state.reset(doc.rows.len() + 1);
                }
                this.doc = Some(doc);
                this.doc_loading = false;
                if switched {
                    this.ask_ai.close();
                    this.official.selected_bookmarks.clear();
                    this.load_notes_editor(window, cx);
                }
                if switched || audio_changed {
                    this.open_player(cx);
                }
                this.update_find_matches();
                this.reveal_focus();
                this.load_official(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Scrolls the transcript to the focused moment once its rows exist.
    fn reveal_focus(&mut self) {
        if !self.pending_reveal || self.tab != MeetingTab::Transcript {
            return;
        }
        let Some(doc) = self.doc.as_ref() else { return };
        if let Some(row) = self.focus_at.and_then(|at| doc.row_at(at)) {
            // Item 0 is the header, so row r is item r + 1. Rows the list has
            // not drawn yet (the transcript tab was not open) have no height,
            // and revealing them would not move: put the row before it at
            // the top instead.
            if self.transcript_state.bounds_for_item(row + 1).is_some() {
                self.transcript_state.scroll_to_reveal_item(row + 1);
            } else {
                self.transcript_state.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
            }
            self.pending_reveal = false;
        }
    }

    pub(crate) fn set_tab(&mut self, tab: MeetingTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            self.update_find_matches();
            cx.notify();
            return;
        }
        if self.tab == MeetingTab::Transcript && tab != MeetingTab::Transcript && !self.find.open {
            self.find.matches.clear();
        }
        self.tab = tab;
        if let Some(id) = self.selected {
            self.data.update(cx, |data, _| data.track_meeting(id, tab));
        }
        self.update_find_matches();
        self.reveal_focus();
        cx.notify();
    }

    /// Full-text matches for the list filter, 160 ms after typing stops.
    fn search_content(&mut self, cx: &mut Context<Self>) {
        let query = self.query.clone();
        if query.is_empty() {
            self.content_matches.clear();
            self.content_generation += 1;
            self.content_task = None;
            return;
        }
        let library = self.data.read(cx).library.clone();
        self.content_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let ids = cx
                .background_spawn(async move {
                    library.matching_meeting_ids(&query).unwrap_or_default()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.content_matches = ids.into_iter().collect();
                this.content_generation += 1;
                cx.notify();
            });
        }));
    }

    // ---------------------------------------------------------------- notes

    fn load_notes_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.clone() else { return };
        let live = self.is_live_selected(cx);
        let editor = if live {
            &mut self.live_notes
        } else {
            &mut self.notes
        };
        if editor.meeting == Some(doc.meeting.id) {
            return;
        }
        editor.meeting = Some(doc.meeting.id);
        editor.saved = doc.notes.clone();
        editor.status = NotesStatus::Saved;
        editor.save_task = None;
        editor.loading = true;
        let text = doc.notes.clone();
        editor
            .input
            .update(cx, |input, cx| input.set_value(text, window, cx));
        let editor = if live {
            &mut self.live_notes
        } else {
            &mut self.notes
        };
        editor.loading = false;
    }

    fn schedule_notes_save(&mut self, live: bool, cx: &mut Context<Self>) {
        let editor = if live {
            &mut self.live_notes
        } else {
            &mut self.notes
        };
        if editor.loading {
            return;
        }
        let text = editor.input.read(cx).value().to_string();
        if text == editor.saved {
            editor.status = NotesStatus::Saved;
            editor.save_task = None;
            cx.notify();
            return;
        }
        editor.status = NotesStatus::Saving;
        let delay = if live { 600 } else { 400 };
        editor.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let _ = this.update(cx, |this, cx| this.save_notes(live, cx));
        }));
        cx.notify();
    }

    fn save_notes(&mut self, live: bool, cx: &mut Context<Self>) {
        let editor = if live {
            &mut self.live_notes
        } else {
            &mut self.notes
        };
        let Some(meeting_id) = editor.meeting else {
            return;
        };
        let text = editor.input.read(cx).value().to_string();
        let data = self.data.read(cx);
        let meeting = data
            .recording
            .meeting()
            .filter(|m| m.id == meeting_id)
            .cloned()
            .or_else(|| data.meeting(meeting_id).cloned());
        let Some(meeting) = meeting else { return };
        let library = data.library.clone();
        let editor = if live {
            &mut self.live_notes
        } else {
            &mut self.notes
        };
        editor.save_task = Some(cx.spawn(async move |this, cx| {
            let saved_text = text.clone();
            let result = cx
                .background_spawn(async move { library.save_notes(&meeting, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let editor = if live {
                    &mut this.live_notes
                } else {
                    &mut this.notes
                };
                match result {
                    Ok(()) => {
                        editor.saved = saved_text;
                        editor.status = NotesStatus::Saved;
                    }
                    Err(err) => editor.status = NotesStatus::Failed(format!("{err:#}").into()),
                }
                cx.notify();
            });
        }));
    }

    /// Saves pending notes right away (before switching meetings).
    fn flush_notes(&mut self, cx: &mut Context<Self>) {
        for live in [false, true] {
            let editor = if live { &self.live_notes } else { &self.notes };
            if editor.status == NotesStatus::Saving {
                self.save_notes(live, cx);
            }
        }
    }

    // ----------------------------------------------------------------- find

    pub(crate) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown_tab() > 4 {
            return;
        }
        self.find.open = true;
        self.find
            .input
            .update(cx, |input, cx| input.focus(window, cx));
        self.update_find_matches();
        self.move_find(0, window, cx);
        cx.notify();
    }

    pub(crate) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find.open = false;
        self.find.query.clear();
        self.find.matches.clear();
        self.find
            .input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn update_find_matches(&mut self) {
        let needle = self.find.query.trim();
        self.find.matches.clear();
        self.find.current = 0;
        if !needle.is_empty() {
            for (segment_ix, text) in self.selected_search_segments().iter().enumerate() {
                self.find.matches.extend(
                    find_occurrences(text, self.find.query.trim())
                        .into_iter()
                        .map(|range| (segment_ix, range)),
                );
            }
        }
    }

    pub(super) fn highlighted_find_text(
        &self,
        text: &str,
        segment: usize,
        cx: &App,
    ) -> gpui_kit::StyledText {
        use gpui_kit::{FontWeight, HighlightStyle, StyledText};

        let palette = cx.lb();
        let highlights = self
            .find
            .matches
            .iter()
            .enumerate()
            .filter_map(|(index, (at, range))| {
                (*at == segment).then(|| {
                    let active = index == self.find.current;
                    (
                        range.clone(),
                        HighlightStyle {
                            background_color: Some(if active {
                                palette.accent_fill.opacity(0.28)
                            } else {
                                palette.accent_wash
                            }),
                            font_weight: Some(FontWeight::SEMIBOLD),
                            ..Default::default()
                        },
                    )
                })
            });
        StyledText::new(text.to_string()).with_highlights(highlights)
    }

    pub(super) fn find_anchor(&self, segment: usize) -> Option<ScrollAnchor> {
        let mut anchors = self.find_anchors.borrow_mut();
        anchors.resize_with(segment + 1, || None);
        if anchors[segment].is_none() {
            anchors[segment] = Some(ScrollAnchor::for_handle(self.detail_scroll.clone()));
        }
        anchors[segment].clone()
    }

    pub(crate) fn move_find(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.find.matches.len();
        if count == 0 {
            return;
        }
        if by != 0 {
            self.find.current =
                (self.find.current as isize + by).rem_euclid(count as isize) as usize;
        }
        if let Some((segment, _)) = self.find.matches.get(self.find.current)
            && let Some(Some(anchor)) = self.find_anchors.borrow().get(*segment)
        {
            anchor.scroll_to(window, cx);
        }
        if by != 0 {
            cx.notify();
        }
    }

    pub(crate) fn process(&mut self, transcribe: bool, summarize: bool, cx: &mut Context<Self>) {
        let Some(meeting_id) = self.selected else {
            return;
        };
        self.data.update(cx, |data, cx| {
            data.request(
                AppEvent::ProcessMeeting {
                    meeting_id,
                    transcribe,
                    summarize,
                },
                cx,
            )
        });
    }

    fn ask_meeting(&mut self, single: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let bookmarks = self.official.ask_bookmarks(single);
        if (single.is_some() || !self.official.selected_bookmarks.is_empty())
            && bookmarks.is_empty()
        {
            return;
        }
        if let Some(meeting_id) = doc.meeting.getnotic_meeting_id() {
            self.ask_ai.open_for(meeting_id, bookmarks, window, cx);
        } else if doc.meeting.server_meeting_id.is_none() && doc.has_transcript() {
            let scope = crate::state::AskScope::LocalMeeting(doc.meeting.id);
            let title = doc.meeting.title.clone();
            self.data.update(cx, |_, cx| {
                cx.emit(AppEvent::OpenScopedAsk(scope, title, bookmarks))
            });
        } else {
            return;
        }
        self.official.selected_bookmarks.clear();
        cx.notify();
    }

    fn copy_text(&self, text: String, message: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let message = message.to_string();
        self.data
            .update(cx, |data, cx| data.show_message(message, cx));
    }

    fn share_meeting(&self, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.clone() else { return };
        let Some(id) = doc.meeting.getnotic_meeting_id() else {
            self.data.update(cx, |data, cx| {
                data.show_message(getnotic_i18n::tr("This meeting cannot be shared."), cx)
            });
            return;
        };
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            self.data.update(cx, |data, cx| {
                data.show_message(getnotic_i18n::tr("Sign in to share this meeting."), cx)
            });
            return;
        };
        let base = getnotic_core::config::Config::global().base_url();
        let data = self.data.clone();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move {
                    let api = getnotic_ai::getnotic_api::GetNoticApi::new(base.clone(), token);
                    let share_token = api.create_share_token(&id)?;
                    Ok::<String, anyhow::Error>(format!(
                        "{}/share/meeting/{id}?st={share_token}",
                        base.trim_end_matches('/')
                    ))
                })
                .await;
            let _ = data.update(cx, |data, cx| match result {
                Ok(url) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url));
                    data.show_message(getnotic_i18n::tr("Share link copied."), cx);
                }
                Err(err) => data.show_message(
                    getnotic_i18n::format(
                        "Could not create share link: {err}",
                        &[("err", err.to_string())],
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn export_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.clone() else { return };
        let Some((_, content)) = self.selected_tab_content() else {
            return;
        };
        let markdown = format!("# {}\n\n{}", doc.meeting.display_title(), content);
        let suffix = match self.shown_tab() {
            0 => "transcript",
            1 => "translation",
            2 => "transcript-and-translation",
            3 => "manual-notes",
            _ => "summary",
        };
        let name = format!(
            "{}-{suffix}.md",
            getnotic_core::ids::slugify(&doc.meeting.display_title()),
        );
        let directory = directories_home();
        let receiver = cx.prompt_for_new_path(&directory, Some(&name));
        let data = self.data.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = cx
                .background_spawn(async move { std::fs::write(&path, markdown) })
                .await;
            data.update(cx, |data, cx| match result {
                Ok(()) => data.show_message(getnotic_i18n::tr("Exported as Markdown."), cx),
                Err(err) => data.show_error(
                    getnotic_i18n::format(
                        "Markdown export failed: {err}",
                        &[("err", format!("{}", err))],
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn export_pdf(&mut self, mindmap: bool, cx: &mut Context<Self>) {
        let Some(doc) = self.doc.clone() else { return };
        let title = doc.meeting.display_title();
        let (default_name, result) = if mindmap {
            let root = match &self.official.mindmap {
                official::Load::Ready(root) => root.clone(),
                _ => return,
            };
            let task_title = title.clone();
            (
                format!("{}-mindmap.pdf", getnotic_core::ids::slugify(&title)),
                cx.background_spawn(async move { pdf::mindmap_pdf(&task_title, &root) }),
            )
        } else {
            let summary = match &self.official.summary {
                official::Load::Ready(summary) => summary.clone(),
                official::Load::Off => match doc.summary.clone() {
                    Some(summary) => summary,
                    None => return,
                },
                _ => return,
            };
            let task_title = title.clone();
            (
                format!("{}-summary.pdf", getnotic_core::ids::slugify(&title)),
                cx.background_spawn(async move { pdf::summary_pdf(&task_title, &summary) }),
            )
        };
        let directory = directories_home();
        let receiver = cx.prompt_for_new_path(&directory, Some(&default_name));
        let data = self.data.clone();
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = result
                .await
                .and_then(|pdf| std::fs::write(&path, pdf).map_err(Into::into));
            data.update(cx, |data, cx| match result {
                Ok(()) => data.show_message(getnotic_i18n::tr("PDF exported."), cx),
                Err(err) => data.show_error(
                    getnotic_i18n::format("PDF export failed: {err}", &[("err", err.to_string())]),
                    cx,
                ),
            });
        })
        .detach();
    }

    // ------------------------------------------------------------- live tick

    /// Re-renders the live view five times a second for the timer and meters.
    fn sync_tick(&mut self, live_visible: bool, cx: &mut Context<Self>) {
        if live_visible && self.tick.is_none() {
            self.tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        } else if !live_visible {
            self.tick = None;
        }
    }

    // --------------------------------------------------------------- render

    /// Where the tab switcher sits: centered over the page, but clear of the
    /// toolbar items and window controls on the right. Returns x, segment width.
    fn tabs_geometry(&self) -> Option<(Pixels, Pixels)> {
        let page = self.page_bounds.get()?;
        let width = page.size.width;
        let tabs = if self.official.bookmark_meeting.is_some() {
            px(660.)
        } else {
            crate::ui::echo::DETAIL_TABS_WIDTH
        };
        let x = (page.origin.x + width / 2. - tabs / 2.)
            .min(page.origin.x + width - px(300.) - tabs)
            .max(page.origin.x + px(200.));
        Some((x, tabs))
    }

    /// The highlighted detail tab: the one last picked, unless navigation
    /// (for example, a citation) has moved to another tab since.
    fn shown_tab(&self) -> usize {
        let index = if tab_at(self.tab_ix) == self.tab {
            self.tab_ix
        } else {
            tab_index(self.tab)
        };
        index.min(
            crate::ui::echo::detail_tabs(self.official.meeting.is_some())
                .len()
                .saturating_sub(1),
        )
    }

    fn toolbar_tabs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::ui::echo;
        let page = self.page_bounds.get()?;
        let (x, _) = self.tabs_geometry()?;
        let y = page.origin.y - metric::TOOLBAR_HEIGHT
            + (metric::TOOLBAR_HEIGHT - echo::SEGMENTED_HEIGHT) / 2.;
        let on_select = cx.listener(|this, ix: &usize, _, cx| {
            this.tab_ix = *ix;
            this.set_tab(tab_at(*ix), cx);
            cx.notify();
        });
        let tabs = echo::segmented(
            "meeting-tabs",
            &echo::detail_tabs(self.official.meeting.is_some()),
            self.shown_tab(),
            Some(2),
            move |ix, window, cx| on_select(&ix, window, cx),
            cx,
        );
        Some(deferred(anchored().position(point(x, y)).child(tabs)).into_any_element())
    }
}

fn find_occurrences(text: &str, needle: &str) -> Vec<std::ops::Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let mut folded = String::new();
    let mut source_starts = Vec::new();
    let mut source_ends = Vec::new();
    for (start, ch) in text.char_indices() {
        let end = start + ch.len_utf8();
        for folded_ch in ch.to_lowercase() {
            folded.push(folded_ch);
            for _ in 0..folded_ch.len_utf8() {
                source_starts.push(start);
                source_ends.push(end);
            }
        }
    }
    let needle = needle.to_lowercase();
    let mut matches = Vec::new();
    let mut from = 0;
    while let Some(found) = folded[from..].find(&needle) {
        let start = from + found;
        let end = start + needle.len();
        matches.push(source_starts[start]..source_ends[end - 1]);
        from = end;
    }
    matches
}

#[cfg(test)]
mod find_tests {
    use super::find_occurrences;

    #[test]
    fn maps_case_insensitive_matches_to_original_utf8_ranges() {
        assert_eq!(
            find_occurrences("Meeting 会议 meeting", "MEETING"),
            [0..7, 15..22]
        );
        assert_eq!(find_occurrences("你好，会议记录", "会议"), [9..15]);
        assert_eq!(find_occurrences("İstanbul", "i"), [0..2]);
    }
}

/// A toolbar menu symbol with a small chevron, like macOS menu buttons.
fn menu_glyph(icon: Ico, chevron: bool, cx: &App) -> impl IntoElement {
    use crate::theme::LbThemeExt as _;
    let color = cx.lb().text;
    h_flex()
        .gap(px(3.))
        .items_center()
        .child(ui::icon(icon, px(16.), color))
        .when(chevron, |this| {
            this.child(ui::icon(Ico::ChevronDown, px(11.), color.opacity(0.7)))
        })
}

pub(super) fn directories_home() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

impl Page for MeetingsPage {
    fn title(&self, cx: &App) -> SharedString {
        let Some(meeting) = self.selected_meeting(cx) else {
            return getnotic_i18n::tr(self.list_kind.notes_label()).into();
        };
        meeting.display_title().into()
    }

    fn leading(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.selected.is_none() {
            return Some(self.folder_heading(self.list_kind.notes_label(), cx));
        }
        let data = self.data.clone();
        Some(
            super::back_button("meeting-back", cx.lb().text)
                .on_click(move |_, _, cx| {
                    data.update(cx, |data, cx| data.return_from_meeting(cx));
                })
                .into_any_element(),
        )
    }

    fn toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.selected.is_none() {
            return Some(self.history_toolbar(window, cx));
        }
        if self.is_live_selected(cx) {
            let data = self.data.clone();
            let red = crate::theme::LbThemeExt::lb(&**cx).recording_text;
            return Some(
                ui::controls::bordered_icon(
                    "live-stop",
                    Ico::CircleStop,
                    getnotic_i18n::tr("Stop Recording"),
                )
                .h(metric::CONTROL_HEIGHT)
                .text_color(red)
                .on_click(move |_, _, cx| data.update(cx, |data, cx| data.stop_recording(cx)))
                .into_any_element(),
            );
        }
        let compact = self
            .page_bounds
            .get()
            .is_some_and(|b| b.size.width < px(900.));
        let busy = self
            .doc
            .as_ref()
            .is_some_and(|d| self.data.read(cx).is_processing(d.meeting.id));
        let is_merged = self
            .doc
            .as_ref()
            .is_some_and(|d| d.meeting.is_merged_meeting());
        let official_meeting = self.official.meeting.is_some();
        let can_ask_ai =
            official_meeting || self.doc.as_ref().is_some_and(|doc| doc.has_transcript());
        let summary_label = self.summary_menu_label();
        let summary_enabled = self.can_open_summary_dialog();
        let searchable_tab = self.shown_tab() <= 4;
        let has_exportable_tab = self.shown_tab() <= 4 && self.selected_tab_content().is_some();
        let summary_pdf_enabled = self.shown_tab() == 4
            && (matches!(self.official.summary, official::Load::Ready(_))
                || (matches!(self.official.summary, official::Load::Off)
                    && self.doc.as_ref().is_some_and(|doc| {
                        doc.summary.as_ref().is_some_and(|s| !s.trim().is_empty())
                    })));
        let mindmap_pdf_enabled =
            self.shown_tab() == 6 && matches!(self.official.mindmap, official::Load::Ready(_));
        let page = cx.entity().downgrade();
        let export_page = page.clone();
        let pdf_page = page.clone();
        let more_page = page;
        let toolbar = h_flex()
            .gap_1()
            .items_center()
            .children(self.toolbar_tabs(cx))
            .child(
                Button::new("meeting-more")
                    .ghost()
                    .h(metric::CONTROL_HEIGHT)
                    .child(menu_glyph(Ico::Ellipsis, !compact, cx))
                    .tooltip(getnotic_i18n::tr("More meeting actions"))
                    .dropdown_menu(move |menu, _, _| {
                        let p = more_page.clone();
                        let item = |label: &'static str,
                                    f: fn(
                            &mut MeetingsPage,
                            &mut Window,
                            &mut Context<MeetingsPage>,
                        )| {
                            let p = p.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let _ = p.update(cx, |this, cx| f(this, window, cx));
                            })
                        };
                        let (e2, e3, e4, e5) = (
                            export_page.clone(),
                            export_page.clone(),
                            pdf_page.clone(),
                            pdf_page.clone(),
                        );
                        let summary_page = p.clone();
                        let menu = menu
                            .when(official_meeting && summary_enabled, |menu| {
                                menu.item(PopupMenuItem::new(summary_label).on_click(
                                    move |_, window, cx| {
                                        let _ = summary_page.update(cx, |this, cx| {
                                            this.open_summary_dialog(window, cx)
                                        });
                                    },
                                ))
                                .separator()
                            })
                            .when(can_ask_ai, |menu| {
                                menu.item(item(getnotic_i18n::tr("Ask AI"), |this, window, cx| {
                                    this.ask_meeting(None, window, cx)
                                }))
                            })
                            .when(searchable_tab, |menu| {
                                menu.item(item(
                                    getnotic_i18n::tr("Find on this meeting page (Ctrl+F)"),
                                    |this, window, cx| this.open_find(window, cx),
                                ))
                            })
                            .when(has_exportable_tab, |menu| {
                                menu.separator()
                                    .item(
                                        PopupMenuItem::new(getnotic_i18n::tr("Copy as Text"))
                                            .on_click(move |_, _, cx| {
                                                let _ = e3.update(cx, |this, cx| {
                                                    if let Some((text, _)) =
                                                        this.selected_tab_content()
                                                    {
                                                        this.copy_text(
                                                            text,
                                                            getnotic_i18n::tr("Copied."),
                                                            cx,
                                                        );
                                                    }
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(getnotic_i18n::tr(
                                            "Export as Markdown…",
                                        ))
                                        .on_click(
                                            move |_, _, cx| {
                                                let _ = e2.update(cx, |this, cx| {
                                                    this.export_markdown(cx)
                                                });
                                            },
                                        ),
                                    )
                                    .separator()
                            });
                        let menu = menu.when(summary_pdf_enabled, |menu| {
                            menu.item(
                                PopupMenuItem::new(getnotic_i18n::tr("Export summary as PDF…"))
                                    .on_click(move |_, _, cx| {
                                        let _ =
                                            e4.update(cx, |this, cx| this.export_pdf(false, cx));
                                    }),
                            )
                        });
                        let menu = menu.when(mindmap_pdf_enabled, |menu| {
                            menu.item(
                                PopupMenuItem::new(getnotic_i18n::tr("Export mind map as PDF…"))
                                    .on_click(move |_, _, cx| {
                                        let _ = e5.update(cx, |this, cx| this.export_pdf(true, cx));
                                    }),
                            )
                        });
                        let undo = p.clone();
                        let menu = menu.when(is_merged && !busy, |menu| {
                            menu.item(
                                PopupMenuItem::new(getnotic_i18n::tr("Undo merge…")).on_click(
                                    move |_, window, cx| {
                                        let _ = undo.update(cx, |this, cx| {
                                            if let Some(doc) = this.doc.clone() {
                                                dialogs::confirm_undo_merge(
                                                    this.data.clone(),
                                                    &doc.meeting,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        });
                                    },
                                ),
                            )
                        });
                        let menu = menu.when(!official_meeting, |menu| {
                            menu.item(item(
                                getnotic_i18n::tr("Retranscribe"),
                                |this, window, cx| {
                                    if let Some(meeting_id) = this.selected {
                                        dialogs::TranscriptionProgress::open(
                                            this.data.clone(),
                                            meeting_id,
                                            window,
                                            cx,
                                        );
                                    }
                                },
                            ))
                            .item(item(getnotic_i18n::tr("Resummarize"), |this, _, cx| {
                                this.process(false, true, cx)
                            }))
                            .separator()
                        });
                        menu.item(item(getnotic_i18n::tr("Show in Folder"), |this, _, cx| {
                            if let Some(doc) = this.doc.as_ref() {
                                cx.reveal_path(&doc.folder);
                            }
                        }))
                        .separator()
                        .item({
                            let delete_page = more_page.clone();
                            PopupMenuItem::new(getnotic_i18n::tr("Delete…")).on_click(
                                move |_, window, cx| {
                                    let _ = delete_page.update(cx, |this, cx| {
                                        if let Some(doc) = this.doc.clone() {
                                            if official_meeting {
                                                history::open_delete(
                                                    cx.entity(),
                                                    this.data.clone(),
                                                    &doc.meeting,
                                                    window,
                                                    cx,
                                                );
                                            } else {
                                                dialogs::confirm_delete(
                                                    this.data.clone(),
                                                    vec![doc.meeting.id],
                                                    window,
                                                    cx,
                                                );
                                            }
                                        }
                                    });
                                },
                            )
                        })
                        .when(official_meeting, |menu| {
                            menu.item({
                                let share_page = more_page.clone();
                                PopupMenuItem::new(getnotic_i18n::tr("Share")).on_click(
                                    move |_, _, cx| {
                                        let _ = share_page
                                            .update(cx, |this, cx| this.share_meeting(cx));
                                    },
                                )
                            })
                        })
                    }),
            )
            .child(crate::ui::echo::utilities(&self.data, false, cx));
        Some(toolbar.into_any_element())
    }
}

impl Render for MeetingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rebuild_entries(cx);
        let live = self.is_live_selected(cx);
        let recording = self.data.read(cx).recording.is_active();
        self.sync_tick(recording, cx);
        if live {
            self.load_notes_editor(window, cx);
        }

        let bounds_cell = self.page_bounds.clone();
        let measure = canvas(
            move |bounds, window, _| {
                if bounds_cell.get() != Some(bounds) {
                    bounds_cell.set(Some(bounds));
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();

        h_flex()
            .size_full()
            .relative()
            .child(measure)
            .when(self.selected.is_none(), |this| {
                this.child(self.render_history(window, cx))
            })
            .when(self.selected.is_some(), |this| {
                this.child(div().flex_1().min_w_0().h_full().child(if live {
                    self.render_live(window, cx)
                } else {
                    self.render_detail(window, cx)
                }))
            })
    }
}

pub(crate) fn status_text(status: &NotesStatus) -> SharedString {
    match status {
        NotesStatus::Saved => getnotic_i18n::tr("Saved on this PC").into(),
        NotesStatus::Saving => getnotic_i18n::tr("Saving…").into(),
        NotesStatus::Failed(_) => getnotic_i18n::tr("Not saved").into(),
    }
}
