//! Models (`ModelsView.swift`, `ModelStackOverviewView.swift`,
//! `ModelConnectionsView.swift`): the Transcribe and Think models
//! roles, remote servers, storage, the processing budget and server
//! connections.
//!
//! Names and sizes come from the catalogs: `getnotic_ai::catalog` for text
//! models, `getnotic_speech::models` for speech, `getnotic_ai::runtime` for
//! the llama.cpp binaries.

use crate::i18n::h_flex;
use getnotic_core::Settings;
use getnotic_core::settings::{
    GenerationBudget, ModelSource, RemoteTranscriptionProvider, SubscriptionPlan,
    SummarizerBackend, TranscriptionProviderConfig,
};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{Disableable as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};

use super::{Section, SettingsPage};
use crate::state::{AppData, AppEvent, DownloadProgress};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico, settings_row};

/// A picker entry: label, whether it is current, and how to select it.
type ModelChoice = (SharedString, bool, Box<dyn Fn(&mut Settings)>);

fn local_text_model_choices(settings: &Settings, translation: bool) -> Vec<ModelChoice> {
    let mut choices: Vec<ModelChoice> = getnotic_ai::catalog::catalog()
        .iter()
        .filter(|model| {
            if translation {
                model.kind == getnotic_ai::ModelKind::Translation
            } else {
                model.kind == getnotic_ai::ModelKind::Text && model.think
            }
        })
        .map(|model| (model.id, model.display_name, model.size_bytes))
        .map(|(id, name, bytes)| {
            (
                SharedString::from(format!("{} · {}", name, size_label(bytes))),
                (if translation {
                    &settings.translation_model_id
                } else {
                    &settings.built_in_model_id
                }) == id,
                Box::new(move |s: &mut Settings| {
                    if translation {
                        s.translation_model_id = id.into();
                    } else {
                        s.built_in_model_id = id.into();
                    }
                }) as Box<dyn Fn(&mut Settings)>,
            )
        })
        .collect();
    if translation && getnotic_engine::apple_language_available(false) {
        let id = getnotic_engine::APPLE_TRANSLATION;
        choices.push((
            model_name(id).into(),
            settings.translation_model_id == id,
            Box::new(move |s| s.translation_model_id = id.into()),
        ));
    }
    choices
}

/// The engine's id for the llama.cpp binaries (`getnotic_engine` `RUNTIME_ID`).
pub const RUNTIME_ID: &str = "llama-runtime";

fn downloading_progress(
    needs: &[String],
    downloads: &std::collections::HashMap<String, DownloadProgress>,
) -> Option<f32> {
    needs
        .iter()
        .filter_map(|id| downloads.get(id))
        .find(|d| d.error.is_none())
        .map(|d| d.fraction())
}

fn configured_speech_model(settings: &Settings) -> Option<String> {
    match &settings.transcription_config.default {
        TranscriptionProviderConfig::Local { model, .. } => Some(model.clone()),
        TranscriptionProviderConfig::Remote { .. } => None,
    }
}

fn configured_speech_label(settings: &Settings) -> String {
    match &settings.transcription_config.default {
        TranscriptionProviderConfig::Local { model, .. } => model_name(model),
        TranscriptionProviderConfig::Remote {
            model, base_url, ..
        } => {
            if model.is_empty() {
                base_url.clone()
            } else {
                format!("{} · {}", model, base_url)
            }
        }
    }
}

pub(crate) fn set_local_speech_model(settings: &mut Settings, model: &str) {
    settings.apple_live_transcription = false;
    settings.r2t2_live_transcription = false;
    settings.lfm3_live_transcription = false;
    if let TranscriptionProviderConfig::Remote { .. } = settings.transcription_config.default {
        settings.remote_transcription_config = Some(settings.transcription_config.default.clone());
    }
    settings.transcription_config.default = TranscriptionProviderConfig::Local {
        model: model.to_string(),
        use_gpu: true,
    };
    settings.transcription_model = model.to_string();
    settings.model_source = ModelSource::Local;
}

fn is_remote_speech(settings: &Settings) -> bool {
    matches!(
        settings.transcription_config.default,
        TranscriptionProviderConfig::Remote { .. }
    )
}

fn remote_speech_config(settings: &Settings) -> TranscriptionProviderConfig {
    let supported = |config: &TranscriptionProviderConfig| {
        matches!(
            config,
            TranscriptionProviderConfig::Remote {
                provider: RemoteTranscriptionProvider::Deepgram
                    | RemoteTranscriptionProvider::DeepgramLive
                    | RemoteTranscriptionProvider::GroqLive,
                ..
            }
        )
    };
    settings
        .remote_transcription_config
        .clone()
        .filter(supported)
        .or_else(|| {
            supported(&settings.transcription_config.default)
                .then(|| settings.transcription_config.default.clone())
        })
        .unwrap_or_else(|| TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::Deepgram,
            model: "nova-3".into(),
            base_url: "https://api.deepgram.com".into(),
        })
}

const LIVE_PROVIDERS: [RemoteTranscriptionProvider; 2] = [
    RemoteTranscriptionProvider::DeepgramLive,
    RemoteTranscriptionProvider::GroqLive,
];

fn live_provider(config: &TranscriptionProviderConfig) -> RemoteTranscriptionProvider {
    match config {
        TranscriptionProviderConfig::Remote { provider, .. }
            if LIVE_PROVIDERS.contains(provider) =>
        {
            *provider
        }
        _ => RemoteTranscriptionProvider::DeepgramLive,
    }
}

fn transcription_config_url(config: &TranscriptionProviderConfig) -> &str {
    match config {
        TranscriptionProviderConfig::Remote { base_url, .. } => base_url,
        _ => "https://api.deepgram.com",
    }
}

fn transcription_config_model(config: &TranscriptionProviderConfig) -> &str {
    match config {
        TranscriptionProviderConfig::Remote { model, .. } => model,
        _ => "nova-3",
    }
}

