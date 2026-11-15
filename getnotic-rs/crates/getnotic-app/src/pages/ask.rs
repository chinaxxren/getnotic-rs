//! Whole-library questions over the local knowledge index.

use std::rc::Rc;

use getnotic_core::settings::GlobalAskMode;
use getnotic_core::{AskSession, KnowledgeCitation};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use uuid::Uuid;

const MAX_ASK_FILES: usize = 5;
const MAX_ASK_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ASK_FILE_CHARS: usize = 80_000;
const ASK_RUNTIME_ID: &str = "llama-runtime";
const CLAUDE_MODELS: [(&str, &str); 5] = [
    ("", "Claude Code default"),
    ("fable", "Fable"),
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
];

use super::Page;
use crate::state::{AppData, AppEvent};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico, answer_text};

#[derive(Clone)]
struct Message {
    id: Option<Uuid>,
    role: String,
    content: String,
    citations: Vec<KnowledgeCitation>,
    loading: bool,
}

#[derive(Clone, Copy)]
struct RetryTarget {
    user_message_id: Uuid,
}

// A failed revision retries on explicit entry/send, not on every app notification.
#[derive(Default)]
struct KnowledgeIndexState {
    indexed: Option<(u64, bool)>,
    attempted: Option<(u64, bool)>,
    running: bool,
}

impl KnowledgeIndexState {
    fn ready(&self, stamp: (u64, bool)) -> bool {
        !self.running && self.indexed == Some(stamp)
    }

    fn needs_refresh(&self, stamp: (u64, bool)) -> bool {
        !self.running && self.attempted != Some(stamp)
    }

    fn begin(&mut self, stamp: (u64, bool)) -> bool {
        if self.running || self.ready(stamp) {
            return false;
        }
        self.running = true;
        self.attempted = Some(stamp);
        true
    }

    fn finish(&mut self, stamp: (u64, bool), success: bool) {
        self.running = false;
        if success {
            self.indexed = Some(stamp);
        }
    }
}

#[derive(Clone)]
struct Attachment {
    name: SharedString,
    content: String,
}

type AskModelChoice = (
    SharedString,
    getnotic_core::settings::SummarizerBackend,
    String,
);

fn ask_model_id(settings: &getnotic_core::Settings) -> String {
    use getnotic_core::settings::SummarizerBackend as Backend;
    match settings.summarizer_backend {
        Backend::BuiltIn => settings.built_in_model_id.clone(),
        Backend::Ollama => settings.ollama_model.clone(),
        Backend::OpenAICompatible => settings.openai_model.clone(),
        Backend::ClaudePlan => settings.claude_plan_model.clone(),
        Backend::CodexConfig => {
            if settings.codex_model.trim().is_empty() {
                getnotic_ai::plans::codex::provider()
                    .map(|provider| provider.model)
                    .unwrap_or_default()
            } else {
                settings.codex_model.clone()
            }
        }
    }
}

