//! `settings.json` in the library root.
//!
//! Keys follow the macOS `AppSettings` blob where the setting exists on both
//! platforms. Decoding is tolerant: a missing or unreadable key takes its
//! default, so older or newer files always load.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RemoteTranscriptionProvider {
    // Legacy saved configurations did not authorize live streaming.
    Deepgram,
    DeepgramLive,
    GroqLive,
    // Read old settings so the retired provider can be removed on load.
    R2t2Live,
    #[serde(alias = "Groq")]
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

fn transcription_base_url(config: &TranscriptionProviderConfig) -> &str {
    match config {
        TranscriptionProviderConfig::Local { .. } => "",
        TranscriptionProviderConfig::Remote { base_url, .. } => base_url,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlobalAskMode {
    Sqlite,
    #[default]
    Wiki,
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
    /// Main window size in logical pixels; absent uses the configured default.
    pub window_size: Option<[u32; 2]>,
    /// Interface only; compatible with macOS's appLanguage preference.
    pub app_language: String,
    pub check_for_updates: bool,
    pub onboarding_completed: bool,
    pub getting_started_dismissed: bool,
    // Audio notes
    pub record_system_audio: bool,
    /// Empty means the system default input.
    pub microphone_device: String,
    pub auto_transcribe: bool,
    pub auto_summarize: bool,
    pub note_template: NoteTemplate,
    /// `match`, a language code, or `custom:<name>`.
    pub summary_language: String,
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
    pub keep_screen_text_forever: bool,

    // Models
    pub transcription_model: String,
    pub transcription_language: String,
    /// Use Apple Speech for the local live socket while retaining the file transcription model.
    pub apple_live_transcription: bool,
    pub r2t2_live_transcription: bool,
    pub lfm3_live_transcription: bool,
    /// Live transcription page: translate as you speak (翻译 switch).
    pub live_translation: bool,
    /// Live transcription language pair (🇨🇳 → 🇺🇸 is "zh" → "en").
    pub live_source_language: String,
    pub live_target_language: String,
    /// Dedicated local translation model, independent of the summary provider.
    pub translation_model_id: String,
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
    pub ask_reasoning_level: ReasoningLevel,
    pub global_ask_mode: GlobalAskMode,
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

impl Default for Settings {
    fn default() -> Self {
        Self {
            launch_at_login: false,
            run_in_tray: true,
            app_theme: AppTheme::System,
            window_size: None,
            app_language: "zh-Hans".into(),
            check_for_updates: true,
            onboarding_completed: false,
            getting_started_dismissed: false,

            record_system_audio: false,
            microphone_device: String::new(),
            auto_transcribe: true,
            auto_summarize: true,
            note_template: NoteTemplate::Freeform,
            summary_language: "match".into(),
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
            keep_screen_text_forever: false,

            transcription_model: "qwen3-asr-0.6b".into(),
            transcription_language: "auto".into(),
            apple_live_transcription: false,
            r2t2_live_transcription: false,
            lfm3_live_transcription: false,
            live_translation: true,
            live_source_language: "zh".into(),
            live_target_language: "en".into(),
            translation_model_id: "hy-mt2-1.8b-q4".into(),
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
            ask_reasoning_level: ReasoningLevel::Automatic,
            global_ask_mode: GlobalAskMode::Wiki,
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
    /// Strictly validates an imported settings object and merges its fields
    /// over the current settings. Unknown keys are rejected instead of lost.
    pub fn import_json(bytes: &[u8], current: &Self) -> anyhow::Result<(Self, Vec<String>)> {
        anyhow::ensure!(
            bytes.len() <= 1024 * 1024,
            "Settings file is larger than 1 MiB."
        );
        let serde_json::Value::Object(imported) = serde_json::from_slice(bytes)? else {
            anyhow::bail!("Settings file must contain a JSON object.");
        };
        let serde_json::Value::Object(mut merged) = serde_json::to_value(current)? else {
            anyhow::bail!("Current settings could not be serialized.");
        };
        for (key, value) in imported {
            anyhow::ensure!(merged.contains_key(&key), "Unknown setting: {key}");
            merged.insert(key, value);
        }
        let imported: Self = serde_json::from_value(serde_json::Value::Object(merged.clone()))?;
        imported.validate_import()?;
        let serde_json::Value::Object(current) = serde_json::to_value(current)? else {
            unreachable!();
        };
        let changed = merged
            .iter()
            .filter(|(key, value)| current.get(*key) != Some(*value))
            .map(|(key, _)| key.clone())
            .collect();
        Ok((imported, changed))
    }

    fn validate_import(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (1..=90).contains(&self.retention_days),
            "Retention must be between 1 and 90 days."
        );
        anyhow::ensure!(
            self.day_digest_hour < 24,
            "Digest hour must be between 0 and 23."
        );
        anyhow::ensure!(
            !self.app_language.trim().is_empty() && self.app_language.len() <= 32,
            "Application language preference is invalid."
        );
        anyhow::ensure!(
            matches!(
                self.llama_backend.as_str(),
                "auto" | "cuda" | "vulkan" | "cpu"
            ),
            "Unsupported llama.cpp backend."
        );
        for url in [
            self.openai_base_url.as_str(),
            self.ollama_base_url.as_str(),
            transcription_base_url(&self.transcription_config.default),
        ] {
            if !url.trim().is_empty() {
                validate_import_endpoint(url)?;
            }
        }
        if let Some(config) = self.remote_transcription_config.as_ref() {
            let url = transcription_base_url(config);
            if !url.trim().is_empty() {
                validate_import_endpoint(url)?;
            }
        }
        Ok(())
    }

    /// Loads settings, falling back to defaults for anything missing or unreadable.
    /// A field with the wrong type falls back on its own; the rest still load.
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else {
            return Self::default();
        };
        let had_removed_settings = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| {
                value.as_object().map(|object| {
                    [
                        "textSize",
                        "officialNotesEnabled",
                        "localNotesEnabled",
                        "stopDebounceSeconds",
                        "keepRecordedAudio",
                        "multiSpeakerDiarization",
                        "microphoneIsUser",
                    ]
                    .iter()
                    .any(|key| object.contains_key(*key))
                })
            })
            .unwrap_or(false);
        let mut settings = match serde_json::from_slice::<Settings>(&bytes) {
            Ok(settings) => settings,
            Err(_) => Self::load_field_by_field(&bytes),
        };
        if settings.window_size == Some([1024, 680]) {
            settings.window_size = None;
        }
        // NLLB was removed from the desktop app. Reset an old selection to
        // the current local translation model instead of showing a retired id.
        let retired_translation = settings.translation_model_id.starts_with("nllb-");
        if retired_translation {
            settings.translation_model_id = Self::default().translation_model_id;
        }
        let retired = |config: &TranscriptionProviderConfig| {
            matches!(
                config,
                TranscriptionProviderConfig::Remote {
                    provider: RemoteTranscriptionProvider::R2t2Live,
                    ..
                }
            )
        };
        let retired_active = retired(&settings.transcription_config.default);
        let retired_saved = settings
            .remote_transcription_config
            .as_ref()
            .is_some_and(retired);
        if retired_active {
            settings.transcription_config.default = TranscriptionProviderConfig::Local {
                model: settings.transcription_model.clone(),
                use_gpu: true,
            };
            if settings.model_source == ModelSource::Remote {
                settings.model_source = ModelSource::Local;
            }
        }
        if retired_saved {
            settings.remote_transcription_config = None;
        }
        if (had_removed_settings || retired_translation || retired_active || retired_saved)
            && let Err(error) = settings.save(path)
        {
            log::warn!("settings.json: could not remove obsolete settings: {error}");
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

    /// External meeting access follows the configured text model.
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
        selected(self.summarizer_backend, think_model)
    }

    /// The subscription plan Think runs on, if any.
    pub fn think_plan(&self) -> Option<SubscriptionPlan> {
        SubscriptionPlan::for_backend(self.summarizer_backend)
    }
}

fn validate_import_endpoint(value: &str) -> anyhow::Result<()> {
    let origin = crate::access::origin_of(value);
    let scheme = value.split_once("://").map(|(scheme, _)| scheme);
    let authority = value
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default());
    anyhow::ensure!(
        matches!(scheme, Some("http" | "https"))
            && origin.is_some()
            && !authority.unwrap_or_default().contains('@')
            && crate::access::remote_endpoint_block_reason(value).is_none(),
        "Configured model endpoints must be valid HTTP(S) URLs without embedded credentials, and public endpoints must use HTTPS."
    );
    Ok(())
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

    /// The provider's own page for checking and capping plan usage.
    pub fn manage_usage_url(self) -> &'static str {
        match self {
            Self::Claude => "https://claude.ai/settings/usage",
        }
    }

    pub fn model(self, settings: &Settings) -> &str {
        match self {
            Self::Claude => settings.claude_plan_model.trim(),
        }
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
    fn settings_import_merges_known_fields_and_reports_changes() {
        let current = Settings {
            app_language: "en".into(),
            day_digest_hour: 9,
            ..Settings::default()
        };
        let (imported, changed) =
            Settings::import_json(br#"{"appTheme":"dark","retentionDays":30}"#, &current).unwrap();
        assert_eq!(imported.app_theme, AppTheme::Dark);
        assert_eq!(imported.retention_days, 30);
        assert_eq!(imported.app_language, "en");
        assert_eq!(imported.day_digest_hour, 9);
        assert_eq!(changed, ["appTheme", "retentionDays"]);
    }

    #[test]
    fn settings_import_rejects_unknown_invalid_and_unsafe_values() {
        let current = Settings::default();
        for bytes in [
            br#"{"unknownSetting":true}"#.as_slice(),
            br#"{"retentionDays":0}"#.as_slice(),
            br#"{"dayDigestHour":24}"#.as_slice(),
            br#"{"llamaBackend":"mystery"}"#.as_slice(),
            br#"{"openAIBaseURL":"http://public.example/v1"}"#.as_slice(),
            br#"{"openAIBaseURL":"https://user:password@example.com/v1"}"#.as_slice(),
        ] {
            assert!(Settings::import_json(bytes, &current).is_err());
        }
        assert!(Settings::import_json(&vec![b' '; 1024 * 1024 + 1], &current).is_err());
    }

    #[test]
    fn translation_model_upgrade_preserves_summary_and_remote_configuration() {
        let mut expected = Settings {
            built_in_model_id: "qwen3.5-2b".into(),
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            openai_model: "remote-summary".into(),
            ..Default::default()
        };
        let mut old = serde_json::to_value(&expected).unwrap();
        old.as_object_mut().unwrap().remove("translationModelId");
        let restored: Settings = serde_json::from_value(old).unwrap();
        assert_eq!(restored, expected);
        expected.translation_model_id = "future-translation-model".into();
        let round_trip: Settings =
            serde_json::from_slice(&serde_json::to_vec(&expected).unwrap()).unwrap();
        assert_eq!(round_trip, expected);
    }

    #[test]
    fn removed_note_visibility_settings_are_deleted_without_changing_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut stored = serde_json::to_value(Settings::default()).unwrap();
        stored["officialNotesEnabled"] = false.into();
        stored["localNotesEnabled"] = false.into();
        std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings, Settings::default());
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(saved.get("officialNotesEnabled").is_none());
        assert!(saved.get("localNotesEnabled").is_none());
    }

    #[test]
    fn retired_audio_options_are_removed_without_resetting_other_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"keepRecordedAudio":false,"multiSpeakerDiarization":false,"microphoneIsUser":true,"stopDebounceSeconds":60,"noteTemplate":"meeting","autoTranscribe":false}"#,
        )
        .unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.note_template, NoteTemplate::Meeting);
        assert!(!settings.auto_transcribe);
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        for key in [
            "keepRecordedAudio",
            "multiSpeakerDiarization",
            "microphoneIsUser",
            "stopDebounceSeconds",
        ] {
            assert!(stored.get(key).is_none(), "{key}");
        }
    }

    #[test]
    fn removed_nllb_translation_selection_falls_back_to_the_default_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{"translationModelId":"nllb-200-600m-int8"}"#).unwrap();
        let settings = Settings::load(&path);
        assert_eq!(
            settings.translation_model_id,
            Settings::default().translation_model_id
        );
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(
            saved["translationModelId"],
            Settings::default().translation_model_id
        );
    }

    #[test]
    fn old_groq_settings_do_not_enable_deepgram_live() {
        let settings: Settings = serde_json::from_str(r#"{"modelSource":"remote","autoSummarize":false,"transcriptionConfig":{"default":{"provider":"remote","service":"Groq","model":"whisper-large-v3","base_url":"https://api.groq.com/openai/v1"}}}"#).unwrap();
        assert!(!settings.auto_summarize);
        assert!(matches!(
            settings.transcription_config.default,
            TranscriptionProviderConfig::Remote {
                provider: RemoteTranscriptionProvider::Generic,
                ..
            }
        ));
    }

    #[test]
    fn defaults_round_trip() {
        let json = serde_json::to_string(&Settings::default()).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Settings::default());
        assert!(json.contains("\"builtInModelID\":\"qwen3.5-4b\""));
        assert!(json.contains("\"globalAskMode\":\"wiki\""));
        let old: Settings = serde_json::from_str(r#"{"builtInModelID":"old"}"#).unwrap();
        assert_eq!(old.global_ask_mode, GlobalAskMode::Wiki);
    }

    #[test]
    fn external_meeting_access_follows_selected_models() {
        let mut settings = Settings::default();
        assert!(settings.external_agent_meetings_access_enabled());

        settings.summarizer_backend = SummarizerBackend::OpenAICompatible;
        settings.openai_model.clear();
        assert!(!settings.external_agent_meetings_access_enabled());
        settings.built_in_model_id.clear();
        assert!(!settings.external_agent_meetings_access_enabled());

        settings.openai_model.clear();
        assert!(!settings.external_agent_meetings_access_enabled());
        settings.openai_model = "ask-model".into();
        assert!(settings.external_agent_meetings_access_enabled());
    }

    #[test]
    fn provider_choices_round_trip_with_the_mac_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // As the Mac writes them, beside keys this port does not know.
        std::fs::write(
            &path,
            r#"{"summarizerBackend":"Claude plan","claudePlanModel":"sonnet","openRouterDataPolicy":"accountPolicy","diarizationModel":"nemotron3"}"#,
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
    fn plan_backend_round_trips() {
        for plan in SubscriptionPlan::ALL {
            assert_eq!(SubscriptionPlan::for_backend(plan.backend()), Some(plan));
        }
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
    fn retired_r2t2_server_returns_to_the_saved_local_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let remote = TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::R2t2Live,
            model: "Confucius4-R2T2".into(),
            base_url: "ws://127.0.0.1:8272/asr_stream_api_v1".into(),
        };
        let settings = Settings {
            model_source: ModelSource::Remote,
            transcription_model: "sensevoice".into(),
            transcription_config: TranscriptionConfig {
                default: remote.clone(),
            },
            remote_transcription_config: Some(remote),
            r2t2_live_transcription: true,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.model_source, ModelSource::Local);
        assert_eq!(
            loaded.transcription_config.default,
            TranscriptionProviderConfig::Local {
                model: "sensevoice".into(),
                use_gpu: true,
            }
        );
        assert!(loaded.r2t2_live_transcription);
        assert_eq!(loaded.remote_transcription_config, None);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("R2t2Live"));
    }

    #[test]
    fn retired_window_size_follows_config_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for (stored, expected) in [("[1024,680]", None), ("[1440,900]", Some([1440, 900]))] {
            std::fs::write(&path, format!(r#"{{"windowSize":{stored}}}"#)).unwrap();
            assert_eq!(Settings::load(&path).window_size, expected);
        }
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
