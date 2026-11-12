//! `settings.json` in the library root.
//!
//! Keys follow the macOS `AppSettings` blob where the setting exists on both
//! platforms. Decoding is tolerant: a missing or unreadable key takes its
//! default, so older or newer files always load.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteTranscriptionProvider {
    Deepgram,
    Groq,
    Generic,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase")]
pub enum TranscriptionProviderConfig {
    Local {
        model: String,
        #[serde(default = "default_true")]
        use_gpu: bool,
    },
    Remote {
        #[serde(rename = "service")]
        provider: RemoteTranscriptionProvider,
        model: String,
        base_url: String,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptionConfig {
    pub default: TranscriptionProviderConfig,
}

/// 选择模型: 官方 sends recordings to the GetNotic server, which transcribes,
/// translates and summarizes them; 本地 and 远程 use this computer's models or
/// a server the user configured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelSource {
    #[default]
    Official,
    Local,
    Remote,
}

impl ModelSource {
    pub fn is_official(self) -> bool {
        self == ModelSource::Official
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    // General
    pub launch_at_login: bool,
    /// Closing the window keeps GetNotic running in the system tray.
    #[serde(rename = "menuBarOnly")]
    pub run_in_tray: bool,
    pub app_theme: AppTheme,
    /// Interface only; compatible with macOS's appLanguage preference.
    pub app_language: String,
    pub check_for_updates: bool,
    pub onboarding_completed: bool,
    pub getting_started_dismissed: bool,
    /// Which meeting libraries are exposed in the audio-notes navigation.
    #[serde(default = "default_official_notes_enabled")]
    pub official_notes_enabled: bool,
    pub local_notes_enabled: bool,

    // Meetings
    pub stop_debounce_seconds: f64,
    pub record_system_audio: bool,
    /// Empty means the system default input.
    pub microphone_device: String,
    pub auto_transcribe: bool,
    pub keep_recorded_audio: bool,
    pub auto_summarize: bool,
    pub note_template: NoteTemplate,
    /// `match`, a language code, or `custom:<name>`.
    pub summary_language: String,
    pub multi_speaker_diarization: bool,
    pub microphone_is_user: bool,
    pub suggest_action_completion: bool,
    pub generation_budget_preset: GenerationBudget,
    pub meeting_note_export_enabled: bool,
    pub meeting_note_export_folder: String,
    pub meeting_note_export_format: ExportFormat,
    pub meeting_note_export_includes_transcript: bool,

    // Day digest
    pub day_digest_auto_enabled: bool,
    pub day_digest_hour: u32,
    pub day_digest_custom_prompt: String,
    pub coding_agent_evidence_enabled: bool,
    pub coding_agent_reads_claude_code: bool,
    pub coding_agent_reads_codex: bool,

    // Privacy
    pub retention_days: u32,
    // Retained only to preserve the cleanup policy for legacy screen records.
    #[serde(rename = "keepOCRTextForever")]
    pub keep_ocr_text_forever: bool,
    /// Subscription plan consent keys only; configured API endpoints do not use this list.
    pub approved_remote_inference_origins: Vec<String>,

    // Models
    pub transcription_model: String,
    pub transcription_language: String,
    /// Live transcription page: translate as you speak (翻译 switch).
    pub live_translation: bool,
    /// Live transcription language pair (🇨🇳 → 🇺🇸 is "zh" → "en").
    pub live_source_language: String,
    pub live_target_language: String,
    /// Settings → Models → 选择模型: where recordings are transcribed and
    /// summarized. Remembered across launches.
    pub model_source: ModelSource,
    pub transcription_config: TranscriptionConfig,
    /// Saved remote provider while the active transcription mode is local.
    pub remote_transcription_config: Option<TranscriptionProviderConfig>,
    pub transcription_prompt: String,
    pub auto_transcription_vocabulary: bool,
    pub summarizer_backend: SummarizerBackend,
    #[serde(rename = "builtInModelID")]
    pub built_in_model_id: String,
    /// Model controls shown in the global Ask composer, independent of meeting summaries.
    pub ask_model_backend: SummarizerBackend,
    pub ask_built_in_model_id: String,
    pub ask_ollama_model: String,
    pub ask_openai_model: String,
    pub ask_claude_plan_model: String,
    #[serde(default)]
    pub ask_codex_model: String,
    pub ask_reasoning_level: ReasoningLevel,
    #[serde(rename = "ollamaBaseURL")]
    pub ollama_base_url: String,
    pub ollama_model: String,
    #[serde(rename = "openAIBaseURL")]
    pub openai_base_url: String,
    #[serde(rename = "openAIModel")]
    pub openai_model: String,
    #[serde(default)]
    pub codex_model: String,
    /// OpenRouter's per-request provider policy for Think.
    /// Private routing stays the default; following the account's policy is
    /// an explicit opt-in (`openRouterDataPolicy`).
    pub open_router_data_policy: OpenRouterDataPolicy,
    /// Model for the Claude plan: an alias Claude Code accepts ("sonnet") or a
    /// full model id. Empty uses Claude Code's own default.
    pub claude_plan_model: String,
    pub think_reasoning_level: ReasoningLevel,
    /// Agent Mode's own reasoning level, chosen in the Agent composer; `None`
    /// follows Think (`agentReasoningLevel`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_reasoning_level: Option<ReasoningLevel>,
    pub semantic_search_enabled: bool,
    /// llama.cpp build for the built-in runtime: `auto`, `cuda`, `vulkan` or `cpu`.
    /// CUDA is opt-in while native NVIDIA validation is pending.
    pub llama_backend: String,
}

fn default_official_notes_enabled() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch_at_login: false,
            run_in_tray: true,
            app_theme: AppTheme::System,
            app_language: "zh-Hans".into(),
            check_for_updates: true,
            onboarding_completed: false,
            getting_started_dismissed: false,
            official_notes_enabled: true,
            local_notes_enabled: false,

