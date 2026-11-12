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
use crate::state::{AppData, AppEvent};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico, settings_row};

/// A picker entry: label, whether it is current, and how to select it.
type ModelChoice = (SharedString, bool, Box<dyn Fn(&mut Settings)>);

/// The engine's id for the llama.cpp binaries (`getnotic_engine` `RUNTIME_ID`).
pub const RUNTIME_ID: &str = "llama-runtime";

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

fn set_local_speech_model(settings: &mut Settings, model: &str) {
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

fn set_remote_speech_provider(settings: &mut Settings, provider: RemoteTranscriptionProvider) {
    let defaults = match provider {
        RemoteTranscriptionProvider::Deepgram => ("https://api.deepgram.com", "nova-3"),
        RemoteTranscriptionProvider::Groq => ("https://api.groq.com/openai/v1", "whisper-large-v3"),
        RemoteTranscriptionProvider::Generic => ("", ""),
    };
    let config = match settings.remote_transcription_config.as_ref() {
        Some(TranscriptionProviderConfig::Remote {
            provider: current,
            model,
            base_url,
        }) if *current == provider => TranscriptionProviderConfig::Remote {
            provider,
            model: model.clone(),
            base_url: base_url.clone(),
        },
        _ => TranscriptionProviderConfig::Remote {
            provider,
            model: defaults.1.into(),
            base_url: defaults.0.into(),
        },
    };
    settings.remote_transcription_config = Some(config.clone());
    settings.transcription_config.default = config;
}

fn is_remote_speech(settings: &Settings) -> bool {
    matches!(
        settings.transcription_config.default,
        TranscriptionProviderConfig::Remote { .. }
    )
}

fn remote_speech_config(settings: &Settings) -> TranscriptionProviderConfig {
    settings
        .remote_transcription_config
        .clone()
        .filter(|config| matches!(config, TranscriptionProviderConfig::Remote { .. }))
        .or_else(|| {
            matches!(
                settings.transcription_config.default,
                TranscriptionProviderConfig::Remote { .. }
            )
            .then(|| settings.transcription_config.default.clone())
        })
        .unwrap_or_else(|| TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::Deepgram,
            model: "nova-3".into(),
            base_url: "https://api.deepgram.com".into(),
        })
}

fn transcription_config_url(config: &TranscriptionProviderConfig) -> &str {
    match config {
        TranscriptionProviderConfig::Remote { base_url, .. } => base_url,
        TranscriptionProviderConfig::Local { .. } => "https://api.deepgram.com",
    }
}

fn transcription_config_model(config: &TranscriptionProviderConfig) -> &str {
    match config {
        TranscriptionProviderConfig::Remote { model, .. } => model,
        TranscriptionProviderConfig::Local { .. } => "nova-3",
    }
}

/// Display name of a speech or text model id.
pub fn model_name(id: &str) -> String {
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
    ids.extend(getnotic_speech::models::supporting_ids(
        settings.multi_speaker_diarization,
    ));
    let built_in = settings.summarizer_backend == SummarizerBackend::BuiltIn;
    if built_in {
        ids.push(settings.built_in_model_id.clone());
    }
    let ask_built_in = settings.ask_model_backend == SummarizerBackend::BuiltIn;
    if ask_built_in {
        ids.push(nonempty_model(
            &settings.ask_built_in_model_id,
            &settings.built_in_model_id,
        ));
    }
    if settings.semantic_search_enabled {
        ids.push(getnotic_ai::catalog::EMBEDDING_MODEL_ID.to_string());
    }
    if built_in || ask_built_in || settings.semantic_search_enabled {
        ids.push(RUNTIME_ID.to_string());
    }
    ids
}

/// Downloaded models the current settings don't use, in catalog order.
pub fn unused_models(settings: &Settings, installed: &[String]) -> Vec<String> {
    let in_use = models_in_use(settings);
    installed
        .iter()
        .filter(|id| !in_use.contains(id))
        .cloned()
        .collect()
}

