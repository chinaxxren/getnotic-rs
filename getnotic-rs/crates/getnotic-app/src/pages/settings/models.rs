//! Models (`ModelsView.swift`, `ModelStackOverviewView.swift`,
//! `ModelConnectionsView.swift`): the Transcribe and Think models
//! roles, remote servers, storage, the processing budget and server
//! connections.
//!
//! Names and sizes come from the catalogs: `getnotic_ai::catalog` for text
//! models, `getnotic_speech::models` for speech, `getnotic_ai::runtime` for
//! the llama.cpp binaries.

use crate::i18n::h_flex;
use getnotic_core::settings::{
    GenerationBudget, ModelSource, RemoteTranscriptionProvider, SubscriptionPlan,
    SummarizerBackend, TranscriptionProviderConfig,
};
use getnotic_core::{LibraryPaths, Settings};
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
use std::path::{Path, PathBuf};

use super::{Section, SettingsPage};
use crate::state::{AppData, AppEvent, DownloadProgress};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico, settings_row};

/// A picker entry: label, whether it is current, and how to select it.
type ModelChoice = (SharedString, bool, Box<dyn Fn(&mut Settings)>);

fn local_text_model_choices(settings: &Settings, installed: &[String]) -> Vec<ModelChoice> {
    getnotic_ai::catalog::think_entries()
        .filter(|model| installed.iter().any(|id| id == model.id))
        .map(|model| {
            let id = model.id;
            (
                SharedString::from(format!(
                    "{} · {}",
                    model.display_name,
                    size_label(model.size_bytes)
                )),
                settings.built_in_model_id == id,
                Box::new(move |s: &mut Settings| s.built_in_model_id = id.into())
                    as Box<dyn Fn(&mut Settings)>,
            )
        })
        .collect()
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

#[derive(Clone, Copy)]
struct LanguageSupport {
    codes: &'static [&'static str],
    optimized: &'static [&'static str],
}

fn transcription_language_support(id: &str) -> Option<LanguageSupport> {
    if id == getnotic_engine::r2t2::local::ID {
        return Some(LanguageSupport {
            codes: getnotic_engine::r2t2::local::SUPPORTED_LANGUAGES,
            optimized: getnotic_engine::r2t2::local::OPTIMIZED_LANGUAGES,
        });
    }
    getnotic_speech::models::find(id)
        .filter(|model| model.is_transcription() && !model.languages.is_empty())
        .map(|model| LanguageSupport {
            codes: model.languages,
            optimized: &[],
        })
}

