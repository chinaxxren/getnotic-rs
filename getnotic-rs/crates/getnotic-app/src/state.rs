//! App-wide state shared by every page: the library, settings, navigation,
//! recording and background-work status.
//!
//! Pages read it with `AppData::global(cx).read(cx)` and change it only through
//! the methods below, so the engine wiring stays in one place.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use getnotic_core::{Library, Meeting, Settings};
use gpui_kit::{App, AppContext as _, Context, Entity, Global, SharedString};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Meetings,
    Documents,
    Ask,
    Wiki,
    LiveTranscription,
    Downloads,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthState {
    /// No GetNotic credential is present; the UI must show QR login.
    LoggedOut,
    LoggedIn,
}

/// Tabs of the meeting workspace.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MeetingTab {
    #[default]
    Summary,
    Transcript,
    Notes,
    ManualNotes,
    ClassroomBookmarks,
}

/// Settings categories, in sidebar order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    #[default]
    General,
    Models,
    Resources,
    Storage,
    Privacy,
}

#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum RecordingState {
    Idle,
    Recording {
        meeting: Meeting,
        started: Instant,
        elapsed_seconds: f64,
        /// False when system audio could not be captured.
        has_system_audio: bool,
        mic_level: f32,
        system_level: f32,
    },
}

impl RecordingState {
    pub fn is_active(&self) -> bool {
        !matches!(self, RecordingState::Idle)
    }

    pub fn meeting(&self) -> Option<&Meeting> {
        match self {
            RecordingState::Recording { meeting, .. } => Some(meeting),
            _ => None,
        }
    }
}

/// Where a meeting is in transcription and summarization.
#[derive(Clone, Debug, PartialEq)]
pub enum ProcessingStage {
    Queued,
    WaitingForModels {
        kind: getnotic_engine::ModelWaitKind,
        models: Vec<SharedString>,
    },
    PreparingModel(SharedString),
    Transcribing,
    IdentifyingSpeakers,
    Summarizing,
    Failed(SharedString),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundKind {
    Meeting,
    Digest,
    Download,
    Reindex,
}

/// One row of the sidebar's "In progress" card.
#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundItem {
    pub id: SharedString,
    pub kind: BackgroundKind,
    pub title: SharedString,
    pub detail: SharedString,
    /// 0.0–1.0 when known.
    pub progress: Option<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: Uuid,
    pub message: SharedString,
    pub is_error: bool,
}

/// A request to show a meeting, optionally at a moment of its transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct MeetingFocus {
    pub meeting_id: Uuid,
    pub tab: MeetingTab,
    pub at: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
enum PageRoute {
    Section(Section),
    Document(String),
    Meeting(MeetingFocus),
}