            stop_debounce_seconds: 15.0,
            record_system_audio: false,
            microphone_device: String::new(),
            auto_transcribe: true,
            keep_recorded_audio: false,
            auto_summarize: true,
            note_template: NoteTemplate::Meeting,
            summary_language: "match".into(),
            multi_speaker_diarization: true,
            microphone_is_user: true,
            suggest_action_completion: true,
            generation_budget_preset: GenerationBudget::Standard,
            meeting_note_export_enabled: false,
            meeting_note_export_folder: String::new(),
            meeting_note_export_format: ExportFormat::Markdown,
            meeting_note_export_includes_transcript: true,

            day_digest_auto_enabled: true,
            day_digest_hour: 18,
            day_digest_custom_prompt: String::new(),
            coding_agent_evidence_enabled: true,
            coding_agent_reads_claude_code: true,
            coding_agent_reads_codex: true,

            retention_days: 14,
            keep_ocr_text_forever: false,
            approved_remote_inference_origins: Vec::new(),

            transcription_model: "qwen3-asr-0.6b".into(),
            transcription_language: "auto".into(),
            live_translation: true,
            live_source_language: "zh".into(),
            live_target_language: "en".into(),
            model_source: ModelSource::Official,
            transcription_config: TranscriptionConfig {
                default: TranscriptionProviderConfig::Local {
                    model: "qwen3-asr-0.6b".into(),
                    use_gpu: true,
                },
            },
            remote_transcription_config: None,
            transcription_prompt: String::new(),
            auto_transcription_vocabulary: true,
            summarizer_backend: SummarizerBackend::BuiltIn,
            built_in_model_id: "qwen3.5-4b".into(),
            ask_model_backend: SummarizerBackend::BuiltIn,
            ask_built_in_model_id: "qwen3.5-4b".into(),
            ask_ollama_model: String::new(),
            ask_openai_model: String::new(),
            ask_claude_plan_model: String::new(),
            ask_codex_model: String::new(),
            ask_reasoning_level: ReasoningLevel::Automatic,
            ollama_base_url: "http://localhost:11434".into(),
            ollama_model: String::new(),
            openai_base_url: "http://localhost:1234/v1".into(),
            openai_model: String::new(),
            codex_model: String::new(),
            open_router_data_policy: OpenRouterDataPolicy::PrivateOnly,
            claude_plan_model: String::new(),
            think_reasoning_level: ReasoningLevel::Automatic,
            agent_reasoning_level: None,
            semantic_search_enabled: true,
            llama_backend: "auto".into(),
        }
    }
}