/// Display name of a speech or text model id.
pub fn model_name(id: &str) -> String {
    match id {
        getnotic_engine::APPLE_SPEECH => return "Apple Speech".into(),
        getnotic_engine::r2t2::local::ID => return "Confucius4-R2T2 · llama.cpp".into(),
        getnotic_engine::lfm3::ID => return "LFM3-Audio-2B · llama.cpp".into(),
        getnotic_engine::APPLE_TRANSLATION => return "Apple Translation".into(),
        _ => {}
    }
    if let Some(entry) = getnotic_ai::catalog::entry(id) {
        return entry.display_name.to_string();
    }
    if id == RUNTIME_ID {
        return "llama.cpp runtime".into();
    }
    getnotic_speech::models::find(id)
        .map(|m| m.display_name.to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Download size of a model id from its catalog. The llama.cpp runtime is
/// includes the optional CUDA libraries until system reuse is established.
pub fn model_bytes(id: &str, settings: &Settings) -> u64 {
    if id == getnotic_engine::r2t2::local::ID {
        return getnotic_engine::r2t2::local::size_bytes();
    }
    if id == getnotic_engine::lfm3::ID {
        return getnotic_engine::lfm3::size_bytes();
    }
    if let Some(entry) = getnotic_ai::catalog::entry(id) {
        return entry.size_bytes;
    }
    if id == RUNTIME_ID {
        return getnotic_ai::runtime::download_bytes(&settings.llama_backend);
    }
    getnotic_speech::models::find(id)
        .map(|m| m.archive.size)
        .unwrap_or(0)
}

/// Model ids the current settings use on this PC.
pub fn models_in_use(settings: &Settings) -> Vec<String> {
    let mut ids = configured_speech_model(settings)
        .into_iter()
        .collect::<Vec<_>>();
    ids.extend(getnotic_speech::models::supporting_ids(true));
    if settings.r2t2_live_transcription && !is_remote_speech(settings) {
        ids.push(getnotic_engine::r2t2::local::ID.into());
    }
    if settings.lfm3_live_transcription && !is_remote_speech(settings) {
        ids.push(getnotic_engine::lfm3::ID.into());
    }
    let built_in = settings.summarizer_backend == SummarizerBackend::BuiltIn;
    if built_in {
        ids.push(settings.built_in_model_id.clone());
    }
    if settings.semantic_search_enabled {
        ids.push(getnotic_ai::catalog::EMBEDDING_MODEL_ID.to_string());
    }
    if built_in
        || settings.semantic_search_enabled
        || ((settings.r2t2_live_transcription || settings.lfm3_live_transcription)
            && !is_remote_speech(settings))
    {
        ids.push(RUNTIME_ID.to_string());
    }
    for id in getnotic_engine::local_translation_requirements(settings) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Downloaded models the current settings don't use, in catalog order.
pub fn unused_models(settings: &Settings, installed: &[String]) -> Vec<String> {
    let in_use = models_in_use(settings);
    installed
        .iter()
        .filter(|id| !getnotic_engine::is_apple_language_asset(id) && !in_use.contains(id))
        .cloned()
        .collect()
}

/// What a downloaded model is for, for the storage list.
fn model_purpose(id: &str) -> &'static str {
    if id == getnotic_engine::r2t2::local::ID {
        return getnotic_i18n::tr("Live transcription model");
    }
    if id == getnotic_engine::lfm3::ID {
        return getnotic_i18n::tr("Live transcription model");
    }
    if id == RUNTIME_ID {
        return getnotic_i18n::tr("Runs Think and search models");
    }
    if id == getnotic_ai::catalog::EMBEDDING_MODEL_ID {
        return getnotic_i18n::tr("Search by meaning");
    }
    if let Some(entry) = getnotic_ai::catalog::entry(id) {
        return if entry.kind == getnotic_ai::ModelKind::Translation {
            getnotic_i18n::tr("Translation model")
        } else {
            getnotic_i18n::tr("Think model")
        };
    }
    match getnotic_speech::models::find(id).map(|m| m.kind) {
        Some(getnotic_speech::models::ModelKind::Transcription(_)) => {
            getnotic_i18n::tr("Transcribe model")
        }
        Some(getnotic_speech::models::ModelKind::VoiceActivity) => {
            getnotic_i18n::tr("Finds speech in recordings")
        }
        Some(_) => getnotic_i18n::tr("Separates speakers"),
        None => getnotic_i18n::tr("Model"),
    }
}

/// "2.7 GB", "730 MB".
pub fn size_label(bytes: u64) -> String {
    let gb = bytes as f64 / 1_000_000_000.0;
    if gb >= 1.0 {
        getnotic_i18n::format("{gb} GB", &[("gb", format!("{:.1}", gb))])
    } else {
        getnotic_i18n::format(
            "{0} MB",
            &[("0", format!("{}", (bytes as f64 / 1_000_000.0).round()))],
        )
    }
}

fn budget_label(budget: GenerationBudget) -> &'static str {
    match budget {
        GenerationBudget::Conservative => getnotic_i18n::tr("Conservative"),
        GenerationBudget::Standard => getnotic_i18n::tr("Default"),
        GenerationBudget::Generous => getnotic_i18n::tr("Generous"),
        GenerationBudget::Unlimited => getnotic_i18n::tr("Unlimited"),
    }
}

fn budget_detail(budget: GenerationBudget) -> &'static str {
    match budget {
        GenerationBudget::Conservative => getnotic_i18n::tr(
            "Half the normal time and tokens. Long meetings may need a second pass.",
        ),
        GenerationBudget::Standard => getnotic_i18n::tr(
            "Balanced limits that grow with meeting length, so most meetings finish in one pass.",
        ),
        GenerationBudget::Generous => getnotic_i18n::tr(
            "Three times the normal limits for very long meetings or slower servers.",
        ),
        GenerationBudget::Unlimited => {
            getnotic_i18n::tr("Runs until finished, with a 6-hour safety stop.")
        }
    }
}

const BUDGETS: [GenerationBudget; 4] = [
    GenerationBudget::Conservative,
    GenerationBudget::Standard,
    GenerationBudget::Generous,
    GenerationBudget::Unlimited,
];

/// The Models subpage and the connection form drafts.
pub struct ModelsState {
    /// The connection form shown: OpenAI-compatible, Ollama, or a plan.
    pub(super) connection: SummarizerBackend,
    /// ChatGPT and Claude plan accounts, loaded when their form shows.
    pub(super) plans: super::plans::PlansState,
    pub(super) openai_url: Entity<InputState>,
    pub(super) openai_model: Entity<InputState>,
    pub(super) api_key: Entity<InputState>,
    ollama_url: Entity<InputState>,
    ollama_model: Entity<InputState>,
    transcription_url: Entity<InputState>,
    transcription_model: Entity<InputState>,
    transcription_key: Entity<InputState>,
    transcription_provider: RemoteTranscriptionProvider,
    saved: Option<SharedString>,
}

impl ModelsState {
    pub fn new(settings: &Settings, window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let field = |placeholder: &'static str,
                     value: &str,
                     window: &mut Window,
                     cx: &mut Context<SettingsPage>| {
            let value = value.to_string();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(crate::i18n::placeholder(placeholder, window, cx))
                    .default_value(value)
            })
        };
        let config = remote_speech_config(settings);
        let transcription_url = transcription_config_url(&config);
        let transcription_model = transcription_config_model(&config);
        Self {
            connection: if settings.summarizer_backend != SummarizerBackend::BuiltIn {
                settings.summarizer_backend
            } else {
                SummarizerBackend::OpenAICompatible
            },
            plans: Default::default(),
            openai_url: field(
                "https://example.com/v1",
                &settings.openai_base_url,
                window,
                cx,
            ),
            openai_model: field(
                "Provider model identifier",
                &settings.openai_model,
                window,
                cx,
            ),
            api_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(crate::i18n::placeholder("API key (optional)", window, cx))
                    .masked(true)
            }),
            ollama_url: field(
                "http://localhost:11434",
                &settings.ollama_base_url,
                window,
                cx,
            ),
            ollama_model: field("Ollama model name", &settings.ollama_model, window, cx),
            transcription_url: field(
                getnotic_i18n::tr("Live transcription server URL"),
                transcription_url,
                window,
                cx,
            ),
            transcription_model: field(
                getnotic_i18n::tr("Live transcription model ID"),
                transcription_model,
                window,
                cx,
            ),
            transcription_key: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(crate::i18n::placeholder("API key", window, cx))
                    .masked(true)
            }),
            transcription_provider: live_provider(&config),
            saved: None,
        }
    }

    pub fn subscribe(
        state: &Self,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) -> Vec<Subscription> {
        [
            &state.openai_url,
            &state.openai_model,
            &state.ollama_url,
            &state.ollama_model,
        ]
        .into_iter()
        .map(|input| {
            cx.subscribe_in(input, window, |page, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    page.models.saved = None;
                    cx.notify();
                }
            })
        })
        .collect()
    }

    /// Follows connection settings changed elsewhere, unless the user is editing.
    pub fn sync(
        &mut self,
        old: &Settings,
        new: &Settings,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) {
        let old_speech = remote_speech_config(old);
        let new_speech = remote_speech_config(new);
        if old_speech != new_speech {
            self.transcription_provider = live_provider(&new_speech);
        }
        if old.summarizer_backend != new.summarizer_backend
            && new.summarizer_backend != SummarizerBackend::BuiltIn
        {
            self.connection = new.summarizer_backend;
            self.saved = None;
        }
        for (input, before, after) in [
            (
                &self.openai_url,
                old.openai_base_url.clone(),
                new.openai_base_url.clone(),
            ),
            (
                &self.openai_model,
                old.openai_model.clone(),
                new.openai_model.clone(),
            ),
            (
                &self.ollama_url,
                old.ollama_base_url.clone(),
                new.ollama_base_url.clone(),
            ),
            (
                &self.ollama_model,
                old.ollama_model.clone(),
                new.ollama_model.clone(),
            ),
            (
                &self.transcription_url,
                transcription_config_url(&old_speech).to_string(),
                transcription_config_url(&new_speech).to_string(),
            ),
            (
                &self.transcription_model,
                transcription_config_model(&old_speech).to_string(),
                transcription_config_model(&new_speech).to_string(),
            ),
        ] {
            if before != after {
                super::sync_input(input, &after, window, cx);
            }
        }
    }

    fn draft(&self, cx: &App) -> (String, String) {
        let url = match self.connection {
            SummarizerBackend::Ollama => &self.ollama_url,
            _ => &self.openai_url,
        };
        let model = match self.connection {
            SummarizerBackend::Ollama => &self.ollama_model,
            _ => &self.openai_model,
        };
        (
            url.read(cx).value().trim().to_string(),
            model.read(cx).value().trim().to_string(),
        )
    }

    fn has_changes(&self, settings: &Settings, cx: &App) -> bool {
        let (url, model) = self.draft(cx);
        match self.connection {
            SummarizerBackend::Ollama => {
                url != settings.ollama_base_url || model != settings.ollama_model
            }
            SummarizerBackend::OpenAICompatible => {
                url != settings.openai_base_url || model != settings.openai_model
            }
            SummarizerBackend::BuiltIn
            | SummarizerBackend::ClaudePlan
            | SummarizerBackend::CodexConfig => false,
        }
    }
}

