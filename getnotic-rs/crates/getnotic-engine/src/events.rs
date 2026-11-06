//! Requests the app sends to the engine and the updates it gets back.

use chrono::{DateTime, NaiveDate, Utc};
use getnotic_core::{Meeting, Settings};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Command {
    StartRecording {
        title: Option<String>,
        app_name: Option<String>,
        audio_source: AudioSource,
    },
    StopRecording,
    /// Retry or redo processing. User-initiated jobs may download missing models.
    ProcessMeeting {
        meeting_id: Uuid,
        transcribe: bool,
        summarize: bool,
    },
    RegenerateDigest(NaiveDate),
    Ask {
        conversation_id: Uuid,
        question: String,
        scope: AskScope,
    },
    StopAnswer,
    DownloadModel(String),
    CancelDownload(String),
    DeleteModel(String),
    /// Downloads every model the current settings need.
    PrepareModels,
    UpdateSettings(Box<Settings>),
    LivePreview(LivePreviewCommand),
    /// "Capture Screen Now": capture the window in front, or the next one
    /// to come to the front within a few seconds when GetNotic itself is.
    CaptureScreenNow,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioSource {
    #[default]
    Microphone,
    System,
    Both,
}
/// Sources and date range for a question in Ask.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AskScope {
    pub meeting_ids: Vec<Uuid>,
    pub include_meetings: bool,
    pub include_activity: bool,
    pub include_screen: bool,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum EngineEvent {
    Recording(RecordingUpdate),
    /// `None` when the meeting is no longer being processed.
    Processing {
        meeting_id: Uuid,
        stage: Option<Stage>,
    },
    /// Files in the library changed; reload lists.
    LibraryChanged,
    Ask(AskUpdate),
    Download(DownloadUpdate),
    Models(ModelStatus),
    Digest {
        running: Option<NaiveDate>,
    },
    Background(Vec<BackgroundItem>),
    Message {
        text: String,
        is_error: bool,
    },
    /// The whole live transcript preview, sent on every change.
    LivePreview(LivePreview),
    Screen(ScreenStatus),
}

/// The opt-in live transcript preview while recording (`LiveMeetingTranscriber`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LivePreviewCommand {
    /// Start, resume or retry. The start position applies to the first start only.
    Start {
        from_beginning: bool,
    },
    Pause,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum LivePreviewState {
    #[default]
    Off,
    Running,
    Paused,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct LiveLine {
    /// Seconds from the start of the recording.
    pub time: f64,
    /// From the microphone ("Me") rather than system audio.
    pub mine: bool,
    pub text: String,
    /// The server's speaker label ("1", "2"); empty for the local preview.
    pub speaker: String,
    /// The translation of `text`, when the server sends one.
    pub translation: String,
    /// Still being recognized (the web client's incomplete segment).
    pub live: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LivePreview {
    pub state: LivePreviewState,
    /// Official GetNotic meeting paired with this live session, when known.
    pub server_meeting_id: Option<String>,
    /// "Preparing the transcription model…", "Retrying live preview… (1/3)".
    pub status: Option<String>,
    /// Where the preview starts, in seconds from the start of the recording.
    pub start: Option<f64>,
    /// A chunk is being transcribed.
    pub working: bool,
    pub lines: Vec<LiveLine>,
}

/// Screen context capture as Settings shows it (`ScreenshotService`'s
/// published state and `MemoryHealthSection`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScreenStatus {
    /// Text and images are being captured (screen context on and tracking on).
    pub active: bool,
    /// Why this desktop cannot capture window pixels (and so cannot OCR), if so.
    pub capture_limitation: Option<String>,
    /// Why visible text cannot be read through accessibility, if so.
    pub text_limitation: Option<String>,
    /// Why images cannot be kept (no system credential store), if so.
    pub images_unavailable: Option<String>,
    pub ocr_installed: bool,
    pub last_capture: Option<DateTime<Utc>>,
    /// `accessibility`, `ocr`, `hybrid` (with `_redacted`) of the last capture.
    pub last_text_source: Option<String>,
    pub last_error: Option<String>,
    /// "Capture Screen Now" is waiting for another window to come to the front.
    pub waiting_for_window: bool,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub enum RecordingUpdate {
    Started {
        meeting: Meeting,
        has_system_audio: bool,
    },
    Levels {
        mic: f32,
        system: f32,
        mic_status: String,
        system_status: String,
        elapsed_seconds: f64,
    },
    Stopped {
        meeting_id: Uuid,
        warnings: Vec<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Queued,
    WaitingForModels,
    PreparingModel(String),
    Transcribing,
    IdentifyingSpeakers,
    Summarizing,
    Failed(String),
}

#[derive(Clone, Debug)]
pub enum AskUpdate {
    Progress {
        conversation_id: Uuid,
        question: String,
        text: String,
        activity: Vec<String>,
        status: Option<String>,
    },
    Finished {
        conversation_id: Uuid,
    },
    Failed {
        conversation_id: Uuid,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub struct DownloadUpdate {
    pub id: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub finished: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelStatus {
    pub installed: Vec<String>,
    pub transcription_ready: bool,
    pub think_ready: bool,
    pub embeddings_ready: bool,
    /// The screen text recognition (OCR) models are downloaded.
    pub screen_text_ready: bool,
    pub runtime_backend: Option<String>,
    /// CUDA is downloaded, but its setup GPU check has not passed.
    pub runtime_needs_check: bool,
    pub runtime_storage: Vec<getnotic_ai::runtime::RuntimeStorage>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundKind {
    Meeting,
    Digest,
    Download,
    Reindex,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BackgroundItem {
    pub id: String,
    pub kind: BackgroundKind,
    pub title: String,
    pub detail: String,
    pub progress: Option<f32>,
}