impl Settings {
    /// Loads settings, falling back to defaults for anything missing or unreadable.
    /// A field with the wrong type falls back on its own; the rest still load.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let had_legacy_text_size = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| {
                value
                    .as_object()
                    .map(|object| object.contains_key("textSize"))
            })
            .unwrap_or(false);
        let mut settings = match serde_json::from_slice::<Settings>(&bytes) {
            Ok(settings) => settings,
            Err(_) => Self::load_field_by_field(&bytes),
        };
        if !settings.official_notes_enabled && !settings.local_notes_enabled {
            settings.official_notes_enabled = true;
        }
        if had_legacy_text_size {
            if let Err(error) = settings.save(path) {
                log::warn!("settings.json: could not remove legacy textSize: {error}");
            }
        }
        settings
    }

    fn load_field_by_field(bytes: &[u8]) -> Self {
        let Ok(serde_json::Value::Object(stored)) =
            serde_json::from_slice::<serde_json::Value>(bytes)
        else {
            return Self::default();
        };
        let serde_json::Value::Object(mut merged) =
            serde_json::to_value(Self::default()).expect("settings serialize")
        else {
            return Self::default();
        };
        for (key, value) in stored {
            if !merged.contains_key(&key) {
                continue;
            }
            let mut candidate = merged.clone();
            candidate.insert(key.clone(), value.clone());
            if serde_json::from_value::<Settings>(serde_json::Value::Object(candidate)).is_ok() {
                merged.insert(key, value);
            } else {
                log::warn!("settings.json: ignoring unreadable value for {key}");
            }
        }
        serde_json::from_value(serde_json::Value::Object(merged)).unwrap_or_default()
    }

    /// Writes atomically (temp file + rename), pretty-printed.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        crate::library::write_atomic(path, &json)
    }

    /// The level Agent Mode uses: its own choice, else Think's.
    pub fn effective_agent_reasoning_level(&self) -> ReasoningLevel {
        self.agent_reasoning_level
            .unwrap_or(self.think_reasoning_level)
    }

    /// Whether the selected Think backend avoids sending inference to a remote service.
    pub fn think_is_local(&self) -> bool {
        match self.summarizer_backend {
            SummarizerBackend::BuiltIn => true,
            SummarizerBackend::Ollama => crate::access::is_loopback_url(&self.ollama_base_url),
            SummarizerBackend::OpenAICompatible => {
                crate::access::is_loopback_url(&self.openai_base_url)
            }
            SummarizerBackend::ClaudePlan | SummarizerBackend::CodexConfig => false,
        }
    }

    /// External meeting access follows the selected Think or Global Ask model.
    pub fn external_agent_meetings_access_enabled(&self) -> bool {
        fn selected(backend: SummarizerBackend, model: &str) -> bool {
            match backend {
                SummarizerBackend::BuiltIn | SummarizerBackend::OpenAICompatible => {
                    !model.trim().is_empty()
                }
                // Ollama may use its first installed model; Claude has a default alias.
                SummarizerBackend::Ollama | SummarizerBackend::ClaudePlan => true,
                SummarizerBackend::CodexConfig => true,
            }
        }

        let think_model = match self.summarizer_backend {
            SummarizerBackend::BuiltIn => &self.built_in_model_id,
            SummarizerBackend::Ollama => &self.ollama_model,
            SummarizerBackend::OpenAICompatible => &self.openai_model,
            SummarizerBackend::ClaudePlan => &self.claude_plan_model,
            SummarizerBackend::CodexConfig => "codex",
        };
        let ask_model = match self.ask_model_backend {
            SummarizerBackend::BuiltIn => {
                nonempty_or(&self.ask_built_in_model_id, &self.built_in_model_id)
            }
            SummarizerBackend::Ollama => nonempty_or(&self.ask_ollama_model, &self.ollama_model),
            SummarizerBackend::OpenAICompatible => {
                nonempty_or(&self.ask_openai_model, &self.openai_model)
            }
            SummarizerBackend::ClaudePlan => {
                nonempty_or(&self.ask_claude_plan_model, &self.claude_plan_model)
            }
            SummarizerBackend::CodexConfig => "codex",
        };
        selected(self.summarizer_backend, think_model)
            || selected(self.ask_model_backend, ask_model)
    }

    /// The subscription plan Think runs on, if any.
    pub fn think_plan(&self) -> Option<SubscriptionPlan> {
        SubscriptionPlan::for_backend(self.summarizer_backend)
    }
}