impl SettingsPage {
    pub(super) fn models_sections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        self.combined_models(window, cx)
    }

    fn combined_models(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let speech_remote = is_remote_speech(&settings);
        let text_remote = settings.summarizer_backend != SummarizerBackend::BuiltIn;
        let [
            mut transcription,
            translation,
            mut text_model,
            local_settings,
        ] = self.active_models(cx);

        // Keep each remote form beside its model selector; local settings stay last.
        let mut remote_forms = self.connections(window, cx).into_iter();
        if speech_remote {
            if let Some(form) = remote_forms.next() {
                Self::merge_section(&mut transcription, form);
            }
        }
        if text_remote {
            if let Some(form) = remote_forms.next() {
                Self::merge_section(&mut text_model, form);
            }
        }
        vec![transcription, translation, text_model, local_settings]
    }

    fn active_models(&mut self, cx: &mut Context<Self>) -> [Section; 4] {
        let (settings, status, downloads) = {
            let data = self.data.read(cx);
            (
                data.settings.clone(),
                data.models.clone(),
                data.downloads.clone(),
            )
        };
        let lb = cx.lb().clone();
        // Core roles.
        let think_name = match settings.summarizer_backend {
            SummarizerBackend::BuiltIn => model_name(&settings.built_in_model_id),
            SummarizerBackend::Ollama => {
                if settings.ollama_model.is_empty() {
                    getnotic_i18n::tr("Ollama").into()
                } else {
                    settings.ollama_model.clone()
                }
            }
            SummarizerBackend::OpenAICompatible => {
                if settings.openai_model.is_empty() {
                    getnotic_i18n::tr("OpenAI-compatible server").into()
                } else {
                    settings.openai_model.clone()
                }
            }
            SummarizerBackend::ClaudePlan => plan_model_name(&settings),
            SummarizerBackend::CodexConfig => {
                if settings.codex_model.trim().is_empty() {
                    getnotic_ai::plans::codex::provider()
                        .map(|provider| provider.model)
                        .unwrap_or_else(|_| getnotic_i18n::tr("Codex configuration").to_string())
                } else {
                    settings.codex_model.clone()
                }
            }
        };
        let think_location = match settings.summarizer_backend {
            SummarizerBackend::BuiltIn => None,
            SummarizerBackend::Ollama => Some(settings.ollama_base_url.clone()),
            SummarizerBackend::OpenAICompatible => Some(settings.openai_base_url.clone()),
            SummarizerBackend::ClaudePlan => settings
                .think_plan()
                .map(|plan| format!("https://{}", plan.destination_host())),
            SummarizerBackend::CodexConfig => getnotic_ai::plans::codex::provider()
                .ok()
                .and_then(|provider| provider.base_url),
        };
        // Offline transcription needs voice detection and speaker separation.
        let mut speech_needs = configured_speech_model(&settings)
            .into_iter()
            .collect::<Vec<_>>();
        speech_needs.extend(getnotic_speech::models::supporting_ids(true));
        let think_needs = if settings.summarizer_backend == SummarizerBackend::BuiltIn {
            vec![settings.built_in_model_id.clone(), RUNTIME_ID.to_string()]
        } else {
            Vec::new()
        };
        let progress = |needs: &[String]| downloading_progress(needs, &downloads);
        let page = cx.entity();
        let speech_remote = is_remote_speech(&settings);
        let speech_data = self.data.clone();
        let mut roles = Section::new(getnotic_i18n::tr("Live transcription model")).row(
            "settings.transcriptionSource",
            settings_row::content_row(
                "settings.transcriptionSource",
                settings_row::segmented(
                    "settings-transcription-source",
                    &[getnotic_i18n::tr("Local"), getnotic_i18n::tr("Remote")],
                    usize::from(speech_remote),
                    move |index, _, cx| {
                        speech_data.update(cx, |data, cx| {
                            data.update_settings(
                                |s| {
                                    if index == 0 {
                                        let model = configured_speech_model(s)
                                            .unwrap_or_else(|| s.transcription_model.clone());
                                        set_local_speech_model(s, &model);
                                    } else {
                                        let config = remote_speech_config(s);
                                        s.transcription_config.default = config.clone();
                                        s.remote_transcription_config = Some(config);
                                        s.model_source = ModelSource::Remote;
                                    }
                                },
                                cx,
                            )
                        });
                    },
                    cx,
                ),
                false,
                cx,
            ),
        );
        if !speech_remote {
            if settings.lfm3_live_transcription {
                speech_needs = vec![getnotic_engine::lfm3::ID.into(), RUNTIME_ID.into()];
            } else if settings.r2t2_live_transcription {
                speech_needs = vec![getnotic_engine::r2t2::local::ID.into(), RUNTIME_ID.into()];
            } else if settings.apple_live_transcription {
                speech_needs = vec![getnotic_engine::apple_speech_asset(&settings)];
            }
            roles = roles.row(
                "settings.transcriptionModel",
                self.role_row(
                    RoleRow {
                        id: "settings.transcriptionModel",
                        model: if settings.lfm3_live_transcription {
                            model_name(getnotic_engine::lfm3::ID)
                        } else if settings.r2t2_live_transcription {
                            model_name(getnotic_engine::r2t2::local::ID)
                        } else if settings.apple_live_transcription {
                            model_name(getnotic_engine::APPLE_SPEECH)
                        } else {
                            configured_speech_label(&settings)
                        },
                        remote: match &settings.transcription_config.default {
                            TranscriptionProviderConfig::Remote { base_url, .. } => {
                                Some(base_url.clone())
                            }
                            TranscriptionProviderConfig::Local { .. } => None,
                        },
                        ready: speech_needs.iter().all(|id| status.installed.contains(id)),
                        downloading: progress(&speech_needs),
                        needs: speech_needs.clone(),
                        installed: status.installed.clone(),
                    },
                    RoleChoices::SpeechLocal,
                    cx,
                ),
            );
        }
        let translation_needs = getnotic_engine::translation_model_requirements(
            &settings.translation_model_id,
            &settings.live_source_language,
            &settings.live_target_language,
        );
        let translation_role = Section::new(getnotic_i18n::tr("Translation model")).row(
            "settings.localTranslationModel",
            v_flex()
                .child(div().px(px(14.)).pt(px(12.)).child(settings_row::help(
                    if settings.translation_model_id == getnotic_engine::APPLE_TRANSLATION {
                        getnotic_i18n::tr("Uses language packs managed by macOS.")
                    } else {
                        getnotic_i18n::tr(
                            "Runs locally with its own model, independently of summaries.",
                        )
                    },
                    cx,
                )))
                .child(
                    self.role_row(
                        RoleRow {
                            id: "settings.localTranslationModel",
                            model: model_name(&settings.translation_model_id),
                            remote: None,
                            ready: translation_needs
                                .iter()
                                .all(|id| status.installed.contains(id)),
                            downloading: progress(&translation_needs),
                            needs: translation_needs,
                            installed: status.installed.clone(),
                        },
                        RoleChoices::TranslationLocal,
                        cx,
                    ),
                ),
        );
        let text_remote = settings.summarizer_backend != SummarizerBackend::BuiltIn;
        let text_data = self.data.clone();
        let text_page = page.clone();
        let mut text_role = Section::new(getnotic_i18n::tr("Text model")).row(
            "settings.textModelSource",
            settings_row::content_row(
                "settings.textModelSource",
                settings_row::segmented(
                    "settings-text-model-source",
                    &[getnotic_i18n::tr("Local"), getnotic_i18n::tr("Remote")],
                    usize::from(text_remote),
                    move |index, _, cx| {
                        let preferred_remote = text_page.read(cx).models.connection;
                        let backend = if index == 0 {
                            SummarizerBackend::BuiltIn
                        } else if preferred_remote == SummarizerBackend::BuiltIn {
                            SummarizerBackend::OpenAICompatible
                        } else {
                            preferred_remote
                        };
                        text_page.update(cx, |page, cx| {
                            if index == 1 {
                                page.models.connection = backend;
                            }
                            cx.notify();
                        });
                        text_data.update(cx, |data, cx| {
                            data.update_settings(|s| s.summarizer_backend = backend, cx)
                        });
                    },
                    cx,
                ),
                false,
                cx,
            ),
        );
        if !text_remote {
            text_role = text_role.row(
                "settings.builtInModelID",
                self.role_row(
                    RoleRow {
                        id: "settings.builtInModelID",
                        model: think_name,
                        remote: think_location
                            .filter(|url| !getnotic_core::access::is_loopback_url(url)),
                        ready: status.think_ready
                            || settings.summarizer_backend != SummarizerBackend::BuiltIn,
                        downloading: progress(&think_needs),
                        needs: think_needs.clone(),
                        installed: status.installed.clone(),
                    },
                    RoleChoices::ThinkLocal,
                    cx,
                ),
            );
        }
        // Processing budget.
        let budget_data = self.data.clone();
        let budget_index = BUDGETS
            .iter()
            .position(|b| *b == settings.generation_budget_preset)
            .unwrap_or(1);
        let mut budget_column = v_flex()
            .gap(px(8.))
            .child(
                div()
                    .text_size(ty::SECTION)
                    .font_weight(FontWeight::BOLD)
                    .text_color(lb.text)
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                        "Think processing budget",
                    ))),
            )
            .child(settings_row::segmented(
                "settings-budget",
                &BUDGETS.map(budget_label),
                budget_index,
                move |index, _, cx| {
                    let budget = BUDGETS[index];
                    budget_data.update(cx, |data, cx| {
                        data.update_settings(|s| s.generation_budget_preset = budget, cx)
                    });
                },
                cx,
            ))
            .child(settings_row::help(
                getnotic_i18n::format(
                    "Applies to every Think model — built-in and servers. {0}",
                    &[(
                        "0",
                        budget_detail(settings.generation_budget_preset).to_string(),
                    )],
                ),
                cx,
            ));
        if settings.generation_budget_preset == GenerationBudget::Unlimited {
            budget_column = budget_column.child(
                div().text_size(ty::SECONDARY).text_color(lb.attention_text).child(crate::ui::text::paragraph(getnotic_i18n::tr("Unlimited removes practical caps: a single meeting can process for up to 6 hours. On a paid API this can run up significant token costs; on a local model it can keep this PC busy and hot for a long time."))),
            );
        }
        let budget = Section::new(None).row(
            "settings.generationBudgetPreset",
            settings_row::content_row(
                "settings.generationBudgetPreset",
                budget_column,
                self.is_focused("settings.generationBudgetPreset"),
                cx,
            ),
        );

        let backend_data = self.data.clone();
        let backends = ["auto", "vulkan", "cuda", "cpu"];
        let selected_backend = backends
            .iter()
            .position(|b| settings.llama_backend.trim().eq_ignore_ascii_case(b))
            .unwrap_or(0);
        let cuda_selected = selected_backend == 2;
        let runtime_progress = downloads.get(RUNTIME_ID);
        let runtime_downloading = runtime_progress.is_some_and(|d| d.error.is_none());
        let runtime_detail = match runtime_progress {
            Some(progress) if progress.error.is_some() => progress
                .error
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_default(),
            Some(progress) => getnotic_i18n::format(
                "Downloading · {0}%",
                &[("0", format!("{}", (progress.fraction() * 100.).round()))],
            ),
            None if status.runtime_backend.is_some() => format!(
                "{} · {}",
                getnotic_i18n::tr("Ready"),
                status.runtime_backend.as_ref().unwrap()
            ),
            // Downloaded, but the setup GPU check failed: no download is left.
            None if status.runtime_needs_check => {
                format!("{} · CUDA", getnotic_i18n::tr("Not ready"))
            }
            None => getnotic_i18n::format(
                "About {0} to download",
                &[(
                    "0",
                    size_label(getnotic_ai::runtime::download_bytes(
                        &settings.llama_backend,
                    )),
                )],
            ),
        };
        let runtime_data = self.data.clone();
        let runtime = Section::new("llama.cpp").row(
            "settings.llamaBackend",
            settings_row::content_row(
                "settings.llamaBackend",
                v_flex()
                    .gap(px(8.))
                    .child(settings_row::segmented(
                        "settings-llama-backend",
                        &[
                            getnotic_i18n::tr("Automatic"),
                            "Vulkan",
                            getnotic_i18n::tr("CUDA (experimental)"),
                            "CPU",
                        ],
                        selected_backend,
                        move |index, _, cx| {
                            backend_data.update(cx, |data, cx| {
                                data.update_settings(
                                    |s| s.llama_backend = backends[index].into(),
                                    cx,
                                )
                            });
                        },
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap(px(12.))
                            .items_center()
                            .child(div().flex_1().child(settings_row::help(runtime_detail, cx)))
                            .child(
                                Button::new("settings-runtime-download")
                                    .outline()
                                    .small()
                                    .label(if runtime_downloading {
                                        getnotic_i18n::tr("Cancel")
                                    } else if cuda_selected
                                        && (status.runtime_backend.is_some()
                                            || status.runtime_needs_check)
                                    {
                                        // Setup repeats the GPU check and repairs
                                        // missing libraries without a full download.
                                        getnotic_i18n::tr("Check again")
                                    } else {
                                        getnotic_i18n::tr("Download")
                                    })
                                    .disabled(
                                        status.runtime_backend.is_some()
                                            && !cuda_selected
                                            && runtime_progress.is_none(),
                                    )
                                    .on_click(move |_, _, cx| {
                                        runtime_data.update(cx, |data, cx| {
                                            data.request(
                                                if runtime_downloading {
                                                    AppEvent::CancelDownload(RUNTIME_ID.into())
                                                } else {
                                                    AppEvent::DownloadModel(RUNTIME_ID.into())
                                                },
                                                cx,
                                            )
                                        });
                                    }),
                            ),
                    ),
                self.is_focused("settings.llamaBackend"),
                cx,
            ),
        );

        let heading = |id, title: &'static str, cx: &App| {
            settings_row::content_row(
                id,
                div()
                    .text_size(ty::BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.lb().text)
                    .child(getnotic_i18n::tr(title)),
                false,
                cx,
            )
        };
        let mut local_settings = Section::new(getnotic_i18n::tr("Local model settings")).row(
            "settings.llamaBackend",
            heading("settings-llama-backend-heading", "llama.cpp", cx),
        );
        Self::merge_section(&mut local_settings, runtime);
        Self::merge_section(&mut local_settings, budget);
        [roles, translation_role, text_role, local_settings]
    }

    pub(super) fn storage_sections(&self, cx: &mut Context<Self>) -> Vec<Section> {
        let data = self.data.read(cx);
        let settings = &data.settings;
        let status = &data.models;
        let root = data.library.paths();
        let lb = cx.lb();
        // Storage: what is downloaded, and the models the settings don't use.
        let models_dir = root.models_dir();
        let open_dir = models_dir.clone();
        let library_root = root.root().to_path_buf();
        let stored = status
            .installed
            .iter()
            .filter(|id| id.as_str() != RUNTIME_ID)
            .count();
        let unused = unused_models(settings, &status.installed);
        let mut storage = Section::new(getnotic_i18n::tr("Model Storage")).row(
            "settings.modelStorage",
            settings_row::content_row(
                "settings.modelStorage",
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(ui::icon(Ico::HardDrive, px(20.), lb.text_secondary))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(div().text_size(ty::BODY).text_color(lb.text).child(
                                match stored {
                                    0 => getnotic_i18n::tr("No models downloaded yet").to_string(),
                                    1 => getnotic_i18n::tr("1 model on this PC").to_string(),
                                    n => getnotic_i18n::format(
                                        "{n} models on this PC",
                                        &[("n", format!("{}", n))],
                                    ),
                                },
                            ))
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.text_secondary)
                                    .truncate()
                                    .child(models_dir.display().to_string()),
                            ),
                    )
                    .child(
                        Button::new("settings-open-models")
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Show in Folder"))
                            .on_click(move |_, _, cx| {
                                let target = if open_dir.is_dir() {
                                    open_dir.clone()
                                } else {
                                    library_root.clone()
                                };
                                cx.open_with_system(&target);
                            }),
                    ),
                self.is_focused("settings.modelStorage"),
                cx,
            ),
        );
        for runtime in &status.runtime_storage {
            let path = runtime.path.clone();
            let id = SharedString::from(format!("settings-runtime-storage-{}", runtime.name));
            storage = storage.row(
                "settings.modelStorage",
                settings_row::content_row(
                    id.clone(),
                    h_flex()
                        .gap(px(12.))
                        .items_center()
                        .child(div().flex_1().child(settings_row::help(
                            format!(
                                "llama.cpp · {} · {}",
                                getnotic_i18n::tr(&runtime.name),
                                size_label(runtime.bytes)
                            ),
                            cx,
                        )))
                        .child(
                            Button::new(id)
                                .outline()
                                .small()
                                .label(getnotic_i18n::tr("Show in Folder"))
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                        ),
                    false,
                    cx,
                ),
            );
        }
        if !unused.is_empty() {
            let total: u64 = unused.iter().map(|id| model_bytes(id, settings)).sum();
            let rows = unused.iter().map(|id| {
                let data = self.data.clone();
                let remove = id.clone();
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .text_size(ty::BODY)
                                    .text_color(lb.text)
                                    .truncate()
                                    .child(model_name(id)),
                            )
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.text_secondary)
                                    .child(format!(
                                        "{} · {}",
                                        model_purpose(id),
                                        size_label(model_bytes(id, settings))
                                    )),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("settings-remove-{id}")))
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Remove…"))
                            .on_click(move |_, window, cx| {
                                confirm_remove(data.clone(), remove.clone(), window, cx)
                            }),
                    )
            });
            storage = storage.row(
                "settings.unusedModels",
                settings_row::content_row(
                    "settings.unusedModels",
                    v_flex()
                        .gap(px(10.))
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(ty::BODY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(lb.text)
                                        .child(crate::ui::text::paragraph(getnotic_i18n::tr("Not used by your current settings"))),
                                )
                                .child(settings_row::help(
                                    getnotic_i18n::format("Removing all of them frees about {0}. You can download any of them again later.", &[("0", size_label(total).to_string())]),
                                    cx,
                                )),
                        )
                        .children(rows),
                    false,
                    cx,
                ),
            );
        }

        vec![storage]
    }

    fn role_row(&self, row: RoleRow, choices: RoleChoices, cx: &mut Context<Self>) -> AnyElement {
        let lb = cx.lb().clone();
        let settings = self.data.read(cx).settings.clone();
        let remote = row.remote.clone();
        let system_assets = row
            .needs
            .iter()
            .any(|id| getnotic_engine::is_apple_language_asset(id));
        let auto_language =
            system_assets && matches!(settings.live_source_language.as_str(), "" | "auto");
        let location: SharedString = match (&remote, row.ready) {
            (Some(url), _) => {
                let host = getnotic_core::access::origin_of(url).unwrap_or_else(|| url.clone());
                getnotic_i18n::format("Remote · {host}", &[("host", host.to_string())]).into()
            }
            (None, true) => getnotic_i18n::tr("On this PC · Downloaded").into(),
            (None, false) => getnotic_i18n::tr("On this PC").into(),
        };
        // What this role still has to download.
        let missing: Vec<String> = row
            .needs
            .iter()
            .filter(|id| !row.installed.contains(id))
            .cloned()
            .collect();
        let missing_bytes: u64 = missing.iter().map(|id| model_bytes(id, &settings)).sum();
        let download_error = row.needs.iter().find_map(|id| {
            self.data
                .read(cx)
                .downloads
                .get(id)
                .and_then(|d| d.error.clone())
        });
        let status: Option<(SharedString, gpui_kit::Hsla)> =
            match (row.downloading, row.ready, &remote) {
                (Some(_), _, _) if system_assets => Some((
                    getnotic_i18n::tr("Preparing language packs…").into(),
                    lb.text_secondary,
                )),
                (None, _, None) if auto_language => Some((
                    getnotic_i18n::tr("Select a spoken language").into(),
                    lb.attention_text,
                )),
                (Some(fraction), _, _) => Some((
                    getnotic_i18n::format(
                        "Downloading · {0}%",
                        &[("0", format!("{}", (fraction * 100.).round()))],
                    )
                    .into(),
                    lb.text_secondary,
                )),
                (None, _, None) if download_error.is_some() => Some((
                    getnotic_i18n::tr("Download failed").into(),
                    lb.attention_text,
                )),
                (None, false, None) if missing_bytes > 0 => Some((
                    getnotic_i18n::format(
                        "Download required · {0}",
                        &[("0", size_label(missing_bytes).to_string())],
                    )
                    .into(),
                    lb.attention_text,
                )),
                (None, false, None) => Some((
                    getnotic_i18n::tr("Download required").into(),
                    lb.attention_text,
                )),
                _ => None,
            };
        let data = self.data.clone();
        let options: Vec<ModelChoice> = match choices {
            RoleChoices::SpeechLocal => {
                let mut items: Vec<ModelChoice> = getnotic_speech::models::transcription_models()
                    .iter()
                    .map(|m| {
                        let id = m.id;
                        (
                            SharedString::from(format!(
                                "{} · {}",
                                m.display_name,
                                size_label(m.archive.size)
                            )),
                            !settings.apple_live_transcription
                                && !settings.r2t2_live_transcription
                                && !settings.lfm3_live_transcription
                                && configured_speech_model(&settings).as_deref() == Some(id),
                            Box::new(move |s: &mut Settings| set_local_speech_model(s, id))
                                as Box<dyn Fn(&mut Settings)>,
                        )
                    })
                    .collect();
                if getnotic_engine::lfm3::available() {
                    let id = getnotic_engine::lfm3::ID;
                    items.push((
                        format!(
                            "{} · {}",
                            model_name(id),
                            size_label(model_bytes(id, &settings))
                        )
                        .into(),
                        settings.lfm3_live_transcription,
                        Box::new(|s| {
                            let model = configured_speech_model(s)
                                .unwrap_or_else(|| s.transcription_model.clone());
                            set_local_speech_model(s, &model);
                            s.lfm3_live_transcription = true;
                        }),
                    ));
                }
                if getnotic_engine::r2t2::local::available() {
                    let id = getnotic_engine::r2t2::local::ID;
                    items.push((
                        format!(
                            "{} · {}",
                            model_name(id),
                            size_label(model_bytes(id, &settings))
                        )
                        .into(),
                        settings.r2t2_live_transcription,
                        Box::new(|s| {
                            let model = configured_speech_model(s)
                                .unwrap_or_else(|| s.transcription_model.clone());
                            set_local_speech_model(s, &model);
                            s.r2t2_live_transcription = true;
                        }),
                    ));
                }
                if getnotic_engine::apple_language_available(true) {
                    items.push((
                        model_name(getnotic_engine::APPLE_SPEECH).into(),
                        settings.apple_live_transcription,
                        Box::new(|s| {
                            let model = configured_speech_model(s)
                                .unwrap_or_else(|| s.transcription_model.clone());
                            set_local_speech_model(s, &model);
                            s.apple_live_transcription = true;
                        }),
                    ));
                }
                items
            }
            RoleChoices::ThinkLocal => local_text_model_choices(&settings, false),
            RoleChoices::TranslationLocal => local_text_model_choices(&settings, true),
        };
        let options = std::rc::Rc::new(options);
        let change = Button::new(SharedString::from(format!("{}-change", row.id)))
            .outline()
            .small()
            .label(row.model.clone())
            .dropdown_menu(move |mut menu, _, _| {
                menu =
                    menu.item(PopupMenuItem::new(getnotic_i18n::tr("Select model")).checked(false));
                for (index, (label, checked, _)) in options.iter().enumerate() {
                    let data = data.clone();
                    let options = options.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(*checked)
                            .on_click(move |_, _, cx| {
                                if let Some((_, _, apply)) = options.get(index) {
                                    data.update(cx, |data, cx| {
                                        data.update_settings(|s| apply(s), cx)
                                    });
                                }
                            }),
                    );
                }
                menu
            });

        settings_row::content_row(
            row.id,
            h_flex()
                .w_full()
                .gap(px(12.))
                .items_center()
                .py(px(2.))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(10.))
                        .items_center()
                        .when(remote.is_none(), |this| {
                            this.child(
                                div()
                                    .text_size(ty::BODY)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(lb.text)
                                    .truncate()
                                    .child(row.model),
                            )
                            .child(location_label(location, false, cx))
                        })
                        .when_some(status, |this, (text, color)| {
                            let cancel = (row.downloading.is_some() && !system_assets).then(|| {
                                let data = self.data.clone();
                                let ids = row.needs.clone();
                                div()
                                    .id(SharedString::from(format!("{}-cancel", row.id)))
                                    .cursor_pointer()
                                    .text_color(lb.accent_text)
                                    .hover(|s| s.underline())
                                    .child(crate::ui::text::paragraph(getnotic_i18n::tr("Cancel")))
                                    .on_click(move |_, _, cx| {
                                        data.update(cx, |data, cx| {
                                            for id in &ids {
                                                data.request(
                                                    AppEvent::CancelDownload(id.clone()),
                                                    cx,
                                                );
                                            }
                                        })
                                    })
                            });
                            let download = (row.downloading.is_none()
                                && !missing.is_empty()
                                && !auto_language)
                                .then(|| {
                                    let data = self.data.clone();
                                    let ids = missing.clone();
                                    Button::new(SharedString::from(format!("{}-download", row.id)))
                                        .ghost()
                                        .xsmall()
                                        .text_color(lb.accent_text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .label(getnotic_i18n::tr(if download_error.is_some() {
                                            "Retry"
                                        } else {
                                            "Download"
                                        }))
                                        .on_click(move |_, _, cx| {
                                            data.update(cx, |data, cx| {
                                                for id in &ids {
                                                    data.request(
                                                        AppEvent::DownloadModel(id.clone()),
                                                        cx,
                                                    );
                                                }
                                            });
                                        })
                                });
                            // Download only what this role is missing.
                            this.child(
                                h_flex()
                                    .gap(px(5.))
                                    .items_center()
                                    .text_size(ty::SECONDARY)
                                    .text_color(color)
                                    .child(ui::icon(Ico::CircleAlert, px(13.), color))
                                    .child(text)
                                    .children(cancel)
                                    .children(download),
                            )
                        }),
                )
                .child(change),
            self.is_focused(row.id),
            cx,
        )
        .into_any_element()
    }

    fn connections(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let _ = window;
        let lb = cx.lb().clone();
        let settings = self.data.read(cx).settings.clone();
        let page = cx.entity();
        let connection = self.models.connection;
        let is_ollama = connection == SummarizerBackend::Ollama;
        let plan = SubscriptionPlan::for_backend(connection);
        let (draft_url, _) = self.models.draft(cx);
        let has_changes = self.models.has_changes(&settings, cx);

        let back_page = page.clone();
        let _header = v_flex()
            .gap(px(10.))
            .child(
                h_flex().child(
                    Button::new("settings-models-back")
                        .ghost()
                        .small()
                        .icon(ui::violet_icon(Ico::ChevronLeft))
                        .label(getnotic_i18n::tr("Models"))
                        .on_click(move |_, _, cx| {
                            back_page.update(cx, |_page, cx| {
                                cx.notify();
                            })
                        }),
                ),
            )
            .child(
                div()
                    .text_size(ty::SECTION)
                    .font_weight(FontWeight::BOLD)
                    .text_color(lb.text)
                    .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                        "Model settings",
                    ))),
            )
            .child(settings_row::help(
                getnotic_i18n::tr(
                    "Set up live transcription first, then text models and other connections.",
                ),
                cx,
            ));

        let tab_page = page.clone();
        const TABS: [SummarizerBackend; 4] = [
            SummarizerBackend::OpenAICompatible,
            SummarizerBackend::Ollama,
            SummarizerBackend::CodexConfig,
            SummarizerBackend::ClaudePlan,
        ];
        let tabs = settings_row::segmented(
            "settings-connection",
            &[
                getnotic_i18n::tr("OpenAI-compatible"),
                "Ollama",
                "ChatGPT",
                "Claude",
            ],
            TABS.iter().position(|tab| *tab == connection).unwrap_or(0),
            move |index, _, cx| {
                tab_page.update(cx, |page, cx| {
                    let backend = TABS[index];
                    page.models.connection = backend;
                    page.models.saved = None;
                    page.update_settings(|s| s.summarizer_backend = backend, cx);
                });
            },
            cx,
        );

        let field = |label: &'static str, input: &Entity<InputState>, cx: &App| {
            v_flex()
                .gap(px(5.))
                .child(
                    div()
                        .text_size(ty::BODY)
                        .text_color(cx.lb().text)
                        .child(label),
                )
                .child(Input::new(input))
        };
        let mut form = v_flex().w_full().gap(px(14.)).child(tabs);
        let speech_page = page.clone();
        let provider = self.models.transcription_provider;
        let transcription = Section::new(getnotic_i18n::tr("Live transcription model")).row(
            "settings.remoteTranscription",
            settings_row::content_row(
                "settings.remoteTranscription",
                v_flex()
                    .gap(px(8.))
                    .child(settings_row::segmented(
                        "settings-live-provider",
                        &["Deepgram", "Groq"],
                        LIVE_PROVIDERS
                            .iter()
                            .position(|&item| item == provider)
                            .unwrap_or_default(),
                        move |index, window, cx| {
                            speech_page.update(cx, |page, cx| {
                                let provider = LIVE_PROVIDERS[index];
                                if page.models.transcription_provider == provider {
                                    return;
                                }
                                page.models.transcription_provider = provider;
                                let config = remote_speech_config(&page.data.read(cx).settings);
                                let (url, model) = if live_provider(&config) == provider {
                                    (
                                        transcription_config_url(&config),
                                        transcription_config_model(&config),
                                    )
                                } else if provider == RemoteTranscriptionProvider::GroqLive {
                                    (
                                        getnotic_engine::groq::BASE_URL,
                                        getnotic_engine::groq::MODEL,
                                    )
                                } else {
                                    ("https://api.deepgram.com", "nova-3")
                                };
                                page.models
                                    .transcription_url
                                    .update(cx, |input, cx| input.set_value(url, window, cx));
                                page.models
                                    .transcription_model
                                    .update(cx, |input, cx| input.set_value(model, window, cx));
                                page.models
                                    .transcription_key
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                cx.notify();
                            });
                        },
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(ty::BODY)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Server URL")),
                    )
                    .child(Input::new(&self.models.transcription_url))
                    .child(
                        div()
                            .text_size(ty::BODY)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Model ID")),
                    )
                    .child(Input::new(&self.models.transcription_model))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                div().flex_1().child(
                                    Input::new(&self.models.transcription_key).mask_toggle(),
                                ),
                            )
                            .child({
                                let key_data = self.data.clone();
                                let key_input = self.models.transcription_key.clone();
                                let transcription_url = self.models.transcription_url.clone();
                                let transcription_model = self.models.transcription_model.clone();
                                Button::new("settings-save-transcription")
                                    .outline()
                                    .small()
                                    .label(getnotic_i18n::tr("Save transcription settings"))
                                    .on_click(move |_, window, cx| {
                                        let key = key_input.read(cx).value().trim().to_string();
                                        if key.is_empty() {
                                            key_data.update(cx, |data, cx| {
                                                data.show_error(
                                                    getnotic_i18n::tr("Enter your API key."),
                                                    cx,
                                                )
                                            });
                                            return;
                                        }
                                        let base_url =
                                            transcription_url.read(cx).value().trim().to_string();
                                        let model =
                                            transcription_model.read(cx).value().trim().to_string();
                                        let validation = match provider {
                                            RemoteTranscriptionProvider::GroqLive => {
                                                getnotic_engine::groq::validate_settings(
                                                    &base_url, &model,
                                                )
                                            }
                                            _ => getnotic_engine::deepgram::validate_settings(
                                                &base_url, &model,
                                            ),
                                        };
                                        if let Err(error) = validation {
                                            key_data.update(cx, |data, cx| {
                                                data.show_error(error.to_string(), cx)
                                            });
                                            return;
                                        }
                                        key_data.update(cx, |data, cx| {
                                            data.request(
                                                AppEvent::SaveLiveTranscriptionConfig {
                                                    provider,
                                                    model,
                                                    base_url,
                                                    key,
                                                },
                                                cx,
                                            );
                                        });
                                        key_input.update(cx, |input, cx| {
                                            input.set_value("", window, cx)
                                        });
                                    })
                            }),
                    ),
                self.is_focused("settings.remoteTranscription"),
                cx,
            ),
        );
        let show_transcription = is_remote_speech(&settings);
        let show_text = settings.summarizer_backend != SummarizerBackend::BuiltIn;
        if let Some(plan) = plan {
            let form = form.child(self.plan_form(plan, cx));
            let mut sections = Vec::new();
            if show_transcription {
                sections.push(transcription);
            }
            if show_text {
                sections.push(Section::new(getnotic_i18n::tr("Text model")).row(
                    "settings.summarizerBackend",
                    settings_row::content_row(
                        "settings.summarizerBackend",
                        form.py(px(4.)),
                        self.is_focused("settings.summarizerBackend"),
                        cx,
                    ),
                ));
            }
            return sections;
        }
        let is_codex = self.models.connection == SummarizerBackend::CodexConfig;
        if is_codex {
            form = form.child(self.codex_form(false, cx));
        }
        let model_input = if is_ollama {
            &self.models.ollama_model
        } else {
            &self.models.openai_model
        };
        if is_codex {
            // Codex CLI owns its endpoint and credentials.
        } else if is_ollama {
            form = form.child(field(
                getnotic_i18n::tr("Server URL"),
                &self.models.ollama_url,
                cx,
            ));
            form = form.child(field(getnotic_i18n::tr("Model ID"), model_input, cx));
        } else {
            let key_data = self.data.clone();
            let key_input = self.models.api_key.clone();
            let openai_url = self.models.openai_url.clone();
            form = form.child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        div()
                            .text_size(ty::BODY)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Server URL")),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(Input::new(&openai_url)))
                            .child(
                                Button::new("settings-use-openai-api")
                                    .outline()
                                    .small()
                                    .label(getnotic_i18n::tr("Use OpenAI API"))
                                    .on_click(move |_, window, cx| {
                                        openai_url.update(cx, |input, cx| {
                                            input.set_value("https://api.openai.com/v1", window, cx)
                                        });
                                    }),
                            ),
                    )
                    .child(settings_row::help(
                        getnotic_i18n::tr(
                            "OpenAI API usage is billed separately from a ChatGPT subscription.",
                        ),
                        cx,
                    )),
            );
            form = form.child(field(getnotic_i18n::tr("Model ID"), model_input, cx));
            form = form.child(
                    v_flex()
                        .gap(px(5.))
                        .child(div().text_size(ty::BODY).text_color(lb.text).child(crate::ui::text::paragraph(getnotic_i18n::tr("API key"))))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().child(Input::new(&self.models.api_key).mask_toggle()))
                                .child(Button::new("settings-save-key").outline().small().label(getnotic_i18n::tr("Save key")).on_click(move |_, window, cx| {
                                    let key = key_input.read(cx).value().trim().to_string();
                                    if key.is_empty() {
                                        return;
                                    }
                                    key_data.update(cx, |data, cx| data.request(AppEvent::SaveApiKey(key), cx));
                                    key_input.update(cx, |input, cx| input.set_value("", window, cx));
                                })),
                        )
                        .child(settings_row::help(getnotic_i18n::tr("Kept in the system credential store only when you choose Save key. Leave empty for a server that needs no key."), cx)),
                );
        }
        if !is_ollama && !is_codex {
            if getnotic_ai::think::Dialect::inferred(&draft_url)
                == getnotic_ai::think::Dialect::OpenRouter
            {
                form = form.child(super::plans::openrouter_policy(self.data.clone(), cx));
            }
            if getnotic_ai::anthropic::is_anthropic(&draft_url) {
                form = form.child(super::plans::anthropic_note(cx));
            }
        }
        if !is_codex {
            form = form.child(self.endpoint_disclosure(&draft_url, cx));
        }

        let save_page = page.clone();
        if !is_codex {
            form = form.child(
                h_flex()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        Button::new("settings-save-connection")
                            .primary()
                            .small()
                            .label(getnotic_i18n::tr("Save connection"))
                            .disabled(!has_changes)
                            .on_click(move |_, _, cx| {
                                save_page.update(cx, |page, cx| page.save_connection(cx))
                            }),
                    )
                    .when_some(self.models.saved.clone(), |this, saved| {
                        this.child(
                            div()
                                .text_size(ty::SECONDARY)
                                .text_color(lb.text_secondary)
                                .child(saved),
                        )
                    }),
            );
        }

        let mut sections = Vec::new();
        if show_transcription {
            sections.push(transcription);
        }
        if show_text {
            sections.push(Section::new(getnotic_i18n::tr("Text model")).row(
                "settings.summarizerBackend",
                settings_row::content_row(
                    "settings.summarizerBackend",
                    form.py(px(4.)),
                    self.is_focused("settings.summarizerBackend"),
                    cx,
                ),
            ));
        }
        sections
    }

    fn merge_section(target: &mut Section, source: Section) {
        target.ids.extend(source.ids);
        target.rows.extend(source.rows);
    }

    /// Loopback or remote endpoint status. Configuring an endpoint is authorization.
    fn endpoint_disclosure(&self, raw_url: &str, cx: &mut Context<Self>) -> Div {
        let lb = cx.lb().clone();
        if raw_url.is_empty() || getnotic_core::access::is_loopback_url(raw_url) {
            return h_flex()
                .gap(px(8.))
                .items_center()
                .child(ui::icon(Ico::ShieldCheck, px(14.), lb.success_text))
                .child(settings_row::help(
                    getnotic_i18n::tr("Loopback server: inference context stays on this PC."),
                    cx,
                ));
        }
        let Some(origin) = getnotic_core::access::origin_of(raw_url) else {
            return h_flex().child(settings_row::help(
                getnotic_i18n::tr("The server URL is not valid."),
                cx,
            ));
        };
        if !origin.starts_with("https://")
            && !getnotic_core::access::is_private_network_url(raw_url)
        {
            return h_flex()
                .gap(px(8.))
                .items_start()
                .child(ui::icon(Ico::Lock, px(14.), lb.attention_text))
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.attention_text)
                        .child(crate::ui::text::paragraph(getnotic_i18n::tr("Blocked: remote inference must use HTTPS so transcripts and activity are encrypted in transit."))),
                );
        }
        let host = origin
            .split_once("://")
            .map(|(_, h)| h.to_string())
            .unwrap_or(origin.clone());
        v_flex()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .bg(lb.status_fill(lb.attention))
            .border_1()
            .border_color(lb.status_stroke(lb.attention))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(ui::icon(Ico::Network, px(14.), lb.attention_text))
                    .child(div().text_size(ty::BODY).font_weight(FontWeight::SEMIBOLD).text_color(lb.text).child(crate::ui::text::paragraph(getnotic_i18n::format("Remote processing · {host}", &[("host", host.to_string())])))),
            )
            .child(settings_row::help(getnotic_i18n::format("Remote processing is enabled for {origin} because this endpoint is configured.", &[("origin", origin.to_string())]), cx))
    }

    pub(super) fn save_connection(&mut self, cx: &mut Context<Self>) {
        let (url, model) = self.models.draft(cx);
        let ollama = self.models.connection == SummarizerBackend::Ollama;
        self.update_settings(
            move |s| {
                if ollama {
                    s.ollama_base_url = url;
                    s.ollama_model = model;
                } else {
                    s.openai_base_url = url;
                    s.openai_model = model;
                }
            },
            cx,
        );
        self.models.saved = Some(getnotic_i18n::tr("Saved").into());
        cx.notify();
    }
}