fn open_transcription_languages(
    id: String,
    support: LanguageSupport,
    window: &mut Window,
    cx: &mut App,
) {
    let model_name = model_name(&id);
    let palette = cx.lb().clone();
    let labels = support
        .codes
        .iter()
        .map(|code| (*code, crate::i18n::speech_language_label(code)))
        .collect::<Vec<_>>();
    let optimized = support.optimized;
    let count = labels.len();

    window.open_dialog(cx, move |dialog, _, _| {
        let language_chips = |codes: &[(&str, String)], emphasized: bool| {
            codes
                .iter()
                .map(|(code, label)| {
                    let highlighted = emphasized && optimized.contains(code);
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(if highlighted {
                            palette.accent_text.opacity(0.28)
                        } else {
                            palette.separator
                        })
                        .bg(if highlighted {
                            palette.accent_wash
                        } else {
                            palette.chip_fill
                        })
                        .text_size(ty::CONTROL)
                        .text_color(if highlighted {
                            palette.accent_text
                        } else {
                            palette.text
                        })
                        .child(label.clone())
                })
                .collect::<Vec<_>>()
        };

        let header = h_flex()
            .gap(px(12.))
            .items_center()
            .child(
                div()
                    .size(px(36.))
                    .flex_none()
                    .rounded(px(10.))
                    .bg(palette.accent_wash)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(crate::ui::icon(
                        Ico::Languages,
                        px(18.),
                        palette.accent_text,
                    )),
            )
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(getnotic_i18n::tr("Recognition languages")),
                    )
                    .child(
                        div()
                            .text_size(ty::SECONDARY)
                            .text_color(palette.text_secondary)
                            .child(getnotic_i18n::format(
                                "{model} · {count} languages",
                                &[("model", model_name.clone()), ("count", count.to_string())],
                            )),
                    ),
            );

        let mut body = v_flex().gap(px(12.)).pt(px(4.));
        if !optimized.is_empty() {
            let (primary, additional): (Vec<_>, Vec<_>) = labels
                .iter()
                .cloned()
                .partition(|(code, _)| optimized.contains(code));
            body = body
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .child(getnotic_i18n::tr("Optimized languages")),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(language_chips(&primary, true)),
                )
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_secondary)
                        .pt(px(4.))
                        .child(getnotic_i18n::tr("Cross-lingual recognition")),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(8.))
                        .children(language_chips(&additional, false)),
                )
                .child(
                    div()
                        .text_size(ty::CAPTION)
                        .text_color(palette.text_tertiary)
                        .child(getnotic_i18n::tr(
                            "Recognition quality may vary outside the optimized languages.",
                        )),
                );
        } else {
            body = body.child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(language_chips(&labels, false)),
            );
        }

        dialog
            .w(px(520.))
            .title(header)
            .child(
                div()
                    .id("transcription-language-list")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .child(body),
            )
            .footer(
                h_flex()
                    .w_full()
                    .pt(px(12.))
                    .border_t_1()
                    .border_color(palette.separator)
                    .justify_end()
                    .child(
                        Button::new("transcription-languages-close")
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Close"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

pub(crate) fn set_local_speech_model(settings: &mut Settings, model: &str) {
    settings.r2t2_live_transcription = false;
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
        getnotic_engine::r2t2::local::ID => return "Confucius4-R2T2".into(),
        getnotic_ai::pdf_ocr::MODEL_ID => return getnotic_ai::pdf_ocr::DISPLAY_NAME.into(),
        getnotic_ai::pdf_ocr::PDFIUM_ID => {
            return getnotic_ai::pdf_ocr::PDFIUM_DISPLAY_NAME.into();
        }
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
    if id == getnotic_ai::pdf_ocr::MODEL_ID {
        return getnotic_ai::pdf_ocr::total_size();
    }
    if id == getnotic_ai::pdf_ocr::PDFIUM_ID {
        return getnotic_ai::pdf_ocr::pdfium_download_bytes();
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
    ids.extend(getnotic_engine::local_text_requirements(settings));
    if settings.semantic_search_enabled {
        ids.push(getnotic_ai::catalog::EMBEDDING_MODEL_ID.to_string());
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
    if id == getnotic_ai::pdf_ocr::MODEL_ID {
        return getnotic_i18n::tr("Recognizes scanned PDF pages on this PC");
    }
    if id == getnotic_ai::pdf_ocr::PDFIUM_ID {
        return getnotic_i18n::tr("Renders PDF pages for local OCR");
    }
    if id == getnotic_engine::r2t2::local::ID {
        return getnotic_i18n::tr("Live transcription model");
    }
    if id == RUNTIME_ID {
        return getnotic_i18n::tr("Runs Think and search models");
    }
    if id == getnotic_ai::catalog::EMBEDDING_MODEL_ID {
        return getnotic_i18n::tr("Search by meaning");
    }
    if getnotic_ai::catalog::entry(id).is_some() {
        return getnotic_i18n::tr("Text model");
    }
    match getnotic_speech::models::find(id).map(|m| m.kind) {
        Some(getnotic_speech::models::ModelKind::Transcription(_)) => {
            getnotic_i18n::tr("Transcribe model")
        }
        Some(getnotic_speech::models::ModelKind::VoiceActivity) => {
            getnotic_i18n::tr("Finds speech in recordings")
        }
        Some(getnotic_speech::models::ModelKind::SpeakerSegmentation) => {
            getnotic_i18n::tr("Separates speakers")
        }
        Some(getnotic_speech::models::ModelKind::SpeakerEmbedding) => {
            getnotic_i18n::tr("Distinguishes voices")
        }
        None => getnotic_i18n::tr("Model"),
    }
}

fn model_files_present(paths: &LibraryPaths, id: &str) -> bool {
    if id == getnotic_ai::pdf_ocr::MODEL_ID {
        return getnotic_ai::pdf_ocr::model_dir(paths).is_dir();
    }
    if id == getnotic_ai::pdf_ocr::PDFIUM_ID {
        return getnotic_ai::pdf_ocr::pdfium_dir(paths).is_dir();
    }
    if id == RUNTIME_ID {
        return paths.runtimes_dir().join("llama-cpp").is_dir();
    }
    if id == getnotic_engine::r2t2::local::ID {
        return paths.models_dir().join(id).is_dir();
    }
    if let Some(model) = getnotic_speech::models::find(id) {
        let directory = getnotic_speech::models::model_dir(paths, model);
        return directory.is_dir()
            || paths
                .models_dir()
                .join("speech/.downloads")
                .read_dir()
                .is_ok_and(|mut entries| {
                    entries.any(|entry| {
                        entry
                            .ok()
                            .is_some_and(|entry| entry.file_name().to_string_lossy().contains(id))
                    })
                });
    }
    getnotic_ai::catalog::entry(id)
        .is_some_and(|entry| getnotic_ai::catalog::model_path(paths, entry).exists())
}

/// "2.7 GB", "730 MB".
pub fn size_label(bytes: u64) -> String {
    if (1_000..1_000_000).contains(&bytes) {
        return getnotic_i18n::format("{0} KB", &[("0", bytes.div_ceil(1_000).to_string())]);
    }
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
    storage_usage: Option<Result<StorageUsage, ()>>,
    storage_usage_loading: bool,
    resource_tab: ResourceTab,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ResourceTab {
    #[default]
    Transcription,
    Text,
    Search,
    Runtime,
}

impl ResourceTab {
    const ALL: [Self; 4] = [Self::Transcription, Self::Text, Self::Search, Self::Runtime];
    const LABELS: [&'static str; 4] = [
        "Transcription models",
        "Text models",
        "Search & OCR",
        "Runtime & tools",
    ];
}

#[derive(Clone, Copy, Default)]
struct StorageUsage {
    meetings: u64,
    documents: u64,
    models: u64,
    runtimes: u64,
    staged_audio: u64,
    activity: u64,
    other: u64,
    update_cache: u64,
}

impl StorageUsage {
    fn total(self) -> u64 {
        self.meetings
            .saturating_add(self.documents)
            .saturating_add(self.models)
            .saturating_add(self.runtimes)
            .saturating_add(self.staged_audio)
            .saturating_add(self.activity)
            .saturating_add(self.other)
            .saturating_add(self.update_cache)
    }
}

fn storage_usage(paths: &LibraryPaths, documents_root: &Path) -> std::io::Result<StorageUsage> {
    use std::collections::HashSet;

    let mut seen = HashSet::new();
    let mut usage = StorageUsage::default();
    usage.meetings = directory_bytes(&paths.meetings_dir(), &mut seen)?;
    usage.staged_audio = directory_bytes(&paths.root().join("link-download-audio"), &mut seen)?;
    usage.models = directory_bytes(&paths.models_dir(), &mut seen)?;
    usage.runtimes = directory_bytes(&paths.runtimes_dir(), &mut seen)?;
    usage.activity = directory_bytes(&paths.activity_dir(), &mut seen)?;
    usage.update_cache = directory_bytes(&paths.updates_dir(), &mut seen)?;
    usage.other = directory_bytes(&paths.journal_dir(), &mut seen)?
        .saturating_add(directory_bytes(&paths.logs_dir(), &mut seen)?);
    for name in [
        "getnoticv3.sqlite",
        "getnoticv3.sqlite-wal",
        "getnoticv3.sqlite-shm",
        "settings.json",
    ] {
        usage.other = usage
            .other
            .saturating_add(file_bytes(&paths.root().join(name), &mut seen)?);
    }
    for name in [
        "library.sqlite3",
        "library.sqlite3-wal",
        "library.sqlite3-shm",
    ] {
        usage.documents = usage
            .documents
            .saturating_add(file_bytes(&documents_root.join(name), &mut seen)?);
    }
    usage.documents = usage
        .documents
        .saturating_add(directory_bytes(&documents_root.join("assets"), &mut seen)?);
    Ok(usage)
}

fn directory_bytes(
    path: &Path,
    seen: &mut std::collections::HashSet<PathBuf>,
) -> std::io::Result<u64> {
    let mut pending = vec![path.to_path_buf()];
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_file() {
            bytes = bytes.saturating_add(file_bytes(&path, seen)?);
        } else if metadata.is_dir() {
            let entries = match std::fs::read_dir(path) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            for entry in entries {
                pending.push(entry?.path());
            }
        }
    }
    Ok(bytes)
}

fn file_bytes(path: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> std::io::Result<u64> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Ok(0);
    }
    let identity = match path.canonicalize() {
        Ok(identity) => identity,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    if seen.insert(identity) {
        Ok(metadata.len())
    } else {
        Ok(0)
    }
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
            storage_usage: None,
            storage_usage_loading: false,
            resource_tab: ResourceTab::default(),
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
        let data = self.data.clone();
        let downloads = Section::new(None).row(
            "settings.modelDownloadsLink",
            settings_row::content_row(
                "settings.modelDownloadsLink",
                h_flex()
                    .w_full()
                    .gap(px(12.))
                    .items_center()
                    .child(div().flex_1().child(settings_row::help(
                        getnotic_i18n::tr("Download and manage models, runtimes, and local tools."),
                        cx,
                    )))
                    .child(
                        Button::new("settings-open-model-downloads")
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Local resources"))
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| {
                                    data.open_settings(
                                        crate::state::SettingsCategory::Resources,
                                        cx,
                                    )
                                })
                            }),
                    ),
                false,
                cx,
            ),
        );
        let mut sections = self.combined_models(window, cx);
        sections.insert(0, downloads);
        sections
    }

    fn combined_models(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let settings = self.data.read(cx).settings.clone();
        let speech_remote = is_remote_speech(&settings);
        let text_remote = settings.summarizer_backend != SummarizerBackend::BuiltIn;
        let [mut transcription, mut text_model, local_settings] = self.active_models(cx);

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
        vec![transcription, text_model, local_settings]
    }

    fn active_models(&mut self, cx: &mut Context<Self>) -> [Section; 3] {
        let (settings, status, downloads) = {
            let data = self.data.read(cx);
            (
                data.settings.clone(),
                data.models.clone(),
                data.downloads.clone(),
            )
        };
        let lb = cx.lb().clone();
        // Offline transcription needs voice detection and speaker separation.
        let mut speech_needs = configured_speech_model(&settings)
            .into_iter()
            .collect::<Vec<_>>();
        speech_needs.extend(getnotic_speech::models::supporting_ids(true));
        let think_needs = getnotic_engine::local_text_requirements(&settings);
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
            if settings.r2t2_live_transcription {
                speech_needs = vec![getnotic_engine::r2t2::local::ID.into(), RUNTIME_ID.into()];
            }
            roles = roles.row(
                "settings.transcriptionModel",
                self.role_row(
                    RoleRow {
                        id: "settings.transcriptionModel",
                        model: if settings.r2t2_live_transcription {
                            model_name(getnotic_engine::r2t2::local::ID)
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
        let local_model = self.role_row(
            RoleRow {
                id: "settings.builtInModelID",
                model: model_name(&settings.built_in_model_id),
                remote: None,
                ready: if text_remote {
                    think_needs.iter().all(|id| status.installed.contains(id))
                } else {
                    status.think_ready
                },
                downloading: progress(&think_needs),
                installed: status.installed.clone(),
            },
            RoleChoices::ThinkLocal,
            cx,
        );
        text_role = text_role.row(
            "settings.builtInModelID",
            v_flex()
                .when(text_remote, |column| {
                    column.child(div().px(px(14.)).pt(px(12.)).child(settings_row::help(
                        getnotic_i18n::tr("Local text model"),
                        cx,
                    )))
                })
                .child(local_model),
        );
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
        let runtime_progress = downloads.get(RUNTIME_ID);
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
            None => getnotic_i18n::tr("Current model unavailable").to_string(),
        };
        let runtime_missing = status.runtime_backend.is_none();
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
                            .when(runtime_missing, |this| {
                                this.child(
                                    Button::new("settings-runtime-download")
                                        .outline()
                                        .small()
                                        .label(getnotic_i18n::tr("Local resources"))
                                        .on_click(move |_, _, cx| {
                                            runtime_data.update(cx, |data, cx| {
                                                data.open_settings(
                                                    crate::state::SettingsCategory::Resources,
                                                    cx,
                                                )
                                            });
                                        }),
                                )
                            }),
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
        [roles, text_role, local_settings]
    }

    pub(super) fn resource_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let paths = self.data.read(cx).library.paths().clone();
        let open_dir = paths.root().to_path_buf();
        let library_root = paths.root().to_path_buf();
        let selected_tab = self.models.resource_tab;
        let page = cx.entity();
        let tabs = settings_row::segmented(
            "settings-resource-tabs",
            &ResourceTab::LABELS,
            ResourceTab::ALL
                .iter()
                .position(|tab| *tab == selected_tab)
                .unwrap_or(0),
            move |index, _, cx| {
                if let Some(tab) = ResourceTab::ALL.get(index).copied() {
                    page.update(cx, |page, cx| {
                        page.models.resource_tab = tab;
                        cx.notify();
                    });
                }
            },
            cx,
        );
        let controls = Section::new(None).row(
            "settings.modelStorage",
            settings_row::content_row(
                "settings.modelStorage",
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .child(tabs)
                    .child(div().flex_1())
                    .child(
                        Button::new("manage-open-model-folder")
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Show in Folder"))
                            .on_click(move |_, _, cx| {
                                cx.open_with_system(if open_dir.is_dir() {
                                    &open_dir
                                } else {
                                    &library_root
                                })
                            }),
                    ),
                false,
                cx,
            ),
        );
        let mut sections = vec![controls];
        let groups: Vec<(&str, Vec<String>)> = match selected_tab {
            ResourceTab::Transcription => {
                let mut live = vec![getnotic_engine::r2t2::local::ID.into()];
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                live.push("cohere-transcribe-2.0-nano".into());
                let speech = getnotic_speech::models::transcription_models()
                    .iter()
                    .filter(|model| model.id != "cohere-transcribe-2.0-nano")
                    .map(|model| model.id.to_string())
                    .collect();
                vec![
                    ("Live transcription models", live),
                    ("Non-live transcription models", speech),
                ]
            }
            ResourceTab::Text => vec![(
                "Text models",
                getnotic_ai::catalog::catalog()
                    .iter()
                    .filter(|model| model.kind == getnotic_ai::ModelKind::Text && model.think)
                    .map(|model| model.id.to_string())
                    .collect(),
            )],
            ResourceTab::Search => vec![
                (
                    "Search models",
                    vec![getnotic_ai::catalog::EMBEDDING_MODEL_ID.into()],
                ),
                (
                    "PDF OCR models",
                    vec![getnotic_ai::pdf_ocr::MODEL_ID.into()],
                ),
                (
                    "Runtime components",
                    vec![getnotic_ai::pdf_ocr::PDFIUM_ID.into()],
                ),
            ],
            ResourceTab::Runtime => vec![("Runtime components", vec![RUNTIME_ID.into()])],
        };
        for (title, ids) in groups {
            let mut section = Section::new(getnotic_i18n::tr(title));
            for id in ids {
                section = section.row("settings.modelStorage", self.managed_model_row(id, cx));
            }
            sections.push(section);
        }
        if selected_tab == ResourceTab::Transcription {
            let data = self.data.read(cx);
            let mut components = Section::new(getnotic_i18n::tr("Transcription components")).row(
                "settings.modelStorage",
                settings_row::content_row(
                    "transcription-components-help",
                    settings_row::help(
                        getnotic_i18n::tr("Installed automatically with any transcription model."),
                        cx,
                    ),
                    false,
                    cx,
                ),
            );
            for component in getnotic_speech::models::supporting_models() {
                let id = component.id;
                let installed = data.models.installed.iter().any(|item| item == id);
                components = components.row(
                    "settings.modelStorage",
                    settings_row::row(
                        SharedString::from(format!("component-{id}")),
                        component.display_name,
                        Some(
                            format!(
                                "{} · {}",
                                model_purpose(id),
                                size_label(component.archive.size)
                            )
                            .into(),
                        ),
                        settings_row::value(
                            getnotic_i18n::tr(if installed {
                                "Installed"
                            } else {
                                "Not installed"
                            }),
                            cx,
                        ),
                        false,
                        cx,
                    ),
                );
            }
            sections.push(components);
        }
        if selected_tab == ResourceTab::Runtime {
            let mut tools = Section::new(getnotic_i18n::tr("Media tools"));
            for tool in getnotic_engine::link_download::Tool::ALL {
                tools = tools.row("settings.modelStorage", self.managed_tool_row(tool, cx));
            }
            sections.push(tools);
        }
        sections
    }

    fn managed_tool_row(
        &self,
        tool: getnotic_engine::link_download::Tool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use getnotic_engine::link_download::{ToolStatus, tool_status};

        let (status, progress) = {
            let data = self.data.read(cx);
            (
                tool_status(data.library.paths(), tool),
                data.downloads.get(tool.resource_id()).cloned(),
            )
        };
        let lb = cx.lb().clone();
        let status_label = if let Some(download) = &progress {
            if download.error.is_some() {
                getnotic_i18n::tr("Download failed").to_string()
            } else {
                getnotic_i18n::format(
                    "Downloading · {0}%",
                    &[("0", format!("{}", (download.fraction() * 100.).round()))],
                )
            }
        } else {
            getnotic_i18n::tr(match status {
                ToolStatus::AppManaged => "Downloaded",
                ToolStatus::SystemProvided => "System provided",
                ToolStatus::UpdateRequired => "Update required",
                ToolStatus::Missing => "Not downloaded",
            })
            .to_string()
        };
        let detail = if status == ToolStatus::SystemProvided && progress.is_none() {
            status_label
        } else {
            format!(
                "{} · {} · {}",
                status_label,
                size_label(tool.download_bytes()),
                tool.version()
            )
        };
        let action: AnyElement = if progress
            .as_ref()
            .is_some_and(|download| download.error.is_none())
        {
            let data = self.data.clone();
            Button::new(SharedString::from(format!(
                "resource-cancel-{}",
                tool.resource_id()
            )))
            .outline()
            .small()
            .label(getnotic_i18n::tr("Cancel"))
            .on_click(move |_, _, cx| {
                data.update(cx, |data, cx| {
                    data.request(
                        AppEvent::CancelResource(getnotic_engine::ResourceId::Tool(tool)),
                        cx,
                    )
                })
            })
            .into_any_element()
        } else {
            match status {
                ToolStatus::AppManaged => {
                    let data = self.data.clone();
                    Button::new(SharedString::from(format!(
                        "resource-delete-{}",
                        tool.resource_id()
                    )))
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Delete"))
                    .on_click(move |_, window, cx| {
                        confirm_remove_tool(data.clone(), tool, window, cx)
                    })
                    .into_any_element()
                }
                ToolStatus::SystemProvided => div().into_any_element(),
                ToolStatus::UpdateRequired => {
                    let download_data = self.data.clone();
                    let delete_data = self.data.clone();
                    h_flex()
                        .gap(px(6.))
                        .child(
                            Button::new(SharedString::from(format!(
                                "resource-update-{}",
                                tool.resource_id()
                            )))
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Update"))
                            .on_click(move |_, _, cx| {
                                download_data.update(cx, |data, cx| {
                                    data.request(
                                        AppEvent::DownloadResource(
                                            getnotic_engine::ResourceId::Tool(tool),
                                        ),
                                        cx,
                                    )
                                })
                            }),
                        )
                        .child(
                            Button::new(SharedString::from(format!(
                                "resource-delete-partial-{}",
                                tool.resource_id()
                            )))
                            .outline()
                            .small()
                            .label(getnotic_i18n::tr("Delete"))
                            .on_click(move |_, window, cx| {
                                confirm_remove_tool(delete_data.clone(), tool, window, cx)
                            }),
                        )
                        .into_any_element()
                }
                ToolStatus::Missing => {
                    let data = self.data.clone();
                    Button::new(SharedString::from(format!(
                        "resource-download-{}",
                        tool.resource_id()
                    )))
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Download"))
                    .on_click(move |_, _, cx| {
                        data.update(cx, |data, cx| {
                            data.request(
                                AppEvent::DownloadResource(getnotic_engine::ResourceId::Tool(tool)),
                                cx,
                            )
                        })
                    })
                    .into_any_element()
                }
            }
        };

        settings_row::content_row(
            SharedString::from(format!("manage-tool-{}", tool.resource_id())),
            h_flex()
                .w_full()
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(lb.text)
                                .child(tool.label()),
                        )
                        .child(
                            div()
                                .text_size(ty::SECONDARY)
                                .text_color(
                                    if progress
                                        .as_ref()
                                        .is_some_and(|download| download.error.is_some())
                                    {
                                        lb.attention_text
                                    } else {
                                        lb.text_secondary
                                    },
                                )
                                .child(detail),
                        ),
                )
                .child(action),
            false,
            cx,
        )
        .into_any_element()
    }

    fn managed_model_row(&self, id: String, cx: &mut Context<Self>) -> AnyElement {
        let (bytes, installed, in_use, progress, has_files) = {
            let data = self.data.read(cx);
            let pending = getnotic_engine::transcription_downloads(&id, |part| {
                data.models.installed.iter().any(|item| item == part)
            });
            let bytes = if pending.is_empty() {
                model_bytes(&id, &data.settings)
            } else {
                pending.iter().map(|(_, bytes)| bytes).sum()
            };
            (
                bytes,
                pending.is_empty() && data.models.installed.contains(&id),
                models_in_use(&data.settings).contains(&id),
                data.downloads.get(&id).cloned(),
                model_files_present(data.library.paths(), &id),
            )
        };
        let lb = cx.lb().clone();

        let status = if let Some(download) = &progress {
            if download.error.is_some() {
                getnotic_i18n::tr("Download failed").to_string()
            } else {
                getnotic_i18n::format(
                    "Downloading · {0}%",
                    &[("0", format!("{}", (download.fraction() * 100.).round()))],
                )
            }
        } else if installed && in_use {
            getnotic_i18n::tr("In use").to_string()
        } else if installed {
            getnotic_i18n::tr("Downloaded").to_string()
        } else if has_files {
            getnotic_i18n::tr("Update required").to_string()
        } else {
            getnotic_i18n::tr("Not downloaded").to_string()
        };

        let action: AnyElement = if progress
            .as_ref()
            .is_some_and(|download| download.error.is_none())
        {
            let data = self.data.clone();
            let cancel = id.clone();
            Button::new(SharedString::from(format!("manage-cancel-{id}")))
                .outline()
                .small()
                .label(getnotic_i18n::tr("Cancel"))
                .on_click(move |_, _, cx| {
                    data.update(cx, |data, cx| {
                        data.request(
                            AppEvent::CancelResource(getnotic_engine::ResourceId::Model(
                                cancel.clone(),
                            )),
                            cx,
                        )
                    })
                })
                .into_any_element()
        } else if installed {
            let data = self.data.clone();
            let remove = id.clone();
            Button::new(SharedString::from(format!("manage-remove-{id}")))
                .outline()
                .small()
                .disabled(in_use)
                .label(getnotic_i18n::tr(if in_use { "In use" } else { "Delete" }))
                .on_click(move |_, window, cx| {
                    confirm_remove(data.clone(), remove.clone(), window, cx)
                })
                .into_any_element()
        } else if has_files {
            let update_data = self.data.clone();
            let update = id.clone();
            let mut actions = h_flex().gap(px(6.)).child(
                Button::new(SharedString::from(format!("manage-update-{id}")))
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr("Update"))
                    .on_click(move |_, _, cx| {
                        update_data.update(cx, |data, cx| {
                            data.request(
                                AppEvent::DownloadResource(getnotic_engine::ResourceId::Model(
                                    update.clone(),
                                )),
                                cx,
                            )
                        })
                    }),
            );
            if !in_use {
                let delete_data = self.data.clone();
                let remove = id.clone();
                actions = actions.child(
                    Button::new(SharedString::from(format!("manage-delete-partial-{id}")))
                        .outline()
                        .small()
                        .label(getnotic_i18n::tr("Delete"))
                        .on_click(move |_, window, cx| {
                            confirm_remove(delete_data.clone(), remove.clone(), window, cx)
                        }),
                );
            }
            actions.into_any_element()
        } else {
            let data = self.data.clone();
            let download = id.clone();
            Button::new(SharedString::from(format!("manage-download-{id}")))
                .outline()
                .small()
                .label(getnotic_i18n::tr("Download"))
                .on_click(move |_, _, cx| {
                    data.update(cx, |data, cx| {
                        data.request(
                            AppEvent::DownloadResource(getnotic_engine::ResourceId::Model(
                                download.clone(),
                            )),
                            cx,
                        )
                    })
                })
                .into_any_element()
        };

        let action: AnyElement = if let Some(support) = transcription_language_support(&id) {
            let language_id = id.clone();
            h_flex()
                .gap(px(6.))
                .items_center()
                .child(
                    Button::new(SharedString::from(format!("manage-languages-{id}")))
                        .outline()
                        .small()
                        .label(getnotic_i18n::tr("Languages"))
                        .icon(crate::ui::icon(Ico::Languages, px(13.), lb.text_secondary))
                        .on_click(move |_, window, cx| {
                            open_transcription_languages(language_id.clone(), support, window, cx);
                        }),
                )
                .child(action)
                .into_any_element()
        } else {
            action
        };

        settings_row::content_row(
            SharedString::from(format!("manage-model-{id}")),
            h_flex()
                .w_full()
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(lb.text)
                                .truncate()
                                .child(model_name(&id)),
                        )
                        .child(
                            div()
                                .text_size(ty::SECONDARY)
                                .text_color(
                                    if progress
                                        .as_ref()
                                        .is_some_and(|download| download.error.is_some())
                                    {
                                        lb.attention_text
                                    } else {
                                        lb.text_secondary
                                    },
                                )
                                .child(format!("{} · {}", status, size_label(bytes))),
                        ),
                )
                .child(action),
            false,
            cx,
        )
        .into_any_element()
    }

    pub(super) fn storage_sections(&mut self, cx: &mut Context<Self>) -> Vec<Section> {
        let data = self.data.read(cx);
        let settings = &data.settings;
        let status = &data.models;
        let root = data.library.paths();
        let lb = cx.lb();
        // Storage: what is downloaded, and the models the settings don't use.
        let models_dir = root.models_dir();
        let open_dir = models_dir.clone();
        let library_root = root.root().to_path_buf();
        let updates = crate::updates::global(cx);
        let clearing_cache = updates
            .as_ref()
            .is_some_and(|updates| updates.read(cx).clearing_cache());
        let cache_available = self
            .models
            .storage_usage
            .is_some_and(|usage| matches!(usage, Ok(usage) if usage.update_cache > 0));
        if self.models.storage_usage.is_none()
            && !self.models.storage_usage_loading
            && !clearing_cache
        {
            self.models.storage_usage_loading = true;
            let page = cx.entity();
            let paths = root.clone();
            let documents_root = getnotic_document_core::store::Store::root_dir();
            cx.spawn(async move |_, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { storage_usage(&paths, &documents_root) })
                    .await
                    .map_err(|_| ());
                let _ = page.update(cx, |page, cx| {
                    page.models.storage_usage = Some(result);
                    page.models.storage_usage_loading = false;
                    cx.notify();
                });
            })
            .detach();
        }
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
                        h_flex().gap(px(6.)).child(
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
        let _ = storage;

        let usage = match self.models.storage_usage {
            Some(Ok(usage)) => v_flex()
                .gap(px(4.))
                .child(storage_usage_line("Measured total", usage.total(), cx))
                .child(storage_usage_line(
                    "Meetings and recordings",
                    usage.meetings.saturating_add(usage.staged_audio),
                    cx,
                ))
                .child(storage_usage_line(
                    "Text notes and images",
                    usage.documents,
                    cx,
                ))
                .child(storage_usage_line("Activity data", usage.activity, cx))
                .child(storage_usage_line("Other app data", usage.other, cx))
                .child(storage_usage_line("Update cache", usage.update_cache, cx)),
            Some(Err(())) => v_flex().child(settings_row::help(
                getnotic_i18n::tr("Could not calculate storage usage."),
                cx,
            )),
            None => v_flex().child(settings_row::help(
                getnotic_i18n::tr("Calculating storage usage…"),
                cx,
            )),
        };
        let mut actions = h_flex().gap(px(8.)).child(
            Button::new("settings-refresh-storage-usage")
                .ghost()
                .small()
                .label(getnotic_i18n::tr("Refresh"))
                .disabled(self.models.storage_usage_loading || clearing_cache)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.models.storage_usage = None;
                    cx.notify();
                })),
        );
        if let Some(updates) = updates {
            let busy = updates.read(cx).busy();
            actions = actions.child(
                Button::new("settings-clear-update-cache")
                    .outline()
                    .small()
                    .label(getnotic_i18n::tr(if clearing_cache {
                        "Clearing update cache…"
                    } else {
                        "Clear update cache…"
                    }))
                    .disabled(!cache_available || busy)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let page = cx.entity().downgrade();
                        let updates = updates.clone();
                        window.open_alert_dialog(cx, move |alert, _, _| {
                            let page = page.clone();
                            let updates = updates.clone();
                            alert
                                .title(getnotic_i18n::tr("Clear update cache?"))
                                .description(getnotic_i18n::tr(
                                    "This deletes temporary update files. An incomplete update will download again.",
                                ))
                                .confirm()
                                .ok_text(getnotic_i18n::tr("Clear"))
                                .ok_variant(ButtonVariant::Danger)
                                .cancel_text(getnotic_i18n::tr("Cancel"))
                                .on_ok(move |_, _, cx| {
                                    let page = page.clone();
                                    let _ = page.update(cx, |this, cx| {
                                        this.clear_update_cache(&updates, cx);
                                    });
                                    true
                                })
                        });
                    })),
            );
        }
        let usage_section = Section::new(getnotic_i18n::tr("Library storage usage")).row(
            "settings.libraryStorageUsage",
            settings_row::content_row(
                "settings.libraryStorageUsage",
                v_flex().gap(px(8.)).child(usage).child(actions),
                self.is_focused("settings.libraryStorageUsage"),
                cx,
            ),
        );
        // Models, runtimes and tools are managed in Local resources.
        vec![usage_section]
    }

    fn clear_update_cache(
        &mut self,
        updates: &Entity<crate::updates::Updates>,
        cx: &mut Context<Self>,
    ) {
        let task = if self.models.storage_usage_loading {
            None
        } else {
            updates.update(cx, |updates, cx| updates.clear_download_cache(cx))
        };
        let Some(task) = task else {
            self.data.update(cx, |data, cx| {
                data.show_error(
                    getnotic_i18n::tr("Update cache is busy. Try again shortly."),
                    cx,
                );
            });
            return;
        };
        let data = self.data.clone();
        cx.spawn(async move |page, cx| {
            let result = task.await;
            let _ = page.update(cx, |page, cx| {
                page.models.storage_usage = None;
                cx.notify();
            });
            let _ = data.update(cx, |data, cx| match result {
                Ok(()) => data.show_message(getnotic_i18n::tr("Update cache cleared."), cx),
                Err(err) => {
                    log::warn!("could not clear update cache: {err}");
                    data.show_error(getnotic_i18n::tr("Could not clear the update cache."), cx);
                }
            });
        })
        .detach();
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
        let status: Option<(SharedString, gpui_kit::Hsla)> =
            match (row.downloading, row.ready, &remote) {
                (Some(fraction), _, _) => Some((
                    getnotic_i18n::format(
                        "Downloading in Local Resources · {0}%",
                        &[("0", format!("{}", (fraction * 100.).round()))],
                    )
                    .into(),
                    lb.text_secondary,
                )),
                (None, false, None) => Some((
                    getnotic_i18n::tr("Current model unavailable").into(),
                    lb.attention_text,
                )),
                _ => None,
            };
        let data = self.data.clone();
        let options: Vec<ModelChoice> = match choices {
            RoleChoices::SpeechLocal => {
                let mut items: Vec<ModelChoice> = getnotic_speech::models::transcription_models()
                    .iter()
                    .filter(|model| row.installed.iter().any(|id| id == model.id))
                    .map(|m| {
                        let id = m.id;
                        (
                            SharedString::from(format!(
                                "{} · {}",
                                m.display_name,
                                size_label(m.archive.size)
                            )),
                            !settings.r2t2_live_transcription
                                && configured_speech_model(&settings).as_deref() == Some(id),
                            Box::new(move |s: &mut Settings| set_local_speech_model(s, id))
                                as Box<dyn Fn(&mut Settings)>,
                        )
                    })
                    .collect();
                if getnotic_engine::r2t2::local::available()
                    && row
                        .installed
                        .iter()
                        .any(|installed| installed == getnotic_engine::r2t2::local::ID)
                {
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
                items
            }
            RoleChoices::ThinkLocal => local_text_model_choices(&settings, &row.installed),
        };
        let no_options = options.is_empty();
        let options = std::rc::Rc::new(options);
        let control: AnyElement = if no_options {
            let downloads_data = self.data.clone();
            h_flex()
                .gap(px(8.))
                .items_center()
                .child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.text_secondary)
                        .child(getnotic_i18n::tr("No downloaded models available")),
                )
                .child(
                    Button::new(SharedString::from(format!("{}-downloads", row.id)))
                        .outline()
                        .small()
                        .label(getnotic_i18n::tr("Go to Local Resources"))
                        .on_click(move |_, _, cx| {
                            downloads_data.update(cx, |data, cx| {
                                data.open_settings(crate::state::SettingsCategory::Resources, cx)
                            })
                        }),
                )
                .into_any_element()
        } else {
            Button::new(SharedString::from(format!("{}-change", row.id)))
                .outline()
                .small()
                .label(row.model.clone())
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu
                        .item(PopupMenuItem::new(getnotic_i18n::tr("Select model")).checked(false));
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
                })
                .into_any_element()
        };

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
                            this.child(
                                h_flex()
                                    .gap(px(5.))
                                    .items_center()
                                    .text_size(ty::SECONDARY)
                                    .text_color(color)
                                    .child(ui::icon(Ico::CircleAlert, px(13.), color))
                                    .child(text),
                            )
                        }),
                )
                .child(control),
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
                        .label(getnotic_i18n::tr("Model configuration"))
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