fn nonempty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

pub fn split_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppTheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteTemplate {
    #[default]
    Meeting,
    Lecture,
    StudyGuide,
    Podcast,
    Freeform,
}

impl NoteTemplate {
    pub const ALL: [NoteTemplate; 5] = [
        Self::Meeting,
        Self::Lecture,
        Self::StudyGuide,
        Self::Podcast,
        Self::Freeform,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Meeting => "Meeting",
            Self::Lecture => "Lecture",
            Self::StudyGuide => "Study guide",
            Self::Podcast => "Podcast / interview",
            Self::Freeform => "Free-form",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GenerationBudget {
    Conservative,
    #[default]
    Standard,
    Generous,
    Unlimited,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ExportFormat {
    #[default]
    Markdown,
    Obsidian,
    Logseq,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SummarizerBackend {
    #[default]
    #[serde(rename = "Built-in (no setup)")]
    BuiltIn,
    #[serde(rename = "Ollama")]
    Ollama,
    #[serde(rename = "OpenAI-compatible server")]
    OpenAICompatible,
    /// The user's Claude plan through their own Claude Code installation.
    #[serde(rename = "Claude plan")]
    ClaudePlan,
    /// The active provider in the local Codex CLI configuration.
    #[serde(rename = "Codex configuration")]
    CodexConfig,
}

impl SummarizerBackend {
    pub const ALL: [SummarizerBackend; 5] = [
        Self::BuiltIn,
        Self::Ollama,
        Self::OpenAICompatible,
        Self::ClaudePlan,
        Self::CodexConfig,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::BuiltIn => "Built-in (no setup)",
            Self::Ollama => "Ollama",
            Self::OpenAICompatible => "OpenAI-compatible server",
            Self::ClaudePlan => "Claude plan",
            Self::CodexConfig => "Codex configuration",
        }
    }
}

/// Think backends that run on the user's subscription instead of an API key.
///
/// Selecting this backend for Think or Global Ask authorizes that feature to
/// send its context to the plan provider. Configuring an API endpoint does not
/// select a plan; these run under different provider terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SubscriptionPlan {
    Claude,
}

impl SubscriptionPlan {
    pub const ALL: [SubscriptionPlan; 1] = [Self::Claude];

    pub fn for_backend(backend: SummarizerBackend) -> Option<Self> {
        match backend {
            SummarizerBackend::ClaudePlan => Some(Self::Claude),
            SummarizerBackend::BuiltIn
            | SummarizerBackend::Ollama
            | SummarizerBackend::OpenAICompatible
            | SummarizerBackend::CodexConfig => None,
        }
    }

    pub fn backend(self) -> SummarizerBackend {
        match self {
            Self::Claude => SummarizerBackend::ClaudePlan,
        }
    }

    /// "Claude plan".
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude plan",
        }
    }