/// The selected subscription model, or its provider name before selection.
fn plan_model_name(settings: &Settings) -> String {
    let Some(plan) = settings.think_plan() else {
        return String::new();
    };
    let title = getnotic_i18n::tr(plan.title());
    let model = plan.model(settings);
    if model.is_empty() {
        title.to_string()
    } else {
        format!("{model} · {title}")
    }
}

struct RoleRow {
    id: &'static str,
    model: String,
    remote: Option<String>,
    ready: bool,
    /// Progress of the first of `needs` that is downloading.
    downloading: Option<f32>,
    /// Ids the role downloads (empty for a model server).
    needs: Vec<String>,
    installed: Vec<String>,
}

#[derive(Clone, Copy)]
enum RoleChoices {
    SpeechLocal,
    ThinkLocal,
    TranslationLocal,
}

/// "On this PC · Downloaded", or a remote origin in an amber capsule.
fn location_label(text: SharedString, remote: bool, cx: &App) -> Div {
    let lb = cx.lb();
    if remote {
        h_flex().child(
            h_flex()
                .gap(px(5.))
                .items_center()
                .px(px(7.))
                .py(px(2.))
                .rounded_full()
                .bg(lb.attention_text.opacity(if lb.dark { 0.16 } else { 0.08 }))
                .text_size(ty::SECONDARY)
                .text_color(lb.attention_text)
                .child(ui::icon(Ico::Network, px(12.), lb.attention_text))
                .child(text),
        )
    } else {
        h_flex()
            .gap(px(5.))
            .items_center()
            .text_size(ty::SECONDARY)
            .text_color(lb.text_secondary)
            .child(ui::icon(Ico::Monitor, px(12.), lb.text_secondary))
            .child(text)
    }
}