fn ask_model_choices(
    settings: &getnotic_core::Settings,
    _installed: &[String],
) -> Vec<AskModelChoice> {
    use getnotic_core::settings::SummarizerBackend as Backend;
    let local = settings.summarizer_backend == Backend::BuiltIn;
    let mut choices = if local {
        getnotic_ai::catalog::think_entries()
            .map(|entry| {
                (
                    format!("{} · {}", entry.display_name, getnotic_i18n::tr("Local")).into(),
                    Backend::BuiltIn,
                    entry.id.to_string(),
                )
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if !local {
        match settings.summarizer_backend {
            Backend::Ollama => {
                let model = settings.ollama_model.clone();
                if !model.trim().is_empty() {
                    choices.push((model.clone().into(), Backend::Ollama, model));
                }
            }
            Backend::OpenAICompatible => {
                let model = settings.openai_model.clone();
                if !model.trim().is_empty() {
                    choices.push((model.clone().into(), Backend::OpenAICompatible, model));
                }
            }
            Backend::ClaudePlan => {
                let selected = settings.claude_plan_model.trim();
                choices.extend(CLAUDE_MODELS.iter().map(|(slug, name)| {
                    (
                        getnotic_i18n::tr(name).into(),
                        Backend::ClaudePlan,
                        slug.to_string(),
                    )
                }));
                if !selected.is_empty() && !CLAUDE_MODELS.iter().any(|(slug, _)| *slug == selected)
                {
                    choices.push((
                        selected.to_string().into(),
                        Backend::ClaudePlan,
                        selected.to_string(),
                    ));
                }
            }
            Backend::CodexConfig => {
                if let Ok(models) = getnotic_ai::plans::codex::models() {
                    for model in models.iter() {
                        choices.push((
                            model.display_name.clone().into(),
                            Backend::CodexConfig,
                            model.slug.clone(),
                        ));
                    }
                }
                let selected = ask_model_id(settings);
                if !selected.is_empty()
                    && !choices.iter().any(|(_, backend, model)| {
                        *backend == Backend::CodexConfig && model == &selected
                    })
                {
                    choices.push((selected.to_string().into(), Backend::CodexConfig, selected));
                }
            }
            Backend::BuiltIn => unreachable!("local source handled above"),
        }
    }
    choices
}

fn reasoning_label(level: getnotic_core::settings::ReasoningLevel) -> &'static str {
    use getnotic_core::settings::ReasoningLevel::*;
    match level {
        Automatic => "Automatic",
        Off => "Off",
        Minimal => "Minimal",
        Low => "Low",
        Medium => "Medium",
        High => "High",
        Xhigh => "Extra high",
        Max => "Max",
    }
}

fn model_label(backend: getnotic_core::settings::SummarizerBackend, id: &str) -> String {
    use getnotic_core::settings::SummarizerBackend as Backend;
    match backend {
        Backend::BuiltIn => getnotic_ai::catalog::entry(&id)
            .map(|entry| entry.display_name.to_string())
            .unwrap_or_else(|| id.to_string()),
        Backend::Ollama | Backend::OpenAICompatible | Backend::CodexConfig => id.to_string(),
        Backend::ClaudePlan if id.trim().is_empty() => {
            getnotic_i18n::tr("Claude Code default").to_string()
        }
        Backend::ClaudePlan => id.to_string(),
    }
}

fn ask_history(messages: &[Message]) -> Vec<(String, String)> {
    messages
        .iter()
        .rev()
        .take(8)
        .rev()
        .map(|message| {
            let files = message
                .citations
                .iter()
                .filter(|citation| citation.source_type == "ask_attachment")
                .map(|citation| {
                    format!("[Attached file: {}]\n{}", citation.title, citation.excerpt)
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            let content = if files.is_empty() {
                message.content.clone()
            } else {
                format!("{}\n\n{files}", message.content)
            };
            (message.role.clone(), content)
        })
        .collect()
}

fn ask_history_before(
    messages: &[Message],
    user_message_id: Uuid,
) -> Option<(usize, Vec<(String, String)>)> {
    let index = messages
        .iter()
        .position(|message| message.id == Some(user_message_id) && message.role == "user")?;
    Some((index, ask_history(&messages[..index])))
}

fn ask_context(
    hits: &[getnotic_core::library::KnowledgeHit],
    attachments: &[KnowledgeCitation],
) -> String {
    let mut context = hits
        .iter()
        .enumerate()
        .map(|(index, hit)| {
            format!(
                "[Source {}] {}\n{}",
                index + 1,
                hit.title,
                hit.content.chars().take(6000).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut remaining_chars = MAX_ASK_FILE_CHARS;
    for file in attachments {
        if remaining_chars == 0 {
            context.push_str(
                "\n\n[Additional attached file text omitted because the context limit was reached.]",
            );
            break;
        }
        let content = file
            .excerpt
            .chars()
            .take(remaining_chars)
            .collect::<String>();
        remaining_chars = remaining_chars.saturating_sub(content.chars().count());
        context.push_str(&format!("\n\n[Attached file: {}]\n{content}", file.title));
        if file.excerpt.chars().count() > content.chars().count() {
            context.push_str("\n[… file text truncated …]");
        }
    }
    context
}

fn ask_hits(
    library: &getnotic_core::Library,
    question: &str,
    mode: GlobalAskMode,
    embedder: Option<&getnotic_ai::think::EmbeddingClient>,
) -> anyhow::Result<Vec<getnotic_core::library::KnowledgeHit>> {
    if mode == GlobalAskMode::Sqlite {
        return getnotic_ai::embeddings::hybrid_knowledge(library, embedder, question, 10);
    }
    let direct = getnotic_ai::embeddings::hybrid_knowledge(library, embedder, question, 6)?;
    let ids = direct
        .iter()
        .map(|hit| {
            let kind = if hit.source_type == "note" {
                "note"
            } else {
                "audio"
            };
            format!("{kind}:{}", hit.source_id)
        })
        .collect::<Vec<_>>();
    let remaining = 10 - direct.len();
    let neighbors = library.knowledge_graph_neighbors(&ids, remaining)?;
    let mut hits = direct;
    for related in library.knowledge_sources_by_graph_ids(&neighbors)? {
        if !hits
            .iter()
            .any(|hit| hit.source_type == related.source_type && hit.source_id == related.source_id)
        {
            hits.push(related);
            if hits.len() == 10 {
                break;
            }
        }
    }
    Ok(hits)
}

fn read_attachment(path: &std::path::Path) -> Result<Attachment, String> {
    const TEXT_EXTENSIONS: &[&str] = &[
        "txt", "md", "markdown", "csv", "json", "log", "yaml", "yml", "toml", "xml", "html", "css",
        "js", "jsx", "ts", "tsx", "rs", "py", "sh", "sql",
    ];
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| TEXT_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
    {
        return Err(getnotic_i18n::format(
            "Only text files can be attached: {0}",
            &[("0", path.display().to_string())],
        ));
    }
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if metadata.len() > MAX_ASK_FILE_BYTES {
        return Err(getnotic_i18n::format(
            "File is larger than {0} MB: {1}",
            &[("0", "2".into()), ("1", path.display().to_string())],
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|_| {
        getnotic_i18n::format(
            "This file isn't UTF-8 text: {0}",
            &[("0", path.display().to_string())],
        )
    })?;
    let mut content = text.chars().take(MAX_ASK_FILE_CHARS).collect::<String>();
    if text.chars().count() > MAX_ASK_FILE_CHARS {
        content.push_str("\n[… file text truncated …]");
    }
    Ok(Attachment {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
            .into(),
        content,
    })
}

pub struct AskPage {
    data: Entity<AppData>,
    question: Entity<TextareaState>,
    query: Entity<InputState>,
    rename_input: Entity<InputState>,
    sessions: Vec<AskSession>,
    history_collapsed: bool,
    active: Option<Uuid>,
    rename_session: Option<Uuid>,
    messages: Vec<Message>,
    attachments: Vec<Attachment>,
    attachment_loading: bool,
    loading: bool,
    index: KnowledgeIndexState,
    index_error: Option<String>,
    was_active: bool,
    error: Option<String>,
    pending: Option<Uuid>,
    pending_session: Option<Uuid>,
    pending_user_message: Option<Uuid>,
    pending_citations: Vec<KnowledgeCitation>,
    retry_target: Option<RetryTarget>,
    copied_answer: Option<usize>,
    selected_model: Option<(getnotic_core::settings::SummarizerBackend, String)>,
    default_model: (getnotic_core::settings::SummarizerBackend, String),
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl AskPage {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let question = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .submit_on_enter(true)
                .placeholder(getnotic_i18n::tr("Ask your notes and meetings"))
        });
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search conversations"))
        });
        let rename_input = cx.new(|cx| InputState::new(window, cx));
        let question_subscription =
            cx.subscribe_in(&question, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. })
                    && !input.read(cx).value().trim().is_empty()
                {
                    this.send(window, cx);
                }
            });
        let subscriptions = vec![
            question_subscription,
            cx.subscribe_in(&query, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.load_sessions(&value, cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&rename_input, window, |this, _input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                    this.finish_rename(window, cx);
                }
            }),
            cx.observe(&data, |this, _, cx| {
                let default_model = {
                    let settings = &this.data.read(cx).settings;
                    (settings.summarizer_backend, ask_model_id(settings))
                };
                if this.default_model != default_model {
                    this.default_model = default_model;
                    this.selected_model = None;
                }
                this.apply_result(cx);
                let active = this.data.read(cx).section == crate::state::Section::Ask;
                if active && (!this.was_active || this.index.needs_refresh(this.index_stamp(cx))) {
                    this.index_notes(cx);
                }
                this.was_active = active;
                cx.notify();
            }),
        ];
        let active = data.read(cx).section == crate::state::Section::Ask;
        let default_model = {
            let settings = &data.read(cx).settings;
            (settings.summarizer_backend, ask_model_id(settings))
        };
        let mut this = Self {
            data,
            question,
            query,
            rename_input,
            sessions: Vec::new(),
            history_collapsed: false,
            active: None,
            rename_session: None,
            messages: Vec::new(),
            attachments: Vec::new(),
            attachment_loading: false,
            loading: false,
            index: KnowledgeIndexState::default(),
            index_error: None,
            was_active: active,
            error: None,
            pending: None,
            pending_session: None,
            pending_user_message: None,
            pending_citations: Vec::new(),
            retry_target: None,
            copied_answer: None,
            selected_model: None,
            default_model,
            scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.load_sessions("", cx);
        if active {
            this.index_notes(cx);
        }
        this
    }

    fn load_sessions(&mut self, filter: &str, cx: &App) {
        let data = self.data.read(cx);
        let Ok(mut sessions) = data.library.list_ask_sessions(200) else {
            return;
        };
        let filter = filter.trim().to_lowercase();
        if !filter.is_empty() {
            sessions.retain(|session| session.title.to_lowercase().contains(&filter));
        }
        self.sessions = sessions;
    }

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        self.history_collapsed = !self.history_collapsed;
        cx.notify();
    }

    fn begin_rename(&mut self, session: &AskSession, window: &mut Window, cx: &mut Context<Self>) {
        self.rename_input.update(cx, |input, cx| {
            input.set_value(session.title.clone(), window, cx);
            input.focus(window, cx);
        });
        self.rename_session = Some(session.id);
        cx.notify();
    }

    fn finish_rename(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.rename_session.take() else {
            return;
        };
        let title = self.rename_input.read(cx).value().trim().to_string();
        if let Err(error) = self.data.read(cx).library.rename_ask_session(id, &title) {
            self.error = Some(format!("Could not rename conversation: {error:#}"));
        } else {
            self.error = None;
            self.load_sessions("", cx);
        }
        cx.notify();
    }

    fn delete_session(&mut self, id: Uuid, cx: &mut Context<Self>) {
        if let Err(error) = self.data.read(cx).library.delete_ask_session(id) {
            self.error = Some(format!("Could not delete conversation: {error:#}"));
        } else {
            if self.pending_session == Some(id) {
                self.pending_session = None;
                self.pending = None;
                self.pending_user_message = None;
                self.pending_citations.clear();
                self.loading = false;
            }
            if self.active == Some(id) {
                self.active = None;
                self.messages.clear();
                self.retry_target = None;
                self.copied_answer = None;
            }
            self.load_sessions("", cx);
            self.error = None;
        }
        cx.notify();
    }

    fn embedder(&self, cx: &App) -> Option<getnotic_ai::think::EmbeddingClient> {
        let data = self.data.read(cx);
        if !data.settings.semantic_search_enabled || !data.models.embeddings_ready {
            return None;
        }
        cx.try_global::<crate::bridge::EngineHandle>()
            .map(|engine| getnotic_ai::think::EmbeddingClient::new(engine.0.runtime()))
    }

    fn index_stamp(&self, cx: &App) -> (u64, bool) {
        (self.data.read(cx).revision, self.embedder(cx).is_some())
    }

    fn index_notes(&mut self, cx: &mut Context<Self>) {
        let stamp = self.index_stamp(cx);
        if !self.index.begin(stamp) {
            return;
        }
        self.index_error = None;
        cx.notify();
        let library = self.data.read(cx).library.clone();
        let embedder = self.embedder(cx);
        let page = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_spawn(async move {
                    let graph_sources = super::wiki::load_sources(&library)?;
                    let indexed_sources = graph_sources
                        .iter()
                        .map(|source| {
                            let (kind, id) = source.id.split_once(':').expect("local note ID");
                            (
                                kind.to_string(),
                                id.to_string(),
                                source.title.clone(),
                                source.content.clone(),
                            )
                        })
                        .collect::<Vec<_>>();
                    let edges = super::wiki::graph_relationships(&graph_sources)
                        .into_iter()
                        .map(|(source, target)| {
                            (
                                graph_sources[source].id.clone(),
                                graph_sources[target].id.clone(),
                            )
                        })
                        .collect::<Vec<_>>();
                    library.replace_knowledge_index(&indexed_sources, &edges)?;
                    if let Some(embedder) = embedder {
                        if let Err(error) =
                            getnotic_ai::embeddings::index_knowledge(&embedder, &library)
                        {
                            log::warn!("local note meaning index unavailable: {error:#}");
                        }
                    }
                    Ok::<_, anyhow::Error>(())
                })
                .await;
            if let Err(error) = &result {
                log::warn!("knowledge indexing failed: {error:#}");
            }
            let _ = page.update(cx, |this, cx| {
                this.index.finish(stamp, result.is_ok());
                if let Err(error) = result {
                    this.index_error = Some(format!("Could not index the library: {error:#}"));
                }
                cx.notify();
                if this.data.read(cx).section == crate::state::Section::Ask
                    && this.index.needs_refresh(this.index_stamp(cx))
                {
                    this.index_notes(cx);
                }
            });
        })
        .detach();
    }

    fn open_session(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let result = self.data.read(cx).library.ask_messages(id);
        self.active = Some(id);
        self.retry_target = None;
        self.copied_answer = None;
        self.messages = result
            .unwrap_or_default()
            .into_iter()
            .map(|message| Message {
                id: Some(message.id),
                role: message.role,
                content: message.content,
                citations: message.citations,
                loading: false,
            })
            .collect();
        self.error = None;
        cx.notify();
    }

    fn new_session(&mut self, cx: &mut Context<Self>) {
        match self.data.read(cx).library.create_ask_session("") {
            Ok(session) => {
                self.active = Some(session.id);
                self.messages.clear();
                self.retry_target = None;
                self.copied_answer = None;
                self.error = None;
                self.load_sessions("", cx);
            }
            Err(error) => self.error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.attachment_loading || self.attachments.len() >= MAX_ASK_FILES {
            return;
        }
        let remaining = MAX_ASK_FILES - self.attachments.len();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(getnotic_i18n::tr("Attach text files").into()),
        });
        self.attachment_loading = true;
        self.error = None;
        let page = cx.entity();
        cx.spawn(async move |_, cx| {
            let picked = receiver.await;
            let result = match picked {
                Ok(Ok(Some(paths))) => {
                    let too_many = paths.len() > remaining;
                    let paths = paths.into_iter().take(remaining).collect::<Vec<_>>();
                    let result = cx
                        .background_executor()
                        .spawn(async move {
                            paths
                                .iter()
                                .map(|path| read_attachment(path))
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .await;
                    result.map(|files| (files, too_many))
                }
                Ok(Ok(None)) | Err(_) => Ok((Vec::new(), false)),
                Ok(Err(error)) => Err(format!(
                    "{}: {error:#}",
                    getnotic_i18n::tr("File selection failed")
                )),
            };
            let _ = page.update(cx, |this, cx| {
                this.attachment_loading = false;
                match result {
                    Ok((files, too_many)) => {
                        this.attachments.extend(files);
                        if too_many {
                            this.error = Some(getnotic_i18n::format(
                                "You can attach up to {0} files",
                                &[("0", MAX_ASK_FILES.to_string())],
                            ));
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select_model(
        &mut self,
        backend: getnotic_core::settings::SummarizerBackend,
        model: String,
        cx: &mut Context<Self>,
    ) {
        let missing_local = backend == getnotic_core::settings::SummarizerBackend::BuiltIn
            && !self.data.read(cx).models.installed.contains(&model);
        let missing_runtime = missing_local
            && !self
                .data
                .read(cx)
                .models
                .installed
                .contains(&ASK_RUNTIME_ID.to_string());
        self.selected_model = Some((backend, model.clone()));
        self.data.update(cx, |data, cx| {
            if missing_local {
                data.request(AppEvent::DownloadModel(model), cx);
            }
            if missing_runtime {
                data.request(AppEvent::DownloadModel(ASK_RUNTIME_ID.into()), cx);
            }
        });
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.index.running || self.attachment_loading {
            return;
        }
        if !self.index.ready(self.index_stamp(cx)) {
            self.index_notes(cx);
            return;
        }
        let question = self.question.read(cx).value().trim().to_string();
        if question.is_empty() {
            return;
        }
        if self.active.is_none() {
            self.new_session(cx);
        }
        let Some(session_id) = self.active else {
            return;
        };
        let attachment_citations = self
            .attachments
            .iter()
            .map(|file| KnowledgeCitation {
                source_type: "ask_attachment".into(),
                source_id: file.name.to_string(),
                title: file.name.to_string(),
                excerpt: file.content.clone(),
            })
            .collect::<Vec<_>>();
        let history = ask_history(&self.messages);
        let library = self.data.read(cx).library.clone();
        let user_message =
            match library.add_ask_message(session_id, "user", &question, &attachment_citations) {
                Ok(message) => message,
                Err(error) => {
                    self.error = Some(format!("{error:#}"));
                    cx.notify();
                    return;
                }
            };
        self.messages.push(Message {
            id: Some(user_message.id),
            role: "user".into(),
            content: question.clone(),
            citations: attachment_citations.clone(),
            loading: false,
        });
        self.load_sessions("", cx);
        self.attachments.clear();
        self.question
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.retrieve(
            question,
            session_id,
            user_message.id,
            history,
            attachment_citations,
            cx,
        );
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.index.running || self.attachment_loading {
            return;
        }
        if !self.index.ready(self.index_stamp(cx)) {
            self.index_notes(cx);
            return;
        }
        let Some(target) = self.retry_target else {
            return;
        };
        let Some(session_id) = self.active else {
            return;
        };
        let Some((index, history)) = ask_history_before(&self.messages, target.user_message_id)
        else {
            return;
        };
        let message = self.messages[index].clone();
        let attachments = message
            .citations
            .into_iter()
            .filter(|cite| cite.source_type == "ask_attachment")
            .collect();
        self.retrieve(
            message.content,
            session_id,
            target.user_message_id,
            history,
            attachments,
            cx,
        );
    }

    fn retrieve(
        &mut self,
        question: String,
        session_id: Uuid,
        user_message_id: Uuid,
        history: Vec<(String, String)>,
        attachments: Vec<KnowledgeCitation>,
        cx: &mut Context<Self>,
    ) {
        let library = self.data.read(cx).library.clone();
        let mode = self.data.read(cx).settings.global_ask_mode;
        let revision = self.data.read(cx).revision;
        let embedder = self.embedder(cx);
        self.loading = true;
        self.pending_session = Some(session_id);
        self.retry_target = Some(RetryTarget { user_message_id });
        let query = question.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { ask_hits(&library, &query, mode, embedder.as_ref()) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.pending_session != Some(session_id) {
                    return;
                }
                this.loading = false;
                this.pending_session = None;
                if this.active == Some(session_id) {
                    this.retry_target = Some(RetryTarget { user_message_id });
                }
                if this.data.read(cx).revision != revision || this.index.running {
                    this.error = Some(getnotic_i18n::tr("Indexing your library…").into());
                } else {
                    match result {
                        Ok(hits) if !hits.is_empty() || !attachments.is_empty() => {
                            this.start_request(
                                question,
                                session_id,
                                user_message_id,
                                ask_context(&hits, &attachments),
                                history,
                                &hits,
                                cx,
                            );
                        }
                        Ok(_) => {
                            this.error = Some(getnotic_i18n::tr("No matching sources found").into())
                        }
                        Err(error) => {
                            this.error = Some(format!("Could not search notes: {error:#}"))
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn start_request(
        &mut self,
        question: String,
        session_id: Uuid,
        user_message_id: Uuid,
        context: String,
        history: Vec<(String, String)>,
        hits: &[getnotic_core::library::KnowledgeHit],
        cx: &mut Context<Self>,
    ) {
        let settings = self.data.read(cx).settings.clone();
        let model_backend = self
            .selected_model
            .as_ref()
            .map(|(backend, _)| *backend)
            .unwrap_or(settings.summarizer_backend);
        let model_id = self
            .selected_model
            .as_ref()
            .map(|(_, model)| model.clone())
            .unwrap_or_else(|| ask_model_id(&settings));
        self.pending_citations = hits
            .iter()
            .map(|hit| KnowledgeCitation {
                source_type: hit.source_type.clone(),
                source_id: hit.source_id.clone(),
                title: hit.title.clone(),
                excerpt: hit.snippet.clone(),
            })
            .collect();
        let request_id = Uuid::new_v4();
        self.pending = Some(request_id);
        self.pending_session = Some(session_id);
        self.pending_user_message = Some(user_message_id);
        self.retry_target = None;
        self.loading = true;
        self.error = None;
        if self.active == Some(session_id) {
            self.messages.push(Message {
                id: Some(request_id),
                role: "assistant".into(),
                content: String::new(),
                citations: Vec::new(),
                loading: true,
            });
        }
        self.scroll.scroll_to_bottom();
        self.data.update(cx, |data, cx| {
            data.request(
                AppEvent::AskKnowledge {
                    request_id,
                    question,
                    context,
                    history,
                    answer_language: getnotic_i18n::current().code.into(),
                    model_backend,
                    model_id,
                    reasoning_level: settings.ask_reasoning_level,
                },
                cx,
            )
        });
        cx.notify();
    }

    fn apply_result(&mut self, cx: &mut Context<Self>) {
        let results = self.data.update(cx, |data, _| {
            std::mem::take(&mut data.ask_knowledge_results)
        });
        for (id, result) in results {
            if self.pending != Some(id) {
                continue;
            }
            self.pending = None;
            self.loading = false;
            let session_id = self.pending_session.take();
            let user_message_id = self.pending_user_message.take();
            let citations = std::mem::take(&mut self.pending_citations);
            match result {
                Ok(answer) => {
                    let message_id = if let Some(session_id) = session_id {
                        match self.data.read(cx).library.add_ask_message(
                            session_id,
                            "assistant",
                            &answer,
                            &citations,
                        ) {
                            Ok(message) => Some(message.id),
                            Err(error) => {
                                self.error = Some(format!("Could not save answer: {error:#}"));
                                None
                            }
                        }
                    } else {
                        None
                    };
                    if self.active == session_id {
                        let message = Message {
                            id: message_id,
                            role: "assistant".into(),
                            content: answer,
                            citations,
                            loading: false,
                        };
                        if let Some(index) = self
                            .messages
                            .iter()
                            .position(|message| message.id == Some(id) && message.loading)
                        {
                            self.messages[index] = message;
                        } else {
                            self.messages.push(message);
                        }
                    }
                    self.retry_target = None;
                    self.load_sessions("", cx);
                    self.scroll.scroll_to_bottom();
                }
                Err(error) => {
                    if self.active == session_id {
                        self.messages
                            .retain(|message| !(message.id == Some(id) && message.loading));
                    }
                    self.error = Some(error);
                    self.retry_target = if self.active == session_id {
                        user_message_id.map(|user_message_id| RetryTarget { user_message_id })
                    } else {
                        None
                    };
                }
            }
            cx.notify();
        }
    }
}

impl Page for AskPage {
    fn title(&self, _cx: &App) -> SharedString {
        getnotic_i18n::tr("Ask").into()
    }
    fn toolbar(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(
            h_flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Input::new(&self.query)
                        .w(px(220.))
                        .prefix(ui::icon(Ico::Search, px(14.), cx.lb().text_secondary))
                        .cleanable(true),
                )
                .child(
                    Button::new("ask-new-session")
                        .primary()
                        .icon(Icon::new(Ico::Plus))
                        .label(getnotic_i18n::tr("New conversation"))
                        .on_click(cx.listener(|this, _, _, cx| this.new_session(cx))),
                )
                .into_any_element(),
        )
    }
}

impl Render for AskPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let page = cx.entity();
        let (settings, installed) = {
            let data = self.data.read(cx);
            (data.settings.clone(), data.models.installed.clone())
        };
        let choices = ask_model_choices(&settings, &installed);
        let selected_backend = self
            .selected_model
            .as_ref()
            .map(|(backend, _)| *backend)
            .unwrap_or(settings.summarizer_backend);
        let selected_model = self
            .selected_model
            .as_ref()
            .map(|(_, model)| model.clone())
            .unwrap_or_else(|| ask_model_id(&settings));
        let selected_model_label = model_label(selected_backend, &selected_model);
        let selected_reasoning = settings.ask_reasoning_level;
        let history_collapsed = self.history_collapsed;
        let attachments = self.attachments.iter().enumerate().map(|(index, file)| {
            let name = file.name.clone();
            h_flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(lb.group_fill)
                .text_size(ty::CAPTION)
                .text_color(lb.text_secondary)
                .child(ui::icon(Ico::FileText, px(12.), lb.text_secondary))
                .child(div().max_w(px(220.)).truncate().child(name))
                .child(
                    Button::new(format!("ask-attachment-remove-{index}"))
                        .ghost()
                        .small()
                        .icon(ui::icon(Ico::X, px(12.), lb.text_secondary))
                        .tooltip(getnotic_i18n::tr("Remove attachment"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.attachments.remove(index);
                            cx.notify();
                        })),
                )
        });
        let sessions = self
            .sessions
            .iter()
            .cloned()
            .map(|session| {
                let id = session.id;
                let selected = self.active == Some(id);
                let renaming = self.rename_session == Some(id);
                let rename_input = self.rename_input.clone();
                let session_for_menu = session.clone();
                let title = answer_text::render(
                    format!("ask-session-title-{id}"),
                    &answer_text::parse(&session.title),
                    answer_text::AnswerStyle {
                        size: ty::CONTROL,
                        line_height: px(18.),
                        color: if selected { lb.accent_text } else { lb.text },
                    },
                    Rc::new(|_, _, _| {}),
                    cx,
                )
                .max_h(px(20.))
                .overflow_hidden();
                div()
                    .id(format!("ask-session-{id}"))
                    .w_full()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(selected, |d| {
                        d.bg(lb.accent_wash).text_color(lb.accent_text)
                    })
                    .when(!selected, |d| {
                        d.text_color(lb.text).hover(|s| s.bg(lb.hover))
                    })
                    .child(if renaming {
                        Input::new(&rename_input).w_full().into_any_element()
                    } else {
                        div()
                            .text_size(ty::CONTROL)
                            .font_weight(FontWeight::MEDIUM)
                            .w_full()
                            .max_h(px(20.))
                            .overflow_hidden()
                            .child(title)
                            .into_any_element()
                    })
                    .child(
                        div()
                            .mt(px(3.))
                            .text_size(ty::CAPTION)
                            .text_color(lb.text_secondary)
                            .child(
                                chrono::DateTime::<chrono::Utc>::from_timestamp(
                                    session.updated_at as i64,
                                    0,
                                )
                                .map(|t| {
                                    t.with_timezone(&chrono::Local)
                                        .format("%b %d, %H:%M")
                                        .to_string()
                                })
                                .unwrap_or_default(),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.rename_session.is_none() {
                            this.open_session(id, cx)
                        }
                    }))
                    .context_menu({
                        let session_for_menu = session_for_menu.clone();
                        let page = page.clone();
                        move |menu, _, _| {
                            menu.item(PopupMenuItem::new(getnotic_i18n::tr("Rename")).on_click({
                                let page = page.clone();
                                let session = session_for_menu.clone();
                                move |_, window, cx| {
                                    page.update(cx, |this, cx| {
                                        this.begin_rename(&session, window, cx)
                                    });
                                }
                            }))
                            .item(
                                PopupMenuItem::new(getnotic_i18n::tr("Delete")).on_click({
                                    let page = page.clone();
                                    move |_, _, cx| {
                                        page.update(cx, |this, cx| {
                                            this.delete_session(session_for_menu.id, cx)
                                        });
                                    }
                                }),
                            )
                        }
                    })
            })
            .collect::<Vec<_>>();
        let history_panel = (!history_collapsed).then(|| {
            v_flex()
                .w(px(280.))
                .flex_none()
                .h_full()
                .border_r_1()
                .border_color(lb.separator)
                .p(px(12.))
                .gap(px(6.))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(ty::CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(lb.text_secondary)
                        .child(getnotic_i18n::tr("HISTORY")),
                )
                .children(sessions)
                .into_any_element()
        });
        let messages = self.messages.iter().enumerate().map(|(ix, message)| {
            let user = message.role == "user";
            let loading = message.loading;
            let text = message.content.clone();
            let copied = self.copied_answer == Some(ix);
            let attachments = message
                .citations
                .iter()
                .filter(|cite| cite.source_type == "ask_attachment")
                .map(|cite| {
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(7.))
                        .bg(lb.window)
                        .text_size(ty::CAPTION)
                        .text_color(lb.text_secondary)
                        .child(ui::icon(Ico::Paperclip, px(12.), lb.text_secondary))
                        .child(cite.title.clone())
                })
                .collect::<Vec<_>>();
            let data = self.data.clone();
            let sources = message
                .citations
                .iter()
                .filter(|cite| {
                    cite.source_type != "ask_message" && cite.source_type != "ask_attachment"
                })
                .enumerate()
                .map(|(source_index, cite)| {
                    let source_type = cite.source_type.clone();
                    let source_id = cite.source_id.clone();
                    let data = data.clone();
                    div()
                        .id(format!("ask-source-{ix}-{source_id}"))
                        .text_color(lb.accent_text)
                        .cursor_pointer()
                        .hover(|this| this.text_color(lb.text))
                        .child(format!(
                            "{}{}",
                            if source_index == 0 { "" } else { " " },
                            cite.title
                        ))
                        .on_click(move |_, _, cx| {
                            data.update(cx, |data, cx| {
                                if source_type == "audio" {
                                    if let Ok(meeting_id) = Uuid::parse_str(&source_id) {
                                        data.open_meeting_from_ask(
                                            meeting_id,
                                            crate::state::MeetingTab::Summary,
                                            None,
                                            cx,
                                        );
                                    }
                                } else if source_type == "note" {
                                    data.open_document(source_id.clone(), cx);
                                }
                            });
                        })
                })
                .collect::<Vec<_>>();
            v_flex()
                .w_full()
                .items_end()
                .when(!user, |v| v.items_start())
                .child(
                    v_flex()
                        .min_w_0()
                        .when(!user, |v| v.w_full())
                        .max_w(px(760.))
                        .gap(px(8.))
                        .px(px(14.))
                        .py(px(12.))
                        .rounded(px(10.))
                        .bg(if user { lb.group_fill } else { lb.accent_wash })
                        .text_color(lb.text)
                        .child(if loading {
                            h_flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(ty::BODY)
                                .text_color(lb.text_secondary)
                                .child(Spinner::new().small())
                                .child(getnotic_i18n::tr("Thinking…"))
                                .into_any_element()
                        } else {
                            answer_text::render(
                                format!("ask-message-content-{ix}"),
                                &answer_text::parse(&message.content),
                                answer_text::AnswerStyle {
                                    size: ty::BODY,
                                    line_height: px(22.),
                                    color: lb.text,
                                },
                                Rc::new(|_, _, _| {}),
                                cx,
                            )
                            .into_any_element()
                        })
                        .when(!attachments.is_empty(), |v| {
                            v.child(h_flex().flex_wrap().gap(px(6.)).children(attachments))
                        })
                        .when(!user && !loading && !sources.is_empty(), |v| {
                            v.child(ui::divider(cx)).child(
                                h_flex()
                                    .w_full()
                                    .flex_wrap()
                                    .gap(px(6.))
                                    .text_size(ty::CAPTION)
                                    .text_color(lb.text_secondary)
                                    .child(getnotic_i18n::tr("Files"))
                                    .children(sources),
                            )
                        })
                        .when(!user && !loading, |v| {
                            v.child(
                                h_flex().w_full().justify_between().items_center().child(
                                    Button::new(format!("ask-copy-{ix}"))
                                        .ghost()
                                        .small()
                                        .icon(ui::icon(
                                            if copied { Ico::Check } else { Ico::Copy },
                                            px(13.),
                                            lb.text_secondary,
                                        ))
                                        .label(getnotic_i18n::tr(if copied {
                                            "Copied"
                                        } else {
                                            "Copy answer"
                                        }))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(
                                                gpui_kit::ClipboardItem::new_string(text.clone()),
                                            );
                                            this.copied_answer = Some(ix);
                                            cx.notify();
                                        })),
                                ),
                            )
                        })
                        .id(format!("ask-message-{ix}")),
                )
        });
        h_flex()
            .size_full()
            .bg(lb.window)
            .when_some(history_panel, |this, panel| this.child(panel))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scrollbar()
                            .p(px(24.))
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(860.))
                                    .mx_auto()
                                    .gap(px(18.))
                                    .children(messages)
                                    .when(self.messages.is_empty(), |v| {
                                        v.child(ui::empty_state(
                                            Ico::Sparkles,
                                            getnotic_i18n::tr("Ask your knowledge base"),
                                            getnotic_i18n::tr(if self.index.running {
                                                "Indexing your library…"
                                            } else {
                                                "Ask questions across your audio and text notes."
                                            }),
                                            cx,
                                        ))
                                    }),
                            )
                            .when_some(self.index_error.clone().or_else(|| self.error.clone()), |v, error| {
                                v.child(
                                    h_flex()
                                        .w_full()
                                        .px(px(20.))
                                        .py(px(8.))
                                        .gap(px(10.))
                                        .items_center()
                                        .justify_between()
                                        .text_color(lb.attention_text)
                                        .child(div().flex_1().child(error))
                                        .when(
                                            (self.retry_target.is_some() || self.index_error.is_some()) && !self.loading && !self.index.running,
                                            |row| {
                                                row.child(
                                                    Button::new("ask-retry")
                                                        .outline()
                                                        .small()
                                                        .label(getnotic_i18n::tr("Retry"))
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.retry(cx)
                                                        })),
                                                )
                                            },
                                        ),
                                )
                            }),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(860.))
                            .mx_auto()
                            .p(px(16.))
                            .child(
                                v_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .p(px(10.))
                                    .rounded(px(14.))
                                    .border_1()
                                    .border_color(lb.separator)
                                    .bg(lb.elevated)
                                    .when(!self.attachments.is_empty(), |v| {
                                        v.child(h_flex().flex_wrap().gap(px(6.)).children(attachments))
                                    })
                                    .child(
                                        Textarea::new(&self.question)
                                            .w_full()
                                            .h(px(96.))
                                            .appearance(false),
                                    )
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .items_center()
                                            .gap(px(6.))
                                            .child(
                                                Button::new("ask-attach-files")
                                                    .outline()
                                                    .small()
                                                    .border_color(lb.separator)
                                                    .bg(lb.elevated)
                                                    .text_color(lb.text)
                                                    .disabled(
                                                        self.loading
                                                            || self.attachment_loading
                                                            || self.attachments.len() >= MAX_ASK_FILES,
                                                    )
                                                    .icon(ui::icon(
                                                        if self.attachment_loading {
                                                            Ico::LoaderCircle
                                                        } else {
                                                            Ico::Paperclip
                                                        },
                                                        px(14.),
                                                        lb.text_secondary,
                                                    ))
                                                    .label(getnotic_i18n::tr("Attach"))
                                                    .tooltip(getnotic_i18n::tr("Attach text files"))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.pick_attachments(cx)
                                                    })),
                                            )
                                            .child(
                                                Button::new("ask-model-choice")
                                                    .outline()
                                                    .small()
                                                    .border_color(lb.separator)
                                                    .bg(lb.elevated)
                                                    .text_color(lb.text)
                                                    .label(getnotic_i18n::format(
                                                        "Model: {0}",
                                                        &[("0", selected_model_label)],
                                                    ))
                                                    .dropdown_menu({
                                                        let choices = choices.clone();
                                                        let page = page.clone();
                                                        move |mut menu, _, _| {
                                                            for (label, backend, model) in &choices {
                                                                let page = page.clone();
                                                                let backend = *backend;
                                                                let model = model.clone();
                                                                menu = menu.item(
                                                                    PopupMenuItem::new(label.clone())
                                                                        .checked(
                                                                            backend == selected_backend
                                                                                && *model == selected_model,
                                                                        )
                                                                .on_click({
                                                                    let model = model.clone();
                                                                    move |_, _, cx| {
                                                                            page.update(cx, |this, cx| {
                                                                        this.select_model(backend, model.clone(), cx)
                                                                            });
                                                                    }
                                                                }),
                                                                );
                                                            }
                                                            menu
                                                        }
                                                    }),
                                            )
                                            .child(
                                                Button::new("ask-reasoning-choice")
                                                    .outline()
                                                    .small()
                                                    .border_color(lb.separator)
                                                    .bg(lb.elevated)
                                                    .text_color(lb.text)
                                                    .label(getnotic_i18n::format(
                                                        "Reasoning: {0}",
                                                        &[("0", getnotic_i18n::tr(reasoning_label(selected_reasoning)).to_string())],
                                                    ))
                                                    .dropdown_menu({
                                                        use getnotic_core::settings::ReasoningLevel as Level;
                                                        let levels = [
                                                            Level::Automatic,
                                                            Level::Off,
                                                            Level::Minimal,
                                                            Level::Low,
                                                            Level::Medium,
                                                            Level::High,
                                                            Level::Xhigh,
                                                            Level::Max,
                                                        ];
                                                        let data = self.data.clone();
                                                        move |mut menu, _, _| {
                                                            for level in levels {
                                                                let data = data.clone();
                                                                menu = menu.item(
                                                                    PopupMenuItem::new(getnotic_i18n::tr(reasoning_label(level)))
                                                                        .checked(level == selected_reasoning)
                                                                        .on_click(move |_, _, cx| {
                                                                            data.update(cx, |data, cx| {
                                                                                data.update_settings(
                                                                                    |settings| settings.ask_reasoning_level = level,
                                                                                    cx,
                                                                                );
                                                                            });
                                                                        }),
                                                                );
                                                            }
                                                            menu
                                                        }
                                                    }),
                                            )
                                            .child(div().flex_1())
                                            .child(
                                                Button::new("ask-send")
                                                    .primary()
                                                    .disabled(
                                                        self.loading
                                                            || self.index.running
                                                            || self.attachment_loading,
                                                    )
                                                    .label(if self.loading {
                                                        getnotic_i18n::tr("Thinking…")
                                                    } else if self.index.running {
                                                        getnotic_i18n::tr("Indexing your library…")
                                                    } else {
                                                        getnotic_i18n::tr("Send")
                                                    })
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.send(window, cx)
                                                    })),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(10.))
                            .right(px(14.))
                            .child(
                                Button::new("ask-history-toggle")
                                    .ghost()
                                    .small()
                                    .icon(ui::icon(
                                        if history_collapsed {
                                            Ico::Minimize
                                        } else {
                                            Ico::Expand
                                        },
                                        px(16.),
                                        lb.text_secondary,
                                    ))
                                    .tooltip(getnotic_i18n::tr(if history_collapsed {
                                        "Restore history"
                                    } else {
                                        "Maximize answer"
                                    }))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_history(cx)
                                    })),
                            ),
                    )
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::KnowledgeIndexState;
    use super::{
        GlobalAskMode, Message, ask_history_before, ask_hits, ask_model_choices, ask_model_id,
        model_label, read_attachment,
    };
    use getnotic_core::{Library, LibraryPaths, Settings, settings::SummarizerBackend};

    #[test]
    fn knowledge_index_blocks_stale_queries_and_retries_only_when_needed() {
        let mut index = KnowledgeIndexState::default();
        assert!(!index.ready((1, false)));
        assert!(index.begin((1, false)));
        assert!(!index.begin((1, false)));
        assert!(!index.ready((1, false)));
        index.finish((1, false), true);
        assert!(index.ready((1, false)));
        assert!(!index.begin((1, false)));
        assert!(!index.ready((2, false)));
        assert!(index.begin((2, false)));
        index.finish((2, false), false);
        assert!(!index.ready((2, false)));
        assert!(!index.needs_refresh((2, false)));
        assert!(index.begin((2, false))); // explicit retry
        index.finish((2, false), true);
        assert!(index.needs_refresh((2, true))); // installed model became ready
        assert!(index.begin((2, true)));
        index.finish((2, true), true);
        assert!(!index.ready((3, true))); // edited while the index was running
        assert!(index.needs_refresh((3, true)));
    }

    #[test]
    fn ask_defaults_to_the_text_model() {
        let mut settings = Settings::default();
        settings.built_in_model_id = "text-model".into();
        assert_eq!(ask_model_id(&settings), "text-model");
        assert_eq!(settings.summarizer_backend, SummarizerBackend::BuiltIn);
    }

    #[test]
    fn retry_history_excludes_the_saved_question_being_retried() {
        let retry_id = uuid::Uuid::new_v4();
        let messages = vec![
            Message {
                id: Some(uuid::Uuid::new_v4()),
                role: "user".into(),
                content: "Earlier question".into(),
                citations: vec![],
                loading: false,
            },
            Message {
                id: Some(uuid::Uuid::new_v4()),
                role: "assistant".into(),
                content: "Earlier answer".into(),
                citations: vec![],
                loading: false,
            },
            Message {
                id: Some(retry_id),
                role: "user".into(),
                content: "Question to retry".into(),
                citations: vec![],
                loading: false,
            },
        ];

        let (index, history) = ask_history_before(&messages, retry_id).unwrap();
        assert_eq!(index, 2);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].1, "Earlier question");
        assert_eq!(history[1].1, "Earlier answer");
    }

    #[test]
    fn composer_model_choices_follow_text_model_source() {
        let mut settings = Settings::default();
        settings.built_in_model_id = getnotic_ai::catalog::DEFAULT_THINK_ID.into();
        let choices =
            ask_model_choices(&settings, &[getnotic_ai::catalog::DEFAULT_THINK_ID.into()]);
        assert!(!choices.is_empty());
        assert!(choices.len() > 1);
        assert!(
            choices
                .iter()
                .all(|(_, backend, _)| *backend == SummarizerBackend::BuiltIn)
        );

        settings.summarizer_backend = SummarizerBackend::OpenAICompatible;
        settings.openai_model = "remote-model".into();
        let choices = ask_model_choices(&settings, &["local-model".into()]);
        assert!(!choices.is_empty());
        assert!(
            choices
                .iter()
                .all(|(_, backend, _)| *backend != SummarizerBackend::BuiltIn)
        );
        assert!(choices.iter().any(|(_, backend, model)| {
            *backend == SummarizerBackend::OpenAICompatible && model == "remote-model"
        }));
    }

    #[test]
    fn remote_composer_includes_claude_code_default_model() {
        use getnotic_core::settings::SubscriptionPlan;
        let mut settings = Settings {
            summarizer_backend: SummarizerBackend::ClaudePlan,
            ..Settings::default()
        };
        SubscriptionPlan::Claude.set_approved(&mut settings, true);

        let choices = ask_model_choices(&settings, &[]);
        assert!(choices.iter().any(|(_, backend, model)| {
            *backend == SummarizerBackend::ClaudePlan && model.is_empty()
        }));
        assert!(
            model_label(settings.summarizer_backend, &ask_model_id(&settings))
                .contains(getnotic_i18n::tr("Claude Code default"))
        );
    }

    #[test]
    fn ask_attachments_accept_bounded_utf8_text_and_reject_binary_formats() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.md");
        std::fs::write(&text, "First line\nSecond line").unwrap();
        let attachment = read_attachment(&text).unwrap();
        assert_eq!(attachment.name.as_ref(), "notes.md");
        assert_eq!(attachment.content, "First line\nSecond line");

        let pdf = dir.path().join("notes.pdf");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        assert!(read_attachment(&pdf).is_err());
    }

    #[test]
    fn wiki_ask_uses_note_sources_and_one_hop_graph_context() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        library
            .index_knowledge_source("note", "n-1", "Mango planning", "mango plans")
            .unwrap();
        library
            .index_knowledge_source("audio", "a-1", "Voice meeting", "related decision")
            .unwrap();
        library
            .index_knowledge_source("wiki", "w-1", "Old Wiki", "mango legacy page")
            .unwrap();
        library
            .replace_knowledge_graph_edges(&[("note:n-1".into(), "audio:a-1".into())])
            .unwrap();

        let wiki = ask_hits(&library, "mango", GlobalAskMode::Wiki, None).unwrap();
        assert_eq!(
            wiki.iter()
                .map(|hit| hit.source_type.as_str())
                .collect::<Vec<_>>(),
            vec!["note", "audio"]
        );
        let sqlite = ask_hits(&library, "mango", GlobalAskMode::Sqlite, None).unwrap();
        assert!(
            sqlite
                .iter()
                .all(|hit| matches!(hit.source_type.as_str(), "note" | "audio"))
        );
    }
}