/// What a downloaded model is for, for the storage list.
fn model_purpose(id: &str) -> &'static str {
    if id == RUNTIME_ID {
        return getnotic_i18n::tr("Runs Think and search models");
    }
    if id == getnotic_ai::catalog::EMBEDDING_MODEL_ID {
        return getnotic_i18n::tr("Search by meaning");
    }
    if let Some(entry) = getnotic_ai::catalog::entry(id) {
        return if entry.think {
            getnotic_i18n::tr("Think model")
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModelsPage {
    Official,
    NonOfficial,
}

impl ModelsPage {
    pub fn from_source(source: getnotic_core::settings::ModelSource) -> Self {
        use getnotic_core::settings::ModelSource;
        match source {
            ModelSource::Official => ModelsPage::Official,
            ModelSource::Local | ModelSource::Remote => ModelsPage::NonOfficial,
        }
    }

    pub fn for_setting(_id: &str) -> Self {
        ModelsPage::NonOfficial
    }
}

/// The Models subpage and the connection form drafts.
pub struct ModelsState {
    pub page: ModelsPage,
    local_other_collapsed: bool,
    /// The connection form shown: OpenAI-compatible, Ollama, or a plan.
    pub(super) connection: SummarizerBackend,
    pub(super) connection_role: ConnectionRole,
    /// ChatGPT and Claude plan accounts, loaded when their form shows.
    pub(super) plans: super::plans::PlansState,
    pub(super) openai_url: Entity<InputState>,
    pub(super) openai_model: Entity<InputState>,
    pub(super) api_key: Entity<InputState>,
    ollama_url: Entity<InputState>,
    ollama_model: Entity<InputState>,
    ask_ollama_model: Entity<InputState>,
    pub(super) ask_openai_model: Entity<InputState>,
    transcription_url: Entity<InputState>,
    transcription_model: Entity<InputState>,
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
        let (transcription_url, transcription_model) = match &settings.transcription_config.default
        {
            TranscriptionProviderConfig::Remote {
                base_url, model, ..
            } => (base_url.as_str(), model.as_str()),
            TranscriptionProviderConfig::Local { .. } => ("https://api.deepgram.com", "nova-3"),
        };
        Self {
            // Opens on the source the user chose last (选择模型).
            page: ModelsPage::from_source(settings.model_source),
            local_other_collapsed: true,
            connection: if settings.summarizer_backend != SummarizerBackend::BuiltIn {
                settings.summarizer_backend
            } else {
                SummarizerBackend::OpenAICompatible
            },
            connection_role: ConnectionRole::Think,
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
            ask_ollama_model: field(
                "Ollama model name",
                &nonempty_model(&settings.ask_ollama_model, &settings.ollama_model),
                window,
                cx,
            ),
            ask_openai_model: field(
                "Provider model identifier",
                &nonempty_model(&settings.ask_openai_model, &settings.openai_model),
                window,
                cx,
            ),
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
            &state.ask_ollama_model,
            &state.ask_openai_model,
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
                &self.ask_ollama_model,
                nonempty_model(&old.ask_ollama_model, &old.ollama_model),
                nonempty_model(&new.ask_ollama_model, &new.ollama_model),
            ),
            (
                &self.ask_openai_model,
                nonempty_model(&old.ask_openai_model, &old.openai_model),
                nonempty_model(&new.ask_openai_model, &new.openai_model),
            ),
            (
                &self.transcription_url,
                transcription_config_url(&old.transcription_config.default).to_string(),
                transcription_config_url(&new.transcription_config.default).to_string(),
            ),
            (
                &self.transcription_model,
                transcription_config_model(&old.transcription_config.default).to_string(),
                transcription_config_model(&new.transcription_config.default).to_string(),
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
        let model = match (self.connection, self.connection_role) {
            (SummarizerBackend::Ollama, ConnectionRole::Think) => &self.ollama_model,
            (SummarizerBackend::Ollama, ConnectionRole::Ask) => &self.ask_ollama_model,
            (_, ConnectionRole::Think) => &self.openai_model,
            (_, ConnectionRole::Ask) => &self.ask_openai_model,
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
                url != settings.ollama_base_url
                    || model
                        != if self.connection_role == ConnectionRole::Ask {
                            nonempty_model(&settings.ask_ollama_model, &settings.ollama_model)
                        } else {
                            settings.ollama_model.clone()
                        }
            }
            SummarizerBackend::OpenAICompatible => {
                url != settings.openai_base_url
                    || model
                        != if self.connection_role == ConnectionRole::Ask {
                            nonempty_model(&settings.ask_openai_model, &settings.openai_model)
                        } else {
                            settings.openai_model.clone()
                        }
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
        // The Models page always edits Think connections. Global Ask has its
        // own provider context and must never leak into this page.
        self.models.connection_role = ConnectionRole::Think;
        match self.models.page {
            ModelsPage::NonOfficial => self.combined_models(window, cx),
            ModelsPage::Official => self.getnotic(cx),
        }
    }

    pub(super) fn audio_notes_sections(&self, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let data = self.data.clone();
        let official = settings_row::row(
            "settings.officialNotesEnabled",
            getnotic_i18n::tr("Official notes"),
            Some(
                getnotic_i18n::tr(
                    "At least one audio note library must remain enabled. Existing data is preserved.",
                )
                .into(),
            ),
            settings_row::switch(
                "settings.officialNotesEnabled-switch",
                settings.official_notes_enabled,
                {
                    let data = data.clone();
                    move |checked, window, cx| {
                        if checked {
                            data.update(cx, |data, cx| {
                                data.update_settings(|s| s.official_notes_enabled = true, cx)
                            });
                        } else {
                            confirm_hide_note_source(data.clone(), true, window, cx);
                        }
                    }
                },
            )
            .disabled(!settings.local_notes_enabled),
            self.is_focused("settings.officialNotesEnabled"),
            cx,
        );
        let local = settings_row::row(
            "settings.localNotesEnabled",
            getnotic_i18n::tr("Local notes"),
            Some(
                getnotic_i18n::tr(
                    "At least one audio note library must remain enabled. Existing data is preserved.",
                )
                .into(),
            ),
            settings_row::switch(
                "settings.localNotesEnabled-switch",
                settings.local_notes_enabled,
                move |checked, window, cx| {
                    if checked {
                        data.update(cx, |data, cx| {
                            data.update_settings(|s| s.local_notes_enabled = true, cx)
                        });
                    } else {
                        confirm_hide_note_source(data.clone(), false, window, cx);
                    }
                },
            )
            .disabled(!settings.official_notes_enabled),
            self.is_focused("settings.localNotesEnabled"),
            cx,
        );
        vec![
            Section::new(None)
                .row("settings.officialNotesEnabled", official)
                .row("settings.localNotesEnabled", local),
        ]
    }

    pub(super) fn model_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity();
        let selected = match self.models.page {
            ModelsPage::NonOfficial => 1,
            ModelsPage::Official => 0,
        };
        let target = page.clone();
        let labels = [
            getnotic_i18n::tr("Official"),
            getnotic_i18n::tr("Non-official"),
        ];
        let current = labels[selected];
        let tabs = Button::new("settings-model-entry")
            .outline()
            .small()
            .w(px(120.))
            .label(current)
            .icon(ui::violet_icon(Ico::ChevronDown))
            .dropdown_menu(move |mut menu, _, _| {
                for (index, label) in labels.iter().enumerate() {
                    let target = target.clone();
                    menu = menu.item(
                        PopupMenuItem::new(*label)
                            .checked(index == selected)
                            .on_click(move |_, _, cx| {
                                target.update(cx, |page, cx| {
                                    let chosen = match index {
                                        1 => ModelsPage::NonOfficial,
                                        _ => ModelsPage::Official,
                                    };
                                    page.models.page = chosen;
                                    // Remembered: recordings follow this choice.
                                    page.data.update(cx, |data, cx| {
                                        data.update_settings(
                                            |s| {
                                                if chosen == ModelsPage::Official {
                                                    s.model_source = ModelSource::Official;
                                                } else if s.model_source.is_official() {
                                                    s.model_source = ModelSource::Local;
                                                }
                                            },
                                            cx,
                                        )
                                    });
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });
        h_flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .text_size(ty::BODY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.lb().text)
                    .child(getnotic_i18n::tr("Select model")),
            )
            .child(tabs)
            .into_any_element()
    }

    fn combined_models(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let speech_remote = is_remote_speech(&settings);
        let text_remote = settings.summarizer_backend != SummarizerBackend::BuiltIn;
        let mut sections = self.active_models(cx);

        // Keep each remote form beside its model selector; global local settings stay last.
        let local_settings = sections.split_off(2);
        let text_model = sections.remove(1);
        let transcription = sections.remove(0);
        let mut remote_forms = self.connections(window, cx).into_iter();
        let mut transcription = transcription;
        if speech_remote {
            if let Some(form) = remote_forms.next() {
                Self::merge_section(&mut transcription, form);
            }
        }
        let mut text_model = text_model;
        if text_remote {
            if let Some(form) = remote_forms.next() {
                Self::merge_section(&mut text_model, form);
            }
        }
        let mut ordered = vec![transcription, text_model];
        ordered.extend(local_settings);
        ordered
    }

    pub(super) fn global_ask_sections(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Section> {
        let (settings, status, downloads) = {
            let data = self.data.read(cx);
            (
                data.settings.clone(),
                data.models.clone(),
                data.downloads.clone(),
            )
        };
        let ask_remote = settings.ask_model_backend != SummarizerBackend::BuiltIn;
        let source_data = self.data.clone();
        let source_page = cx.entity();
        let mut ask = Section::new(getnotic_i18n::tr("Global Ask model")).row(
            "settings.askModelSource",
            settings_row::content_row(
                "settings.askModelSource",
                settings_row::segmented(
                    "settings-ask-model-source",
                    &[getnotic_i18n::tr("Local"), getnotic_i18n::tr("Remote")],
                    usize::from(ask_remote),
                    move |index, _, cx| {
                        let page = source_page.clone();
                        let preferred_remote = page.read(cx).models.connection;
                        source_data.update(cx, |data, cx| {
                            data.update_settings(
                                |s| set_ask_source(s, index == 1, preferred_remote),
                                cx,
                            );
                        });
                        page.update(cx, |page, cx| {
                            let backend = page.data.read(cx).settings.ask_model_backend;
                            if backend != SummarizerBackend::BuiltIn {
                                page.models.connection = backend;
                                page.models.connection_role = ConnectionRole::Ask;
                            }
                            cx.notify();
                        });
                    },
                    cx,
                ),
                false,
                cx,
            ),
        );
        if settings.ask_model_backend == SummarizerBackend::BuiltIn {
            let model_id =
                nonempty_model(&settings.ask_built_in_model_id, &settings.built_in_model_id);
            let needs = vec![model_id.clone(), RUNTIME_ID.to_string()];
            let downloading = needs
                .iter()
                .find_map(|id| downloads.get(id))
                .map(|download| download.fraction());
            ask = ask.row(
                "settings.askBuiltInModelID",
                self.role_row(
                    RoleRow {
                        id: "settings.askBuiltInModelID",
                        model: model_name(&model_id),
                        remote: None,
                        ready: status.installed.contains(&model_id)
                            && status.runtime_backend.is_some(),
                        downloading,
                        needs,
                        installed: status.installed,
                    },
                    RoleChoices::AskLocal,
                    cx,
                ),
            );
        } else {
            self.models.connection = settings.ask_model_backend;
            self.models.connection_role = ConnectionRole::Ask;
            if let Some(form) = self
                .connections(window, cx)
                .into_iter()
                .find(|section| section.ids.contains(&"settings.summarizerBackend"))
            {
                Self::merge_section(&mut ask, form);
            }
        }
        vec![ask]
    }

    fn getnotic(&self, cx: &mut Context<Self>) -> Vec<Section> {
        let lb = cx.lb().clone();
        let logged_in = crate::bridge::getnotic_logged_in();
        let status = if logged_in {
            getnotic_i18n::tr(
                "Connected. Meeting audio is streamed as 120 ms PCM chunks when recording.",
            )
        } else {
            getnotic_i18n::tr(
                "Sign in with the GetNotic QR code before using real-time transcription.",
            )
        };
        let section = Section::new(getnotic_i18n::tr("GetNotic real-time transcription")).row(
            "settings.getnotic-status",
            settings_row::content_row(
                "settings.getnotic-status",
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(ui::icon(
                        if logged_in {
                            Ico::CircleCheck
                        } else {
                            Ico::ShieldCheck
                        },
                        px(18.),
                        if logged_in {
                            lb.success_text
                        } else {
                            lb.text_secondary
                        },
                    ))
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(div().text_size(ty::BODY).text_color(lb.text).child(
                                if logged_in {
                                    getnotic_i18n::tr("GetNotic account connected")
                                } else {
                                    getnotic_i18n::tr("GetNotic account not connected")
                                },
                            ))
                            .child(
                                div()
                                    .text_size(ty::SECONDARY)
                                    .text_color(lb.text_secondary)
                                    .child(status),
                            ),
                    ),
                false,
                cx,
            ),
        );
        vec![section]
    }

    fn active_models(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let (settings, status, downloads, root) = {
            let data = self.data.read(cx);
            (
                data.settings.clone(),
                data.models.clone(),
                data.downloads.clone(),
                data.library.paths().clone(),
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
        // What each role downloads: Transcribe with voice detection (and speaker
        // separation when on); built-in Think with the llama.cpp runtime.
        let mut speech_needs = configured_speech_model(&settings)
            .into_iter()
            .collect::<Vec<_>>();
        speech_needs.extend(getnotic_speech::models::supporting_ids(
            settings.multi_speaker_diarization,
        ));
        let think_needs = if settings.summarizer_backend == SummarizerBackend::BuiltIn {
            vec![settings.built_in_model_id.clone(), RUNTIME_ID.to_string()]
        } else {
            Vec::new()
        };
        let progress = |needs: &[String]| {
            needs
                .iter()
                .find_map(|id| downloads.get(id))
                .map(|d| d.fraction())
        };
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
            roles = roles.row(
                "settings.transcriptionModel",
                self.role_row(
                    RoleRow {
                        id: "settings.transcriptionModel",
                        model: configured_speech_label(&settings),
                        remote: match &settings.transcription_config.default {
                            TranscriptionProviderConfig::Remote { base_url, .. } => {
                                Some(base_url.clone())
                            }
                            TranscriptionProviderConfig::Local { .. } => None,
                        },
                        ready: status.transcription_ready,
                        downloading: progress(&speech_needs),
                        needs: speech_needs.clone(),
                        installed: status.installed.clone(),
                    },
                    RoleChoices::SpeechLocal,
                    cx,
                ),
            );
        }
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
                            page.models.connection_role = ConnectionRole::Think;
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
        // Remote servers.
        // Storage: what is downloaded, and the models the settings don't use.
        let models_dir = root.models_dir();
        let open_dir = models_dir.clone();
        let library_root = root.root().to_path_buf();
        let stored = status
            .installed
            .iter()
            .filter(|id| id.as_str() != RUNTIME_ID)
            .count();
        let unused = unused_models(&settings, &status.installed);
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
            let total: u64 = unused.iter().map(|id| model_bytes(id, &settings)).sum();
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
                                        size_label(model_bytes(id, &settings))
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

        let page = cx.entity();
        let collapsed = self.models.local_other_collapsed;
        let toggle = Section::new(None).row(
            "settings.local-model-settings",
            settings_row::content_row(
                "settings.local-model-settings",
                Button::new("settings-local-model-settings-toggle")
                    .ghost()
                    .small()
                    .icon(ui::violet_icon(if collapsed {
                        Ico::ChevronRight
                    } else {
                        Ico::ChevronDown
                    }))
                    .label(getnotic_i18n::tr("Local model settings"))
                    .on_click(move |_, _, cx| {
                        page.update(cx, |page, cx| {
                            page.models.local_other_collapsed = !page.models.local_other_collapsed;
                            cx.notify();
                        })
                    }),
                false,
                cx,
            ),
        );
        let mut sections = vec![roles, text_role, toggle];
        if !collapsed {
            sections.extend([runtime, storage, budget]);
        }
        sections
    }

    fn role_row(&self, row: RoleRow, choices: RoleChoices, cx: &mut Context<Self>) -> AnyElement {
        let lb = cx.lb().clone();
        let settings = self.data.read(cx).settings.clone();
        let remote = row.remote.clone();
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
        let status: Option<(SharedString, gpui_kit::Hsla)> =
            match (row.downloading, row.ready, &remote) {
                (Some(fraction), _, _) => Some((
                    getnotic_i18n::format(
                        "Downloading · {0}%",
                        &[("0", format!("{}", (fraction * 100.).round()))],
                    )
                    .into(),
                    lb.text_secondary,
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
        let page = cx.entity();
        let options: Vec<ModelChoice> = match choices {
            RoleChoices::SpeechLocal => {
                let items: Vec<ModelChoice> = getnotic_speech::models::transcription_models()
                    .iter()
                    .map(|m| {
                        let id = m.id;
                        (
                            SharedString::from(format!(
                                "{} · {}",
                                m.display_name,
                                size_label(m.archive.size)
                            )),
                            configured_speech_model(&settings).as_deref() == Some(id),
                            Box::new(move |s: &mut Settings| set_local_speech_model(s, id))
                                as Box<dyn Fn(&mut Settings)>,
                        )
                    })
                    .collect();
                items
            }
            RoleChoices::ThinkLocal => {
                let items: Vec<ModelChoice> = getnotic_ai::catalog::think_entries()
                    .map(|m| {
                        let id = m.id;
                        (
                            SharedString::from(format!(
                                "{} · {}",
                                m.display_name,
                                size_label(m.size_bytes)
                            )),
                            settings.summarizer_backend == SummarizerBackend::BuiltIn
                                && settings.built_in_model_id == id,
                            Box::new(move |s: &mut Settings| {
                                s.summarizer_backend = SummarizerBackend::BuiltIn;
                                s.built_in_model_id = id.into();
                            }) as Box<dyn Fn(&mut Settings)>,
                        )
                    })
                    .collect();
                items
            }
            RoleChoices::AskLocal => getnotic_ai::catalog::think_entries()
                .map(|m| {
                    let id = m.id;
                    let selected_model = nonempty_model(
                        &settings.ask_built_in_model_id,
                        &settings.built_in_model_id,
                    );
                    (
                        SharedString::from(format!(
                            "{} · {}",
                            m.display_name,
                            size_label(m.size_bytes)
                        )),
                        selected_model == id,
                        Box::new(move |s: &mut Settings| {
                            s.ask_model_backend = SummarizerBackend::BuiltIn;
                            s.ask_built_in_model_id = id.into();
                        }) as Box<dyn Fn(&mut Settings)>,
                    )
                })
                .collect(),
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
                    let page = page.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(*checked)
                            .on_click(move |_, _, cx| {
                                if let Some((_, _, apply)) = options.get(index) {
                                    data.update(cx, |data, cx| {
                                        data.update_settings(|s| apply(s), cx)
                                    });
                                    if matches!(choices, RoleChoices::ThinkLocal) {
                                        let backend = data.read(cx).settings.summarizer_backend;
                                        page.update(cx, |page, cx| {
                                            if backend != SummarizerBackend::BuiltIn {
                                                page.models.connection = backend;
                                            }
                                            page.models.connection_role = ConnectionRole::Think;
                                            cx.notify();
                                        });
                                    }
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
                            let cancel = row.downloading.is_some().then(|| {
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
                            let download =
                                (row.downloading.is_none() && !missing.is_empty()).then(|| {
                                    let data = self.data.clone();
                                    let ids = missing.clone();
                                    Button::new(SharedString::from(format!("{}-download", row.id)))
                                        .ghost()
                                        .xsmall()
                                        .text_color(lb.accent_text)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .label(getnotic_i18n::tr("Download"))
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
        let used_by_think = settings.summarizer_backend == connection;
        let used_by_ask = settings.ask_model_backend == connection;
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
                            back_page.update(cx, |page, cx| {
                                page.models.page = ModelsPage::NonOfficial;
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
        let tab_data = self.data.clone();
        let connection_role = self.models.connection_role;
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
                    page.models.connection = TABS[index];
                    page.models.saved = None;
                    cx.notify();
                });
                if connection_role == ConnectionRole::Ask {
                    tab_data.update(cx, |data, cx| {
                        data.update_settings(|s| s.ask_model_backend = TABS[index], cx)
                    });
                } else if matches!(
                    TABS[index],
                    SummarizerBackend::CodexConfig | SummarizerBackend::ClaudePlan
                ) {
                    tab_data.update(cx, |data, cx| {
                        data.update_settings(|s| s.summarizer_backend = TABS[index], cx)
                    });
                }
            },
            cx,
        );
        let use_data = self.data.clone();
        let ask_data = self.data.clone();
        let use_page = page.clone();
        let ask_page = page.clone();
        let used_row = h_flex()
            .gap(px(8.))
            .items_center()
            .child(ui::icon(
                if used_by_think || used_by_ask {
                    Ico::CircleCheck
                } else {
                    Ico::Network
                },
                px(14.),
                lb.text_secondary,
            ))
            .child(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(match (used_by_think, used_by_ask) {
                        (true, true) => getnotic_i18n::tr("Used by Think and Ask"),
                        (true, false) => getnotic_i18n::tr("Used by Think"),
                        (false, true) => getnotic_i18n::tr("Used by Ask"),
                        (false, false) => getnotic_i18n::tr("Available for Think and Ask"),
                    }),
            )
            .when(!used_by_think, |this| {
                this.child(
                    Button::new("settings-use-connection")
                        .outline()
                        .xsmall()
                        .label(getnotic_i18n::tr("Use for Think"))
                        .on_click(move |_, _, cx| {
                            use_page.update(cx, |page, cx| {
                                page.models.connection_role = ConnectionRole::Think;
                                cx.notify();
                            });
                            use_data.update(cx, |data, cx| {
                                data.update_settings(|s| s.summarizer_backend = connection, cx)
                            })
                        }),
                )
            })
            .when(!used_by_ask, |this| {
                this.child(
                    Button::new("settings-use-connection-for-ask")
                        .outline()
                        .xsmall()
                        .label(getnotic_i18n::tr("Use for Ask"))
                        .on_click(move |_, _, cx| {
                            ask_page.update(cx, |page, cx| {
                                page.models.connection_role = ConnectionRole::Ask;
                                cx.notify();
                            });
                            ask_data.update(cx, |data, cx| {
                                data.update_settings(|s| s.ask_model_backend = connection, cx)
                            })
                        }),
                )
            });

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
        if connection_role == ConnectionRole::Think {
            form = form.child(used_row);
        }
        let transcription_data = self.data.clone();
        let transcription_provider = match &settings.transcription_config.default {
            TranscriptionProviderConfig::Remote { provider, .. } => *provider,
            _ => RemoteTranscriptionProvider::Generic,
        };
        let transcription = Section::new(getnotic_i18n::tr("Live transcription model")).row(
            "settings.remoteTranscription",
            settings_row::content_row(
                "settings.remoteTranscription",
                v_flex()
                    .gap(px(8.))
                    .child(settings_row::segmented(
                        "settings-remote-transcription-provider",
                        &["Deepgram", "Groq"],
                        match transcription_provider {
                            RemoteTranscriptionProvider::Deepgram => 0,
                            RemoteTranscriptionProvider::Groq => 1,
                            RemoteTranscriptionProvider::Generic => 0,
                        },
                        move |index, _, cx| {
                            let provider = if index == 0 {
                                RemoteTranscriptionProvider::Deepgram
                            } else {
                                RemoteTranscriptionProvider::Groq
                            };
                            transcription_data.update(cx, |data, cx| {
                                data.update_settings(
                                    |s| {
                                        set_remote_speech_provider(s, provider);
                                    },
                                    cx,
                                )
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
                                div()
                                    .flex_1()
                                    .child(Input::new(&self.models.api_key).mask_toggle()),
                            )
                            .child({
                                let key_data = self.data.clone();
                                let key_input = self.models.api_key.clone();
                                let transcription_url = self.models.transcription_url.clone();
                                let transcription_model = self.models.transcription_model.clone();
                                Button::new("settings-save-transcription")
                                    .outline()
                                    .small()
                                    .label(getnotic_i18n::tr("Save transcription settings"))
                                    .on_click(move |_, window, cx| {
                                        let key = key_input.read(cx).value().trim().to_string();
                                        if key.is_empty() {
                                            return;
                                        }
                                        let provider = match transcription_provider {
                                            RemoteTranscriptionProvider::Deepgram => {
                                                getnotic_engine::secrets::ProviderSecret::Deepgram
                                            }
                                            RemoteTranscriptionProvider::Groq => {
                                                getnotic_engine::secrets::ProviderSecret::Groq
                                            }
                                            RemoteTranscriptionProvider::Generic => return,
                                        };
                                        let base_url =
                                            transcription_url.read(cx).value().trim().to_string();
                                        let model =
                                            transcription_model.read(cx).value().trim().to_string();
                                        key_data.update(cx, |data, cx| {
                                            data.update_settings(
                                                |s| {
                                                    let config =
                                                        TranscriptionProviderConfig::Remote {
                                                            provider: transcription_provider,
                                                            model,
                                                            base_url,
                                                        };
                                                    s.transcription_config.default = config.clone();
                                                    s.remote_transcription_config = Some(config);
                                                },
                                                cx,
                                            );
                                            data.request(
                                                AppEvent::SaveProviderApiKey(provider, key),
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
        let show_text = settings.summarizer_backend != SummarizerBackend::BuiltIn
            || settings.ask_model_backend != SummarizerBackend::BuiltIn;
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
            form =
                form.child(self.codex_form(self.models.connection_role == ConnectionRole::Ask, cx));
        }
        let model_input = match (is_ollama, self.models.connection_role) {
            (true, ConnectionRole::Think) => &self.models.ollama_model,
            (true, ConnectionRole::Ask) => &self.models.ask_ollama_model,
            (false, ConnectionRole::Think) => &self.models.openai_model,
            (false, ConnectionRole::Ask) => &self.models.ask_openai_model,
        };
        let ask = self.models.connection_role == ConnectionRole::Ask;
        if is_codex {
            // Codex CLI owns its endpoint and credentials.
        } else if is_ollama {
            form = form.child(field(
                getnotic_i18n::tr("Server URL"),
                &self.models.ollama_url,
                cx,
            ));
            if !ask {
                form = form.child(field(getnotic_i18n::tr("Model ID"), model_input, cx));
            }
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
            if !ask {
                form = form.child(field(getnotic_i18n::tr("Model ID"), model_input, cx));
            }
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
        let ask = self.models.connection_role == ConnectionRole::Ask;
        self.update_settings(
            move |s| {
                if ollama {
                    s.ollama_base_url = url;
                    if ask {
                        s.ask_ollama_model = model;
                    } else {
                        s.ollama_model = model;
                    }
                } else {
                    s.openai_base_url = url;
                    if ask {
                        s.ask_openai_model = model;
                    } else {
                        s.openai_model = model;
                    }
                }
            },
            cx,
        );
        self.models.saved = Some(getnotic_i18n::tr("Saved").into());
        cx.notify();
    }
}

fn confirm_hide_note_source(
    data: Entity<AppData>,
    official: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let source = getnotic_i18n::tr(if official {
        "Official notes"
    } else {
        "Local notes"
    });
    let title = getnotic_i18n::format("Hide {0}?", &[("0", source.to_string())]);
    let message = getnotic_i18n::format(
        "This hides {0} from Audio notes navigation. Existing data will be preserved.",
        &[("0", source.to_string())],
    );
    window.open_dialog(cx, move |dialog, _, cx| {
        let lb = cx.lb().clone();
        let data = data.clone();
        let title = title.clone();
        let message = message.clone();
        dialog
            .w(px(440.))
            .title(
                div()
                    .text_size(ty::COLUMN_TITLE)
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(ty::BODY)
                    .text_color(lb.text_secondary)
                    .child(crate::ui::text::paragraph(message)),
            )
            .footer(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        crate::ui::controls::bordered(
                            "hide-note-source-cancel",
                            getnotic_i18n::tr("Cancel"),
                        )
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("hide-note-source-confirm")
                            .danger()
                            .label(getnotic_i18n::tr("Hide"))
                            .on_click(move |_, window, cx| {
                                data.update(cx, |data, cx| {
                                    data.update_settings(
                                        |settings| {
                                            if official {
                                                settings.official_notes_enabled = false;
                                            } else {
                                                settings.local_notes_enabled = false;
                                            }
                                        },
                                        cx,
                                    );
                                });
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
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

fn nonempty_model(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

fn ask_model_for_backend(settings: &Settings, backend: SummarizerBackend) -> String {
    match backend {
        SummarizerBackend::BuiltIn => {
            nonempty_model(&settings.ask_built_in_model_id, &settings.built_in_model_id)
        }
        SummarizerBackend::Ollama => {
            nonempty_model(&settings.ask_ollama_model, &settings.ollama_model)
        }
        SummarizerBackend::OpenAICompatible => {
            nonempty_model(&settings.ask_openai_model, &settings.openai_model)
        }
        SummarizerBackend::ClaudePlan => {
            nonempty_model(&settings.ask_claude_plan_model, &settings.claude_plan_model)
        }
        SummarizerBackend::CodexConfig => getnotic_ai::plans::codex::provider()
            .map(|provider| nonempty_model(&settings.ask_codex_model, &provider.model))
            .unwrap_or_else(|_| getnotic_i18n::tr("Codex CLI default").to_string()),
    }
}

fn remote_ask_backend(settings: &Settings) -> SummarizerBackend {
    if !settings.ask_ollama_model.trim().is_empty() {
        SummarizerBackend::Ollama
    } else {
        SummarizerBackend::OpenAICompatible
    }
}

fn set_ask_source(settings: &mut Settings, remote: bool, preferred_remote: SummarizerBackend) {
    settings.ask_model_backend = if remote {
        if settings.ask_model_backend == SummarizerBackend::BuiltIn {
            if preferred_remote == SummarizerBackend::BuiltIn {
                remote_ask_backend(settings)
            } else {
                preferred_remote
            }
        } else {
            settings.ask_model_backend
        }
    } else {
        SummarizerBackend::BuiltIn
    };
}

fn ask_plan_model_name(settings: &Settings, backend: SummarizerBackend) -> String {
    let model = ask_model_for_backend(settings, backend);
    let label = getnotic_i18n::tr(backend.label());
    if model.is_empty() {
        if backend == SummarizerBackend::ClaudePlan {
            format!("{} · {label}", getnotic_i18n::tr("Claude Code default"))
        } else {
            label.to_string()
        }
    } else {
        format!("{model} · {label}")
    }
}

pub(super) fn ask_model_label(settings: &Settings) -> String {
    let model = ask_model_for_backend(settings, settings.ask_model_backend);
    match settings.ask_model_backend {
        SummarizerBackend::BuiltIn => model_name(&model),
        SummarizerBackend::Ollama if model.is_empty() => getnotic_i18n::tr("Ollama").into(),
        SummarizerBackend::OpenAICompatible if model.is_empty() => {
            getnotic_i18n::tr("OpenAI-compatible server").into()
        }
        SummarizerBackend::ClaudePlan => ask_plan_model_name(settings, settings.ask_model_backend),
        backend => format!("{} · {}", model, getnotic_i18n::tr(backend.label())),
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
    AskLocal,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConnectionRole {
    Think,
    Ask,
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
    use getnotic_core::settings::SummarizerBackend;

    #[test]
    fn local_and_remote_sources_share_the_nonofficial_page() {
        assert!(matches!(
            ModelsPage::from_source(ModelSource::Official),
            ModelsPage::Official
        ));
        assert!(matches!(
            ModelsPage::from_source(ModelSource::Local),
            ModelsPage::NonOfficial
        ));
        assert!(matches!(
            ModelsPage::from_source(ModelSource::Remote),
            ModelsPage::NonOfficial
        ));
    }

    #[test]
    fn model_labels_are_stable() {
        assert_eq!(size_label(2_740_937_888), "2.7 GB");
        assert_eq!(size_label(730_895_584), "731 MB");
        assert_eq!(model_name("qwen3.5-4b"), "Qwen3.5 4B");
    }

    #[test]
    fn ask_model_override_is_independent_and_empty_value_follows_connection() {
        let mut settings = Settings {
            ollama_model: "shared-model".into(),
            ask_ollama_model: String::new(),
            ..Settings::default()
        };
        assert_eq!(
            ask_model_for_backend(&settings, SummarizerBackend::Ollama),
            "shared-model"
        );

        settings.ask_ollama_model = "ask-model".into();
        assert_eq!(
            ask_model_for_backend(&settings, SummarizerBackend::Ollama),
            "ask-model"
        );
        assert_eq!(settings.ollama_model, "shared-model");
    }

    #[test]
    fn switching_global_ask_to_remote_preserves_available_provider_choice() {
        let mut settings = Settings {
            ollama_model: "think-ollama-model".into(),
            ask_ollama_model: "ask-model".into(),
            ..Settings::default()
        };
        assert_eq!(remote_ask_backend(&settings), SummarizerBackend::Ollama);

        settings.ask_ollama_model.clear();
        assert_eq!(
            remote_ask_backend(&settings),
            SummarizerBackend::OpenAICompatible
        );
    }

    #[test]
    fn changing_global_ask_source_never_changes_think() {
        let mut settings = Settings {
            summarizer_backend: SummarizerBackend::Ollama,
            ollama_model: "think-model".into(),
            ask_model_backend: SummarizerBackend::BuiltIn,
            ..Settings::default()
        };
        set_ask_source(&mut settings, true, SummarizerBackend::OpenAICompatible);
        assert_eq!(
            settings.ask_model_backend,
            SummarizerBackend::OpenAICompatible
        );
        assert_eq!(settings.summarizer_backend, SummarizerBackend::Ollama);

        set_ask_source(&mut settings, false, SummarizerBackend::OpenAICompatible);
        assert_eq!(settings.ask_model_backend, SummarizerBackend::BuiltIn);
        assert_eq!(settings.summarizer_backend, SummarizerBackend::Ollama);
    }

    #[test]
    fn global_ask_returns_to_codex_after_local_toggle() {
        let mut settings = Settings {
            ask_model_backend: SummarizerBackend::CodexConfig,
            ..Settings::default()
        };
        set_ask_source(&mut settings, false, SummarizerBackend::CodexConfig);
        assert_eq!(settings.ask_model_backend, SummarizerBackend::BuiltIn);
        set_ask_source(&mut settings, true, SummarizerBackend::CodexConfig);
        assert_eq!(settings.ask_model_backend, SummarizerBackend::CodexConfig);
    }

    #[test]
    fn global_ask_local_uses_the_single_think_model_source() {
        let settings = Settings {
            built_in_model_id: "qwen3.5-4b".into(),
            ask_built_in_model_id: String::new(),
            ..Settings::default()
        };
        assert_eq!(
            ask_model_for_backend(&settings, SummarizerBackend::BuiltIn),
            "qwen3.5-4b"
        );
    }
}