    pub fn provider_name(self) -> &'static str {
        match self {
            Self::Claude => "Anthropic",
        }
    }

    /// Where Think content goes. Claude requests travel through the user's
    /// own Claude Code installation, which sends them to Anthropic.
    pub fn destination_host(self) -> &'static str {
        match self {
            Self::Claude => "api.anthropic.com",
        }
    }

    /// The approval entry, the same string the Mac stores.
    pub fn consent_key(self) -> &'static str {
        match self {
            Self::Claude => "claude-plan://api.anthropic.com",
        }
    }

    /// The provider's own page for checking and capping plan usage.
    pub fn manage_usage_url(self) -> &'static str {
        match self {
            Self::Claude => "https://claude.ai/settings/usage",
        }
    }

    pub fn is_approved(self, settings: &Settings) -> bool {
        settings.summarizer_backend == self.backend()
            || settings.ask_model_backend == self.backend()
            || settings
                .approved_remote_inference_origins
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(self.consent_key()))
    }

    /// Approves or revokes this plan, leaving every other entry alone.
    pub fn set_approved(self, settings: &mut Settings, approved: bool) {
        settings
            .approved_remote_inference_origins
            .retain(|entry| !entry.eq_ignore_ascii_case(self.consent_key()));
        if approved {
            settings
                .approved_remote_inference_origins
                .push(self.consent_key().to_string());
        }
    }

    pub fn model(self, settings: &Settings) -> &str {
        match self {
            Self::Claude => settings.claude_plan_model.trim(),
        }
    }

    /// Why Think cannot use this plan yet (`SubscriptionPlanError`).
    pub fn approval_required_message(self) -> String {
        format!(
            "Select the {} model under Settings → Models before Think can send context to {}.",
            self.title(),
            self.provider_name(),
        )
    }
}

/// OpenRouter's request-level provider preference (`OpenRouterDataPolicy`).
/// Account, API-key, workspace and guardrail filters apply after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenRouterDataPolicy {
    /// Only providers that do not collect inference data.
    #[default]
    PrivateOnly,
    /// Whatever the OpenRouter account, key, workspace or guardrail allows.
    AccountPolicy,
}

impl OpenRouterDataPolicy {
    pub const ALL: [OpenRouterDataPolicy; 2] = [Self::PrivateOnly, Self::AccountPolicy];

    /// `provider.data_collection` on every OpenRouter request.
    pub fn data_collection(self) -> &'static str {
        match self {
            Self::PrivateOnly => "deny",
            Self::AccountPolicy => "allow",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PrivateOnly => "Private endpoints only (Recommended)",
            Self::AccountPolicy => "Follow my OpenRouter privacy settings",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningLevel {
    #[default]
    Automatic,
    Off,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl ReasoningLevel {
    /// Thinking budget in tokens; `None` lets the task decide.
    pub fn budget_tokens(self) -> Option<u32> {
        match self {
            Self::Automatic => None,
            Self::Off => Some(0),
            Self::Minimal => Some(256),
            Self::Low => Some(512),
            Self::Medium => Some(4096),
            Self::High => Some(8192),
            Self::Xhigh => Some(16_384),
            Self::Max => Some(24_576),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_round_trip() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Settings::default());
        assert!(json.contains("\"builtInModelID\":\"qwen3.5-4b\""));
    }

    #[test]
    fn external_meeting_access_follows_selected_models() {
        let mut settings = Settings::default();
        assert!(settings.external_agent_meetings_access_enabled());

        settings.summarizer_backend = SummarizerBackend::OpenAICompatible;
        settings.openai_model.clear();
        settings.ask_built_in_model_id.clear();
        assert!(settings.external_agent_meetings_access_enabled());
        settings.built_in_model_id.clear();
        assert!(!settings.external_agent_meetings_access_enabled());

        settings.ask_model_backend = SummarizerBackend::ClaudePlan;
        assert!(settings.external_agent_meetings_access_enabled());

        settings.ask_model_backend = SummarizerBackend::OpenAICompatible;
        settings.ask_openai_model.clear();
        settings.openai_model.clear();
        assert!(!settings.external_agent_meetings_access_enabled());
        settings.ask_openai_model = "ask-model".into();
        assert!(settings.external_agent_meetings_access_enabled());
    }

    #[test]
    fn provider_choices_round_trip_with_the_mac_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // As the Mac writes them, beside keys this port does not know.
        std::fs::write(
            &path,
            r#"{"summarizerBackend":"Claude plan","claudePlanModel":"sonnet","openRouterDataPolicy":"accountPolicy","approvedRemoteInferenceOrigins":["claude-plan://api.anthropic.com"],"diarizationModel":"nemotron3"}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.summarizer_backend, SummarizerBackend::ClaudePlan);
        assert_eq!(settings.claude_plan_model, "sonnet");
        assert_eq!(
            settings.open_router_data_policy,
            OpenRouterDataPolicy::AccountPolicy
        );
        assert_eq!(settings.think_plan(), Some(SubscriptionPlan::Claude));
        assert!(!settings.think_is_local());
        assert!(SubscriptionPlan::Claude.is_approved(&settings));
        settings.save(&path).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["summarizerBackend"], "Claude plan");
        assert_eq!(saved["claudePlanModel"], "sonnet");
        assert_eq!(saved["openRouterDataPolicy"], "accountPolicy");

        // New installs use only the current provider names.
        let fresh = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(fresh["openRouterDataPolicy"], "privateOnly");
        assert_eq!(
            Settings::default()
                .open_router_data_policy
                .data_collection(),
            "deny"
        );
        std::fs::write(&path, r#"{"openRouterDataPolicy":"sometimes"}"#).unwrap();
        assert_eq!(
            Settings::load(&path).open_router_data_policy,
            OpenRouterDataPolicy::PrivateOnly
        );
    }

    #[test]
    fn plan_approval_is_its_own_entry() {
        let mut settings = Settings::default();
        for plan in SubscriptionPlan::ALL {
            assert_eq!(SubscriptionPlan::for_backend(plan.backend()), Some(plan));
        }
    }

    #[test]
    fn selecting_a_plan_model_authorizes_its_context_origin() {
        let mut settings = Settings::default();
        settings.summarizer_backend = SummarizerBackend::ClaudePlan;
        assert!(SubscriptionPlan::Claude.is_approved(&settings));
    }

    #[test]
    fn a_bad_field_does_not_reset_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"retentionDays": "fourteen", "dayDigestHour": 9}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.retention_days, 14);
        assert_eq!(settings.day_digest_hour, 9);
    }