/// Asks before deleting a downloaded model the settings don't use.
fn confirm_remove(data: Entity<AppData>, id: String, window: &mut Window, cx: &mut App) {
    let name = model_name(&id);
    let size = size_label(model_bytes(&id, &data.read(cx).settings));
    window.open_alert_dialog(cx, move |alert, _, _| {
        let data = data.clone();
        let id = id.clone();
        alert
            .title(getnotic_i18n::format("Remove {name}?", &[("name", name.to_string())]))
            .description(getnotic_i18n::format("This deletes {name} ({size}) from this PC. Your current settings don't use it, and you can download it again later.", &[("name", name.to_string()), ("size", size.to_string())]))
            .confirm()
            .ok_text(getnotic_i18n::tr("Remove"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(getnotic_i18n::tr("Cancel"))
            .on_ok(move |_, _, cx| {
                let id = id.clone();
                data.update(cx, |data, cx| {
                    // Settings may have changed while the dialog was open.
                    if !models_in_use(&data.settings).contains(&id) {
                        data.request(AppEvent::DeleteModel(id), cx);
                    }
                });
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_translation_keeps_its_model_in_use_with_remote_summaries() {
        let mut settings = Settings {
            model_source: ModelSource::Local,
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            semantic_search_enabled: false,
            live_translation: true,
            live_source_language: "en".into(),
            live_target_language: "zh".into(),
            ..Default::default()
        };
        let installed = vec![settings.translation_model_id.clone(), RUNTIME_ID.into()];
        assert!(unused_models(&settings, &installed).is_empty());
        for source in [ModelSource::Official, ModelSource::Remote] {
            settings.model_source = source;
            assert_eq!(unused_models(&settings, &installed), installed);
        }
        settings.model_source = ModelSource::Local;
        settings.live_translation = false;
        assert_eq!(unused_models(&settings, &installed), installed);
        settings.live_translation = true;
        settings.live_target_language = settings.live_source_language.clone();
        assert_eq!(unused_models(&settings, &installed), installed);
    }

    #[test]
    fn picking_a_translation_model_preserves_remote_summary_settings() {
        let mut settings = Settings {
            model_source: ModelSource::Local,
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            openai_base_url: "https://summary.example/v1".into(),
            openai_model: "summary-model".into(),
            translation_model_id: "previous-translation-model".into(),
            ..Default::default()
        };
        let expected = settings.clone();
        let options = local_text_model_choices(&settings, true);
        let ids = getnotic_ai::catalog::translation_entries()
            .map(|m| m.id)
            .chain(
                getnotic_engine::apple_language_available(false)
                    .then_some(getnotic_engine::APPLE_TRANSLATION),
            )
            .collect::<Vec<_>>();
        assert_eq!(options.len(), ids.len());
        for ((_, selected, apply), id) in options.into_iter().zip(ids) {
            assert_eq!(selected, id == expected.translation_model_id);
            apply(&mut settings);
            let mut changed = expected.clone();
            changed.translation_model_id = id.into();
            assert_eq!(settings, changed);
        }
    }

    #[test]
    fn system_language_packs_cannot_be_removed_from_model_storage() {
        let installed = ["apple-speech:en".into(), "apple-translation:en:zh".into()];
        assert!(unused_models(&Settings::default(), &installed).is_empty());
    }

    #[test]
    fn failed_download_does_not_hide_retry_or_another_active_download() {
        let needs = vec!["model".into(), "runtime".into()];
        let mut downloads = std::collections::HashMap::from([(
            "model".into(),
            DownloadProgress {
                error: Some("Network unavailable".into()),
                ..Default::default()
            },
        )]);
        assert_eq!(downloading_progress(&needs, &downloads), None);
        downloads.insert(
            "runtime".into(),
            DownloadProgress {
                done_bytes: 25,
                total_bytes: 100,
                error: None,
            },
        );
        assert_eq!(downloading_progress(&needs, &downloads), Some(0.25));
    }

    #[test]
    fn model_labels_are_stable() {
        assert_eq!(size_label(2_740_937_888), "2.7 GB");
        assert_eq!(size_label(730_895_584), "731 MB");
        assert_eq!(model_name("qwen3.5-4b"), "Qwen3.5 4B");
    }
}