fn storage_usage_line(
    label: &'static str,
    bytes: u64,
    cx: &mut Context<SettingsPage>,
) -> AnyElement {
    let lb = cx.lb();
    h_flex()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .text_size(ty::SECONDARY)
                .text_color(lb.text_secondary)
                .child(getnotic_i18n::tr(label)),
        )
        .child(
            div()
                .text_size(ty::SECONDARY)
                .text_color(lb.text)
                .child(size_label(bytes)),
        )
        .into_any_element()
}

struct RoleRow {
    id: &'static str,
    model: String,
    remote: Option<String>,
    ready: bool,
    /// Progress of the first of `needs` that is downloading.
    downloading: Option<f32>,
    /// Ids the role downloads (empty for a model server).
    installed: Vec<String>,
}

#[derive(Clone, Copy)]
enum RoleChoices {
    SpeechLocal,
    ThinkLocal,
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
                        data.request(
                            AppEvent::DeleteResource(getnotic_engine::ResourceId::Model(id)),
                            cx,
                        );
                    }
                });
                true
            })
    });
}

fn confirm_remove_tool(
    data: Entity<AppData>,
    tool: getnotic_engine::link_download::Tool,
    window: &mut Window,
    cx: &mut App,
) {
    let name = tool.label();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let data = data.clone();
        alert
            .title(getnotic_i18n::format(
                "Remove {name}?",
                &[("name", name.to_string())],
            ))
            .description(getnotic_i18n::format(
                "This removes GetNotic's downloaded copy of {name}. System-installed copies are not changed.",
                &[("name", name.to_string())],
            ))
            .confirm()
            .ok_text(getnotic_i18n::tr("Remove"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(getnotic_i18n::tr("Cancel"))
            .on_ok(move |_, _, cx| {
                data.update(cx, |data, cx| {
                    data.request(
                        AppEvent::DeleteResource(getnotic_engine::ResourceId::Tool(tool)),
                        cx,
                    )
                });
                true
            })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_usage_counts_library_files_without_following_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path().join("library"));
        let documents = dir.path().join("documents");
        for (path, contents) in [
            (
                paths.meetings_dir().join("audio.wav"),
                b"12345678901".as_slice(),
            ),
            (
                paths.root().join("link-download-audio/pending.wav"),
                b"1234567890123",
            ),
            (paths.models_dir().join("model.gguf"), b"12345678901234567"),
            (paths.runtimes_dir().join("server"), b"1234567890123456789"),
            (
                paths.activity_dir().join("capture.bin"),
                b"12345678901234567890123",
            ),
            (paths.journal_dir().join("day.md"), b"1234567"),
            (paths.logs_dir().join("app.log"), b"12345678"),
            (paths.updates_dir().join("release/update.part"), b"1234"),
            (paths.root().join("getnoticv3.sqlite"), b"123456789"),
            (paths.root().join("settings.json"), b"1234567890"),
            (documents.join("library.sqlite3"), b"1234567"),
            (documents.join("assets/cover.png"), b"12345"),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, contents).unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let external = dir.path().join("external.bin");
            std::fs::write(&external, b"outside path contents").unwrap();
            symlink(external, paths.activity_dir().join("outside.bin")).unwrap();
            symlink(&documents, paths.updates_dir().join("outside")).unwrap();
        }

        let usage = storage_usage(&paths, &documents).unwrap();
        assert_eq!(usage.meetings, 11);
        assert_eq!(usage.staged_audio, 13);
        assert_eq!(usage.models, 17);
        assert_eq!(usage.runtimes, 19);
        assert_eq!(usage.activity, 23);
        assert_eq!(usage.other, 34);
        assert_eq!(usage.update_cache, 4);
        assert_eq!(usage.documents, 12);
        assert_eq!(usage.total(), 133);
        getnotic_update::remove_update_cache(&paths.updates_dir()).unwrap();
        let after = storage_usage(&paths, &documents).unwrap();
        assert_eq!(after.update_cache, 0);
        assert_eq!(after.documents, usage.documents);
        assert_eq!(after.total(), 129);
    }

    #[test]
    fn downloaded_note_keeps_local_text_resources_in_use_with_remote_summaries() {
        let settings = Settings {
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            semantic_search_enabled: false,
            ..Default::default()
        };
        let installed = getnotic_engine::local_text_requirements(&settings);
        assert!(unused_models(&settings, &installed).is_empty());
    }

    #[test]
    fn picking_a_local_text_model_preserves_remote_summary_settings() {
        let mut settings = Settings {
            model_source: ModelSource::Local,
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            openai_base_url: "https://summary.example/v1".into(),
            openai_model: "summary-model".into(),
            ..Default::default()
        };
        let expected = settings.clone();
        let installed = vec!["qwen3.5-2b".into(), "qwen3.5-4b".into()];
        let options = local_text_model_choices(&settings, &installed);
        let ids = getnotic_ai::catalog::think_entries()
            .filter(|entry| installed.iter().any(|id| id == entry.id))
            .map(|entry| entry.id);
        assert_eq!(options.len(), 2);
        for ((_, selected, apply), id) in options.into_iter().zip(ids) {
            assert_eq!(selected, id == expected.built_in_model_id);
            apply(&mut settings);
            let mut changed = expected.clone();
            changed.built_in_model_id = id.into();
            assert_eq!(settings, changed);
        }
    }

    #[test]
    fn model_configuration_excludes_undownloaded_text_models() {
        let settings = Settings::default();
        let installed = getnotic_ai::catalog::catalog()
            .iter()
            .find(|model| model.kind == getnotic_ai::ModelKind::Text && model.think)
            .map(|model| vec![model.id.to_string()])
            .unwrap_or_default();
        let options = local_text_model_choices(&settings, &installed);
        assert_eq!(options.len(), installed.len());

        let no_models = local_text_model_choices(&settings, &[]);
        assert!(no_models.is_empty());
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
        assert_eq!(size_label(643_854), "644 KB");
        assert_eq!(size_label(2_740_937_888), "2.7 GB");
        assert_eq!(size_label(730_895_584), "731 MB");
        assert_eq!(model_name("qwen3.5-4b"), "Qwen3.5 4B");
        assert_eq!(
            model_name(getnotic_engine::r2t2::local::ID),
            "Confucius4-R2T2"
        );
    }

    #[test]
    fn r2t2_languages_keep_optimized_and_cross_lingual_support_distinct() {
        let support = transcription_language_support(getnotic_engine::r2t2::local::ID).unwrap();
        assert_eq!(support.optimized, ["zh", "en"]);
        assert_eq!(support.codes.len(), 11);
        assert!(
            support
                .optimized
                .iter()
                .all(|code| support.codes.contains(code))
        );
    }
}