    #[test]
    fn load_removes_legacy_text_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"textSize":"largest","appTheme":"dark"}"#).unwrap();

        let settings = Settings::load(&path);
        assert_eq!(settings.app_theme, AppTheme::Dark);
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved.get("textSize").is_none());
    }

    #[test]
    fn official_notes_are_enabled_by_default_and_local_notes_are_opt_in() {
        let settings = Settings::default();
        assert!(settings.official_notes_enabled);
        assert!(!settings.local_notes_enabled);

        let value = serde_json::to_value(settings).unwrap();
        assert_eq!(value["officialNotesEnabled"], true);
        assert_eq!(value["localNotesEnabled"], false);

        let mut old_settings = value;
        old_settings
            .as_object_mut()
            .unwrap()
            .remove("officialNotesEnabled");
        old_settings
            .as_object_mut()
            .unwrap()
            .remove("localNotesEnabled");
        let restored: Settings = serde_json::from_value(old_settings).unwrap();
        assert!(restored.official_notes_enabled);
        assert!(!restored.local_notes_enabled);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"officialNotesEnabled":false,"localNotesEnabled":false}"#,
        )
        .unwrap();
        let recovered = Settings::load(&path);
        assert!(recovered.official_notes_enabled);
        assert!(!recovered.local_notes_enabled);
    }

    #[test]
    fn interface_language_survives_an_existing_library_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // The same preference key is used by the macOS app. Changing the
        // interface must not change the language of generated meeting notes,
        // shortcuts or any capture/consent choice.
        std::fs::write(
            &path,
            r#"{"appLanguage":"sr-Latn","summaryLanguage":"de","recordSystemAudio":false}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        settings.save(&path).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["appLanguage"], "sr-Latn");
        assert_eq!(saved["summaryLanguage"], "de");
        assert_eq!(saved["recordSystemAudio"], false);

        std::fs::write(&path, r#"{"summaryLanguage":"ja"}"#).unwrap();
        let older = Settings::load(&path);
        let upgraded = serde_json::to_value(&older).unwrap();
        assert_eq!(upgraded["appLanguage"], "zh-Hans");
        assert_eq!(upgraded["summaryLanguage"], "ja");
        assert_eq!(
            Settings::load(&path),
            older,
            "loading does not rewrite an older library"
        );
    }
}
