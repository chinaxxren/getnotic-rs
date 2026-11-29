//! Requests the app sends to the engine and the updates it gets back.

use chrono::NaiveDate;
use getnotic_core::{Meeting, Settings};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceId {
    Model(String),
    Tool(crate::link_download::Tool),
}

impl ResourceId {
    pub fn key(&self) -> String {
        match self {
            Self::Model(id) => id.clone(),
            Self::Tool(tool) => tool.resource_id().to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Command {
    StartRecording {
        title: Option<String>,
        app_name: Option<String>,
        audio_source: AudioSource,
    },
    StopRecording,
    /// Wake already-persisted background work without allowing model downloads.
    ResumeProcessing(Uuid),
    /// Retry or redo processing. User-initiated jobs may download missing models.
    ProcessMeeting {
        meeting_id: Uuid,
        transcribe: bool,
        summarize: bool,
    },
    /// Ask the selected Think model about one non-official meeting. History is
    /// supplied by the open panel and is not persisted by the engine.
    AskMeeting {
        meeting_id: Uuid,
        request_id: Uuid,
        question: String,
        history: Vec<(String, String)>,
        answer_language: String,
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
    RegenerateDigest(NaiveDate),
    DownloadResource(ResourceId),
    CancelResource(ResourceId),
    DeleteResource(ResourceId),
    /// Downloads every model the current settings need.
    PrepareModels,
    UpdateSettings(Box<Settings>),
    LivePreview(LivePreviewCommand),
    Shutdown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioSource {
    #[default]
    Microphone,
    System,
    Both,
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
    /// The response to a local meeting question.
    AskMeetingResult {
        request_id: Uuid,
        result: Result<String, String>,
    },
    AskKnowledgeResult {
        request_id: Uuid,
        result: Result<String, String>,
    },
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
    pub text: String,
    /// The server's speaker label ("1", "2") or "unknown" when not grouped.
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
    pub slow_connection: bool,
    /// Where the preview starts, in seconds from the start of the recording.
    pub start: Option<f64>,
    /// A chunk is being transcribed.
    pub working: bool,
    pub lines: Vec<LiveLine>,
}

impl LivePreview {
    pub fn network_notice(&self) -> Option<&'static str> {
        self.slow_connection
            .then(|| getnotic_i18n::tr("Transcription connection is slow. Recording continues."))
    }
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
        session_uuid_received: bool,
        warnings: Vec<String>,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ModelWaitKind {
    Transcription,
    Summary,
    Translation,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Queued,
    WaitingForModels {
        kind: ModelWaitKind,
        models: Vec<String>,
    },
    PreparingModel(String),
    Transcribing,
    IdentifyingSpeakers,
    Summarizing,
    Failed(String),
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