impl PageRoute {
    fn section(&self) -> Section {
        match self {
            Self::Section(section) => *section,
            Self::Document(_) => Section::Documents,
            Self::Meeting(_) => Section::Meetings,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveExit {
    Navigate(Section),
    Back,
}

pub struct AppData {
    pub auth_state: AuthState,
    /// Bumped on logout so the login page drops a QR code from before.
    pub login_generation: u64,
    pub library: Library,
    pub settings: Settings,
    /// Visible meetings, newest first.
    pub meetings: Vec<Meeting>,
    pub meetings_loaded: bool,
    /// Bumped whenever library content changes, so pages can reload lazily.
    pub revision: u64,
    pub section: Section,
    pub settings_category: SettingsCategory,
    pub meeting_focus: Option<MeetingFocus>,
    pub document_focus: Option<String>,
    back_stack: Vec<PageRoute>,
    current_detail: Option<PageRoute>,
    pub official_auto_summary_enabled: Option<bool>,
    pub official_auto_summary_loading: bool,
    pub official_auto_summary_saving: bool,
    pub official_auto_summary_error: Option<String>,
    official_auto_summary_loaded: bool,
    /// The meeting just stopped recording and may have a server auto-summary
    /// job to wait for when its detail opens.
    pub auto_summary_expected_meeting: Option<Uuid>,
    /// Set by the sidebar's 会议记录: Meetings returns to its list.
    pub meeting_list_requested: bool,
    pub recording: RecordingState,
    pub(crate) leave_live_after_stop: Option<LiveExit>,
    pub recording_audio_source: getnotic_engine::AudioSource,
    pub processing: HashMap<Uuid, ProcessingStage>,
    /// Completed Ask AI requests for the open meeting panel.
    pub ask_knowledge_results: Vec<(Uuid, Result<String, String>)>,
    /// File names waiting to be imported, the one in progress first.
    pub importing: Vec<SharedString>,
    /// Server import task and direct-upload percentage shown in the import sheet.
    pub import_task: Option<getnotic_ai::getnotic_summary::MeetingImportTask>,
    pub import_progress: Option<f32>,
    pub import_post_processing: bool,
    pub background: Vec<BackgroundItem>,
    pub toast: Option<Toast>,
    pub inference_label: SharedString,
    pub remote_hosts: Vec<SharedString>,
    /// Model, runtime and tool downloads by stable resource id.
    pub downloads: HashMap<String, DownloadProgress>,
    /// Which models are present and which runtime the Think role uses.
    pub models: ModelStatus,
    /// Day whose digest is being written.
    pub digest_running: Option<chrono::NaiveDate>,
    /// Microphone names for the device pickers in Settings, filled by the engine.
    pub audio_inputs: Vec<SharedString>,
    /// Settings is recording a new shortcut: global shortcuts should pause
    /// so the keystroke reaches the recorder.
    /// "Mic · Receiving audio" / "System · Not attached" while recording.
    pub recording_statuses: Option<(SharedString, SharedString)>,
    /// The opt-in live transcript preview of the meeting being recorded.
    pub live_preview: getnotic_engine::LivePreview,
}

fn sync_agent_meeting_access(library: &Library, settings: &Settings) {
    let paths = library.paths();
    let enabled = settings.external_agent_meetings_access_enabled();
    if getnotic_core::access::meetings_access_enabled(paths) == enabled {
        return;
    }
    if let Err(err) = getnotic_core::access::set_meetings_access(paths, enabled) {
        log::error!("syncing external-agent meeting access failed: {err}");
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DownloadProgress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub error: Option<SharedString>,
}

impl DownloadProgress {
    pub fn fraction(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            self.done_bytes as f32 / self.total_bytes as f32
        }
    }
}

/// Readiness of each model role, refreshed by the engine.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelStatus {
    /// Catalog ids that are fully downloaded.
    pub installed: Vec<String>,
    pub transcription_ready: bool,
    pub think_ready: bool,
    pub embeddings_ready: bool,
    /// "CUDA", "Vulkan" or "CPU" for the selected built-in runtime, once installed.
    pub runtime_backend: Option<SharedString>,
    /// CUDA is downloaded, but its setup GPU check has not passed.
    pub runtime_needs_check: bool,
    pub runtime_storage: Vec<getnotic_ai::runtime::RuntimeStorage>,
}

pub struct AppHandle(pub Entity<AppData>);

impl Global for AppHandle {}

impl AppData {
    pub fn mark_logged_in(&mut self, cx: &mut Context<Self>) {
        self.auth_state = AuthState::LoggedIn;
        self.update_settings(
            |settings| {
                settings.model_source = getnotic_core::settings::ModelSource::Official;
            },
            cx,
        );
        self.official_auto_summary_loaded = false;
        self.load_official_auto_summary_setting(cx);
        cx.notify();
    }

    /// Settings → 登出: removes the saved GetNotic token and user id and shows
    /// QR login again. Meetings stay in the local library.
    pub fn log_out(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_active() {
            return;
        }
        if let Err(err) = crate::bridge::complete_getnotic_login("", "") {
            self.show_error(
                getnotic_i18n::format("Could not log out: {err}", &[("err", format!("{err:#}"))]),
                cx,
            );
            return;
        }
        self.update_settings(
            |settings| {
                settings.model_source = getnotic_core::settings::ModelSource::Local;
            },
            cx,
        );
        self.auth_state = AuthState::LoggedOut;
        self.login_generation += 1;
        self.official_auto_summary_enabled = None;
        self.official_auto_summary_loading = false;
        self.official_auto_summary_saving = false;
        self.official_auto_summary_loaded = false;
        self.official_auto_summary_error = None;
        cx.notify();
    }

    pub fn global(cx: &App) -> Entity<AppData> {
        cx.global::<AppHandle>().0.clone()
    }

    pub fn new(library: Library, settings: Settings) -> Self {
        let (inference_label, remote_hosts) = inference_presentation(&settings);
        sync_agent_meeting_access(&library, &settings);
        Self {
            auth_state: if crate::bridge::getnotic_logged_in() {
                AuthState::LoggedIn
            } else {
                AuthState::LoggedOut
            },
            login_generation: 0,
            library,
            settings,
            meetings: Vec::new(),
            meetings_loaded: false,
            revision: 0,
            section: Section::Meetings,
            settings_category: SettingsCategory::General,
            meeting_focus: None,
            document_focus: None,
            back_stack: Vec::new(),
            current_detail: None,
            official_auto_summary_enabled: None,
            official_auto_summary_loading: false,
            official_auto_summary_saving: false,
            official_auto_summary_error: None,
            official_auto_summary_loaded: false,
            auto_summary_expected_meeting: None,
            meeting_list_requested: false,
            recording: RecordingState::Idle,
            leave_live_after_stop: None,
            recording_audio_source: getnotic_engine::AudioSource::Microphone,
            processing: HashMap::new(),
            ask_knowledge_results: Vec::new(),
            import_task: None,
            import_progress: None,
            import_post_processing: false,
            background: Vec::new(),
            toast: None,
            inference_label,
            remote_hosts,
            downloads: HashMap::new(),
            models: ModelStatus::default(),
            digest_running: None,
            recording_statuses: None,
            live_preview: Default::default(),
            audio_inputs: Vec::new(),
            importing: Vec::new(),
        }
    }

    /// Asks the engine for work. Pages call this instead of emitting directly
    /// so every request goes through one place.
    pub fn request(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        cx.emit(event);
    }

    // ------------------------------------------------------------ navigation

    pub fn navigate(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.section == Section::LiveTranscription
            && section != Section::LiveTranscription
            && self.recording.is_active()
        {
            if self.leave_live_after_stop.is_none() {
                cx.emit(AppEvent::ConfirmLeaveLiveTranscription(LiveExit::Navigate(
                    section,
                )));
            }
            return;
        }
        if section == Section::LiveTranscription {
            if self.section != section {
                self.push_route(PageRoute::Section(section));
            }
        } else {
            self.back_stack.clear();
            self.current_detail = None;
            self.section = section;
        }
        cx.notify();
    }

    fn push_route(&mut self, route: PageRoute) {
        let current = self
            .current_detail
            .clone()
            .filter(|detail| detail.section() == self.section)
            .unwrap_or(PageRoute::Section(self.section));
        let same_detail = match (&current, &route) {
            (PageRoute::Meeting(a), PageRoute::Meeting(b)) => a.meeting_id == b.meeting_id,
            _ => current == route,
        };
        if !same_detail {
            self.back_stack.push(current);
        }
        self.section = route.section();
        self.current_detail = Some(route);
    }

    pub fn open_meeting(
        &mut self,
        meeting_id: Uuid,
        tab: MeetingTab,
        at: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        let focus = MeetingFocus {
            meeting_id,
            tab,
            at,
        };
        self.push_route(PageRoute::Meeting(focus.clone()));
        self.meeting_focus = Some(focus);
        cx.notify();
    }

    pub fn open_meeting_from_ask(
        &mut self,
        meeting_id: Uuid,
        tab: MeetingTab,
        at: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        self.open_meeting(meeting_id, tab, at, cx);
    }

    pub(crate) fn track_meeting(&mut self, meeting_id: Uuid, tab: MeetingTab) {
        if self.section == Section::Meetings {
            self.current_detail = Some(PageRoute::Meeting(MeetingFocus {
                meeting_id,
                tab,
                at: None,
            }));
        }
    }

    pub(crate) fn track_document(&mut self, id: String) {
        if self.section == Section::Documents {
            self.push_route(PageRoute::Document(id));
        }
    }

    pub(crate) fn finish_live_exit(&mut self, exit: LiveExit, cx: &mut Context<Self>) {
        match exit {
            LiveExit::Navigate(section) => self.navigate(section, cx),
            LiveExit::Back => self.go_back(Section::Meetings, cx),
        }
    }

    pub(crate) fn go_back(&mut self, fallback: Section, cx: &mut Context<Self>) {
        if self.section == Section::LiveTranscription && self.recording.is_active() {
            if self.leave_live_after_stop.is_none() {
                cx.emit(AppEvent::ConfirmLeaveLiveTranscription(LiveExit::Back));
            }
            return;
        }
        let route = self
            .back_stack
            .pop()
            .unwrap_or(PageRoute::Section(fallback));
        self.meeting_focus = None;
        self.document_focus = None;
        self.section = route.section();
        match &route {
            PageRoute::Meeting(focus) => self.meeting_focus = Some(focus.clone()),
            PageRoute::Document(id) => self.document_focus = Some(id.clone()),
            PageRoute::Section(Section::Meetings) => self.meeting_list_requested = true,
            _ => {}
        }
        self.current_detail = Some(route);
        cx.notify();
    }

    pub fn return_from_meeting(&mut self, cx: &mut Context<Self>) {
        self.go_back(Section::Meetings, cx);
    }

    pub fn open_document(&mut self, document_id: impl Into<String>, cx: &mut Context<Self>) {
        self.meeting_focus = None;
        let id = document_id.into();
        self.push_route(PageRoute::Document(id.clone()));
        self.document_focus = Some(id);
        cx.notify();
    }

    pub fn open_scoped_ask(&mut self, scope: AskScope, title: String, cx: &mut Context<Self>) {
        cx.emit(AppEvent::OpenScopedAsk(scope, title, Vec::new()));
    }

    pub fn open_settings(&mut self, category: SettingsCategory, cx: &mut Context<Self>) {
        self.settings_category = category;
        self.section = Section::Settings;
        cx.notify();
    }

    // --------------------------------------------------------------- library

    /// Reloads the meeting list on a background thread.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { library.list_meetings() })
                .await;
            let _ = this.update(cx, |this, cx| {
                match loaded {
                    Ok(meetings) => this.meetings = meetings,
                    Err(err) => this.show_error(
                        getnotic_i18n::format(
                            "Could not read the library: {err}",
                            &[("err", format!("{:#}", err))],
                        ),
                        cx,
                    ),
                }
                this.meetings_loaded = true;
                this.revision += 1;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn reload_and_open_meeting(&mut self, meeting_id: Uuid, cx: &mut Context<Self>) {
        self.auto_summary_expected_meeting = Some(meeting_id);
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move { library.list_meetings() })
                .await;
            let _ = this.update(cx, |this, cx| {
                match loaded {
                    Ok(meetings) => {
                        this.meetings = meetings;
                        this.meetings_loaded = true;
                        this.revision += 1;
                        let tab = this
                            .settings
                            .model_source
                            .is_official()
                            .then_some(MeetingTab::Summary)
                            .unwrap_or(MeetingTab::Transcript);
                        this.open_meeting(meeting_id, tab, None, cx);
                    }
                    Err(err) => this.show_error(
                        getnotic_i18n::format(
                            "Could not read the library: {err}",
                            &[("err", format!("{:#}", err))],
                        ),
                        cx,
                    ),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn meeting(&self, id: Uuid) -> Option<&Meeting> {
        self.meetings.iter().find(|m| m.id == id)
    }

    /// A page wrote meeting files itself (corrections, speaker names): pages
    /// that show them reload on the next `revision`.
    pub fn mark_library_changed(&mut self, cx: &mut Context<Self>) {
        self.revision += 1;
        cx.notify();
    }

    /// Processing that blocks merging or undoing a merge:
    /// anything but a failed run.
    pub fn is_processing(&self, meeting_id: Uuid) -> bool {
        self.processing
            .get(&meeting_id)
            .is_some_and(|stage| !matches!(stage, ProcessingStage::Failed(_)))
    }

    /// Uploads files through the same GetNotic task API as the Web client.
    pub fn import_recordings(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let files: Vec<_> = paths.into_iter().filter(|p| p.is_file()).take(1).collect();
        if files.is_empty() {
            return;
        }
        self.section = Section::Meetings;
        let name = |path: &std::path::Path| -> SharedString {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into()
        };
        self.importing.extend(files.iter().map(|p| name(p)));
        self.import_task = None;
        self.import_progress = Some(0.);
        self.import_post_processing = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            for path in files {
                let label = name(&path);
                let waiting = label.clone();
                let _ = this.update(cx, |this, cx| {
                    if let Some(at) = this.importing.iter().position(|item| item == &waiting) {
                        this.importing.swap(0, at);
                    }
                    cx.notify();
                });
                let source = path.clone();
                let extension = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let content_type = match extension.as_str() {
                    "mp3" | "mpga" | "mpeg" => "audio/mpeg",
                    "wav" => "audio/wav",
                    "m4a" | "mp4" | "m4v" => "audio/mp4",
                    "ogg" => "audio/ogg",
                    "flac" => "audio/flac",
                    "mov" => "video/quicktime",
                    "mkv" => "video/x-matroska",
                    "aiff" | "aif" => "audio/aiff",
                    "caf" => "audio/x-caf",
                    _ => "application/octet-stream",
                };
                let Some(token) = getnotic_engine::secrets::getnotic_token() else {
                    let _ = this.update(cx, |this, cx| {
                        this.importing.clear();
                        this.import_progress = None;
                        this.show_error(
                            getnotic_i18n::tr("Please sign in to import a recording."),
                            cx,
                        );
                    });
                    return;
                };
                let base = getnotic_core::config::Config::global().base_url();
                let (progress_tx, progress_rx) = async_channel::unbounded();
                let progress_this = this.clone();
                cx.spawn(async move |cx| {
                    while let Ok(progress) = progress_rx.recv().await {
                        if progress_this
                            .update(cx, |this, cx| {
                                if this.import_task.is_none() && !this.importing.is_empty() {
                                    this.import_progress = Some(progress);
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                let result = cx
                    .background_spawn(async move {
                        getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                            .upload_import_file(&source, content_type, |progress| {
                                let _ = progress_tx.send_blocking(progress);
                            })
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(task) => {
                            log::info!(
                                "recording upload submitted task={} status={} stage={} extension={extension}",
                                task.task_id,
                                task.status,
                                task.current_stage,
                            );
                            this.import_task = Some(task);
                            this.import_progress = None;
                        }
                        Err(error) => {
                            log::warn!("recording upload failed extension={extension}: {error:#}");
                            this.importing.retain(|file| file != &label);
                            this.import_progress = None;
                            this.show_error(error.to_string(), cx);
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Removes a merged meeting and restores its sources (`AppState.undoMerge`).
    pub fn undo_merge(&mut self, meeting_id: Uuid, cx: &mut Context<Self>) {
        let Some(merged) = self.meeting(meeting_id).cloned() else {
            return;
        };
        if self.is_processing(meeting_id) {
            self.show_error(
                getnotic_i18n::tr(
                    "Wait for the merged summary to finish before undoing the merge.",
                ),
                cx,
            );
            return;
        }
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_engine::library_ops::undo_merge(&library, &merged)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(restored) => {
                        if let Some(first) = restored.first() {
                            this.open_meeting(first.id, MeetingTab::Summary, None, cx);
                        }
                    }
                    Err(err) => this.show_error(err.localized(), cx),
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    /// Saves a new title in the meeting's metadata, then reloads the library.
    pub fn rename_meeting(&mut self, meeting_id: Uuid, title: String, cx: &mut Context<Self>) {
        let title = title.trim().to_string();
        let Some(mut meeting) = self.meeting(meeting_id).cloned() else {
            return;
        };
        if title.is_empty() || meeting.title == title {
            return;
        }
        meeting.title = title;
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { library.save_meeting(&meeting) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = result {
                    this.show_error(
                        getnotic_i18n::format(
                            "Could not rename meeting: {err}",
                            &[("err", format!("{err:#}"))],
                        ),
                        cx,
                    );
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    pub fn delete_meeting(&mut self, meeting_id: Uuid, cx: &mut Context<Self>) {
        let Some(meeting) = self.meeting(meeting_id).cloned() else {
            return;
        };
        let library = self.library.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { library.delete_meeting(&meeting) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Err(err) = result {
                    this.show_error(
                        getnotic_i18n::format(
                            "Could not delete the meeting: {err}",
                            &[("err", format!("{:#}", err))],
                        ),
                        cx,
                    );
                }
                if this
                    .meeting_focus
                    .as_ref()
                    .is_some_and(|f| f.meeting_id == meeting_id)
                {
                    this.meeting_focus = None;
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    // -------------------------------------------------------------- settings

    pub fn load_official_auto_summary_setting(&mut self, cx: &mut Context<Self>) {
        if self.official_auto_summary_loaded || self.official_auto_summary_loading {
            return;
        }
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            return;
        };
        self.official_auto_summary_loaded = true;
        self.official_auto_summary_loading = true;
        self.official_auto_summary_error = None;
        let login_generation = self.login_generation;
        let base = getnotic_core::config::Config::global().base_url();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                        .auto_summary_enabled()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.auth_state != AuthState::LoggedIn
                    || this.login_generation != login_generation
                {
                    return;
                }
                this.official_auto_summary_loading = false;
                match result {
                    Ok(enabled) => this.official_auto_summary_enabled = Some(enabled),
                    Err(err) => {
                        log::warn!("could not load official auto-summary setting: {err}");
                        this.official_auto_summary_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn retry_load_official_auto_summary_setting(&mut self, cx: &mut Context<Self>) {
        self.official_auto_summary_loaded = false;
        self.load_official_auto_summary_setting(cx);
    }

    pub fn set_official_auto_summary_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(previous) = self.official_auto_summary_enabled else {
            return;
        };
        if self.official_auto_summary_saving || previous == enabled {
            return;
        }
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            return;
        };
        self.official_auto_summary_enabled = Some(enabled);
        self.official_auto_summary_saving = true;
        self.official_auto_summary_error = None;
        let login_generation = self.login_generation;
        let base = getnotic_core::config::Config::global().base_url();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_ai::getnotic_summary::SummaryClient::new(&base, &token)
                        .set_auto_summary_enabled(enabled)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.login_generation != login_generation {
                    return;
                }
                this.official_auto_summary_saving = false;
                match result {
                    Ok(value) => this.official_auto_summary_enabled = Some(value),
                    Err(err) => {
                        this.official_auto_summary_enabled = Some(previous);
                        log::warn!("could not save official auto-summary setting: {err}");
                        this.official_auto_summary_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Applies a settings change and saves it in the background.
    pub fn update_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let before = self.settings.clone();
        change(&mut self.settings);
        self.settings_changed(before, true, cx);
    }

    /// Saves a fully validated imported snapshot before making it active.
    pub fn import_settings(
        &mut self,
        settings: Settings,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        settings.save(&self.library.paths().settings_file())?;
        let before = std::mem::replace(&mut self.settings, settings);
        self.settings_changed(before, false, cx);
        Ok(())
    }

    fn settings_changed(&mut self, before: Settings, persist: bool, cx: &mut Context<Self>) {
        if self.settings == before {
            return;
        }
        sync_agent_meeting_access(&self.library, &self.settings);
        if before.app_language != self.settings.app_language {
            crate::i18n::apply(&self.settings.app_language, cx);
        }
        let (label, hosts) = inference_presentation(&self.settings);
        self.inference_label = label;
        self.remote_hosts = hosts;
        if persist {
            let path = self.library.paths().settings_file();
            let settings = self.settings.clone();
            cx.background_spawn(async move {
                if let Err(err) = settings.save(&path) {
                    log::error!("saving settings failed: {err}");
                }
            })
            .detach();
        }
        if before.app_theme != self.settings.app_theme {
            cx.emit(AppEvent::AppearanceChanged);
        }
        cx.emit(AppEvent::SettingsChanged);
        cx.notify();
    }

    // ------------------------------------------------------------- recording

    pub fn require_login(&self, cx: &mut Context<Self>) -> bool {
        if self.auth_state == AuthState::LoggedOut {
            cx.emit(AppEvent::ShowLogin);
            return false;
        }
        true
    }

    pub fn open_live_transcription(
        &mut self,
        source: getnotic_core::settings::ModelSource,
        cx: &mut Context<Self>,
    ) {
        if source.is_official() && !self.require_login(cx) {
            return;
        }
        if !self.recording.is_active() {
            self.update_settings(|settings| configure_live_source(settings, source), cx);
        }
        self.navigate(Section::LiveTranscription, cx);
    }

    pub fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_active() {
            self.stop_recording(cx);
        } else {
            self.start_recording(cx);
        }
    }

    pub fn start_recording(&mut self, cx: &mut Context<Self>) {
        if self.recording.is_active() {
            return;
        }
        if self.settings.model_source.is_official() && !self.require_login(cx) {
            return;
        }
        if self.settings.model_source == getnotic_core::settings::ModelSource::Local
            && let getnotic_core::settings::TranscriptionProviderConfig::Local { model, .. } =
                &self.settings.transcription_config.default
            && !self.models.installed.iter().any(|id| {
                id == if self.settings.r2t2_live_transcription {
                    getnotic_engine::r2t2::local::ID
                } else {
                    model
                }
            })
        {
            self.settings_category = SettingsCategory::Models;
            self.navigate(Section::Settings, cx);
            self.show_message(getnotic_i18n::tr("Local model settings"), cx);
            return;
        }
        self.live_preview = getnotic_engine::LivePreview::default();
        cx.emit(AppEvent::StartRecording(self.recording_audio_source));
        cx.notify();
    }

    pub fn stop_recording(&mut self, cx: &mut Context<Self>) {
        cx.emit(AppEvent::StopRecording);
    }

    // ---------------------------------------------------------------- toasts

    pub fn show_message(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_toast(message.into(), false, cx);
    }

    pub fn show_error(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.show_toast(message.into(), true, cx);
    }

    fn show_toast(&mut self, message: SharedString, is_error: bool, cx: &mut Context<Self>) {
        let id = Uuid::new_v4();
        self.toast = Some(Toast {
            id,
            message,
            is_error,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_secs(3)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|toast| toast.id == id) {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast = None;
        cx.notify();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskScope {
    Document(String),
    LocalMeeting(Uuid),
}

impl AskScope {
    pub fn source(&self) -> (&'static str, String) {
        match self {
            Self::Document(id) => ("text_note", id.clone()),
            Self::LocalMeeting(id) => ("local_meeting", id.to_string()),
        }
    }
}

/// Requests that the engine bridge (in `main.rs`) handles. Results come back
/// as changes to `AppData` fields (`processing`, `ask_stream`, `downloads`,
/// `digest_running`, …) followed by `revision` bumps when files changed.
#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    OpenScopedAsk(AskScope, String, Vec<getnotic_core::MeetingBookmark>),
    /// Navigation away from the live transcription page while recording.
    ConfirmLeaveLiveTranscription(LiveExit),
    ShowLogin,
    StartRecording(getnotic_engine::AudioSource),
    StopRecording,
    ResumeProcessing(Uuid),
    SettingsChanged,
    AppearanceChanged,
    /// Transcribe and/or summarize a meeting again (Retry, "Retranscribe", "Resummarize").
    ProcessMeeting {
        meeting_id: Uuid,
        transcribe: bool,
        summarize: bool,
    },
    AskKnowledge {
        request_id: Uuid,
        question: String,
        context: String,
        history: Vec<(String, String)>,
        answer_language: String,
        model_backend: getnotic_core::settings::SummarizerBackend,
        model_id: String,
        reasoning_level: getnotic_core::settings::ReasoningLevel,
    },
    /// Write or rewrite the day digest.
    /// Ask a question in a conversation (a new id starts a new conversation).
    /// Download a model by catalog id (Think, embeddings or speech).
    DownloadResource(getnotic_engine::ResourceId),
    CancelResource(getnotic_engine::ResourceId),
    DeleteResource(getnotic_engine::ResourceId),
    /// Start, pause, resume or retry the live transcript preview.
    LivePreview(getnotic_engine::LivePreviewCommand),
    /// Store the API key for the OpenAI-compatible server in the system
    /// credential store (never in settings.json).
    SaveApiKey(String),
    SaveLiveTranscriptionConfig {
        provider: getnotic_core::settings::RemoteTranscriptionProvider,
        model: String,
        base_url: String,
        key: String,
    },
}

impl gpui_kit::EventEmitter<AppEvent> for AppData {}

/// The sidebar storage card's AI line and remote hosts.
pub fn inference_presentation(settings: &Settings) -> (SharedString, Vec<SharedString>) {
    use getnotic_core::settings::SummarizerBackend;
    if let Some(plan) = settings.think_plan() {
        return (
            getnotic_i18n::tr("AI: local + remote").into(),
            vec![plan.destination_host().into()],
        );
    }
    let url = match settings.summarizer_backend {
        SummarizerBackend::Ollama => Some(settings.ollama_base_url.as_str()),
        SummarizerBackend::OpenAICompatible => Some(settings.openai_base_url.as_str()),
        SummarizerBackend::BuiltIn
        | SummarizerBackend::ClaudePlan
        | SummarizerBackend::CodexConfig => None,
    };
    match url {
        Some(url) if !getnotic_core::access::is_loopback_url(url) => {
            let host = getnotic_core::access::origin_of(url)
                .map(|o| o.split_once("://").map(|(_, h)| h.to_string()).unwrap_or(o))
                .unwrap_or_else(|| url.to_string());
            (
                getnotic_i18n::tr("AI: local + remote").into(),
                vec![host.into()],
            )
        }
        _ => (getnotic_i18n::tr("AI: on this PC").into(), Vec::new()),
    }
}

/// Friendly day label for list groups: "Today", "Yesterday", "Wednesday, October 7".
pub fn day_label(at: DateTime<Utc>) -> String {
    let day = getnotic_core::time::local_day(at);
    let today = chrono::Local::now().date_naive();
    if day == today {
        getnotic_i18n::tr("Today").into()
    } else if Some(day) == today.pred_opt() {
        getnotic_i18n::tr("Yesterday").into()
    } else {
        day.format_localized(
            getnotic_i18n::date_pattern("%A, %B %-d"),
            getnotic_i18n::date_locale(),
        )
        .to_string()
    }
}

/// Select the list's recording source without discarding a configured remote provider.
fn configure_live_source(settings: &mut Settings, source: getnotic_core::settings::ModelSource) {
    use getnotic_core::settings::{ModelSource, TranscriptionProviderConfig};
    if source == ModelSource::Local
        && matches!(
            settings.transcription_config.default,
            TranscriptionProviderConfig::Remote { .. }
        )
    {
        let model = settings.transcription_model.clone();
        crate::pages::settings::models::set_local_speech_model(settings, &model);
    }
    settings.model_source = source;
}

#[cfg(test)]
mod live_source_tests {
    use super::*;
    use getnotic_core::settings::{ModelSource, TranscriptionProviderConfig};

    #[test]
    fn recording_source_follows_selected_list() {
        let mut settings = Settings::default();
        let local_config = settings.transcription_config.default.clone();
        configure_live_source(&mut settings, ModelSource::Official);
        assert!(settings.model_source.is_official());
        assert_eq!(settings.transcription_config.default, local_config);
        configure_live_source(&mut settings, ModelSource::Local);
        assert_eq!(settings.model_source, ModelSource::Local);
        assert!(matches!(
            settings.transcription_config.default,
            TranscriptionProviderConfig::Local { .. }
        ));
    }

    #[test]
    fn selecting_local_preserves_remote_configuration_and_local_model_choice() {
        let mut settings = Settings::default();
        let remote = TranscriptionProviderConfig::Remote {
            provider: getnotic_core::settings::RemoteTranscriptionProvider::Deepgram,
            model: "nova-3".into(),
            base_url: "https://api.deepgram.com".into(),
        };
        settings.transcription_model = "qwen3-asr-0.6b".into();
        settings.transcription_config.default = remote.clone();
        configure_live_source(&mut settings, ModelSource::Local);
        assert_eq!(settings.remote_transcription_config, Some(remote));
        assert!(
            matches!(&settings.transcription_config.default, TranscriptionProviderConfig::Local { model, .. } if model == "qwen3-asr-0.6b")
        );
    }
}
