//! Queue and local history for subtitle-first imports and explicit video exports.
mod browser_bridge;
mod history;
mod web;

use crate::{
    i18n::{CONTENT_LANGUAGES, content_language_label, h_flex},
    state::{AppData, AppEvent, MeetingTab, Section, SettingsCategory},
    theme::{LbThemeExt as _, ty},
    ui::{self, Ico, list_table},
};
use chrono::{DateTime, Local, Utc};
use getnotic_core::Meeting;
use getnotic_engine::link_download::{self as download, Failure, Progress, Request, Tool};
use getnotic_i18n::{format, tr};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
    tab::{Tab, TabBar},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, relative,
};
use history::History;
use parking_lot::Mutex;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
enum Status {
    #[default]
    Queued,
    Working(String, Option<u8>),
    Failed(Option<Failure>, String),
    Interrupted,
    NeedsBrowser,
    Cancelled,
    Completed,
}

impl Status {
    fn pending(&self) -> bool {
        matches!(self, Self::Queued | Self::Working(..))
    }

    fn finished(&self) -> bool {
        matches!(self, Self::Cancelled | Self::Completed)
    }
}

struct DownloadTask {
    id: usize,
    url: String,
    translation_target: Option<String>,
    status: Status,
    saved: Option<Meeting>,
    staged_audio: Option<uuid::Uuid>,
    web: bool,
    document: Option<String>,
    allow_browser_fallback: bool,
    cookie: Option<String>,
    video: Option<PathBuf>,
    video_saved: bool,
    title: Option<String>,
    updated_at: DateTime<Utc>,
}

impl DownloadTask {
    fn title(&self) -> &str {
        self.saved
            .as_ref()
            .map(|note| note.title.as_str())
            .or(self.title.as_deref())
            .unwrap_or(&self.url)
    }

    fn status_label(&self) -> &str {
        match &self.status {
            Status::Queued => tr("Queued"),
            Status::Working(label, _) => label,
            Status::Failed(..) => tr("Failed"),
            Status::Interrupted => tr("Interrupted"),
            Status::NeedsBrowser => tr("Failed"),
            Status::Cancelled => tr("Canceled"),
            Status::Completed if self.video_saved => tr("Video saved."),
            Status::Completed => tr("Saved"),
        }
    }
}

#[derive(Default)]
struct Queue {
    tasks: Vec<DownloadTask>,
    next_id: usize,
    active: Option<Active>,
}

struct Active {
    id: usize,
    run_id: uuid::Uuid,
    page_only: bool,
    cancel: Arc<AtomicBool>,
    browser_fallback: Arc<Mutex<BrowserFallback>>,
}

#[derive(Default, PartialEq, Eq)]
enum BrowserFallback {
    #[default]
    Disabled,
    Allowed,
    InUse,
}

fn acquire_with_browser_fallback<T>(
    request: &mut Request,
    fallback: &Mutex<BrowserFallback>,
    cancel: &AtomicBool,
    browser_cookie_argument: impl FnOnce() -> Result<String, Failure>,
    mut acquire: impl FnMut(&Request) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let mut acquire = |request: &Request| {
        acquire(request).map_err(|err| {
            if request.cookie.is_some()
                && err.downcast_ref::<Failure>() == Some(&Failure::Authentication)
            {
                Failure::BrowserAccessDenied.into()
            } else {
                err
            }
        })
    };
    let result = acquire(request);
    if request.cookie.is_some()
        || result
            .as_ref()
            .err()
            .and_then(|err| err.downcast_ref::<Failure>())
            != Some(&Failure::Authentication)
    {
        return result;
    }
    {
        let mut state = fallback.lock();
        if *state != BrowserFallback::Allowed || cancel.load(Ordering::Relaxed) {
            return result;
        }
        // Navigation either revokes an unused grant or cancels an authenticated run.
        *state = BrowserFallback::InUse;
    }
    download::download_event(format_args!("event=browser_retry reason=authentication"));
    request.cookie = Some(browser_cookie_argument()?);
    if cancel.load(Ordering::Relaxed) {
        return Err(Failure::Cancelled.into());
    }
    acquire(request)
}

fn browser_cookie_argument() -> Result<String, Failure> {
    getnotic_platform::browser_profile::default_profile()
        .map(|profile| {
            download::download_event(format_args!(
                "event=browser_profile_resolved browser={}",
                profile.browser
            ));
            profile.cookie_argument()
        })
        .map_err(|_| {
            download::download_event(format_args!("event=browser_profile_unavailable"));
            Failure::Browser
        })
}

impl Queue {
    #[cfg(test)]
    fn add(
        &mut self,
        input: &str,
        target: &str,
        allow_browser_fallback: bool,
    ) -> (Vec<String>, usize) {
        self.add_links(input, Some(target), allow_browser_fallback)
    }

    fn add_links(
        &mut self,
        input: &str,
        target: Option<&str>,
        allow_browser_fallback: bool,
    ) -> (Vec<String>, usize) {
        let web = target.is_none();
        let mut seen: HashSet<_> = self
            .tasks
            .iter()
            .filter(|task| task.web == web && !(web && matches!(task.status, Status::Completed)))
            .map(|task| task.url.clone())
            .collect();
        let mut invalid = Vec::new();
        let mut duplicates = 0;
        for line in input.lines().map(str::trim).filter(|line| !line.is_empty()) {
            match download::validate_url(line) {
                Ok(url) if seen.insert(url.clone()) => {
                    self.tasks.push(DownloadTask {
                        id: self.next_id,
                        url,
                        translation_target: target.map(str::to_owned),
                        status: Status::Queued,
                        saved: None,
                        staged_audio: None,
                        web,
                        document: None,
                        allow_browser_fallback,
                        cookie: None,
                        video: None,
                        video_saved: false,
                        title: None,
                        updated_at: Utc::now(),
                    });
                    self.next_id += 1;
                }
                Ok(_) => duplicates += 1,
                Err(_) => invalid.push(line.to_owned()),
            }
        }
        (invalid, duplicates)
    }

    fn next(&self) -> Option<usize> {
        if self.active.is_some() {
            return None;
        }
        self.tasks
            .iter()
            .find(|task| matches!(task.status, Status::Queued))
            .map(|task| task.id)
    }

    fn task_mut(&mut self, id: usize) -> Option<&mut DownloadTask> {
        self.tasks.iter_mut().find(|task| task.id == id)
    }

    fn retry(&mut self, id: usize) {
        if let Some(index) = self.tasks.iter().position(|task| {
            task.id == id
                && matches!(
                    task.status,
                    Status::Failed(..)
                        | Status::Cancelled
                        | Status::Interrupted
                        | Status::NeedsBrowser
                )
        }) {
            let mut task = self.tasks.remove(index);
            task.status = Status::Queued;
            self.tasks.push(task);
        }
    }

    fn tool_installed(&mut self, current_id: usize, tool: Tool) {
        for task in &mut self.tasks {
            if task.id != current_id
                && task.cookie.is_none()
                && task.video.is_none()
                && matches!(task.status, Status::Failed(Some(failure), _) if failure == tool_failure(tool))
            {
                task.status = Status::Queued;
            }
        }
    }

    fn cancel(&mut self, id: usize) {
        if let Some(active) = self.active.as_ref().filter(|active| active.id == id) {
            active.cancel.store(true, Ordering::Relaxed);
            if let Some(task) = self.task_mut(id) {
                task.status = Status::Working(tr("Cancelling…").into(), None);
            }
        } else if let Some(task) = self.task_mut(id)
            && matches!(task.status, Status::Queued)
        {
            task.status = Status::Cancelled;
            task.updated_at = Utc::now();
        }
    }

    fn leave_page(&mut self) {
        for task in &mut self.tasks {
            task.allow_browser_fallback = false;
            task.cookie = None;
        }
        if let Some(id) = self
            .active
            .as_ref()
            .filter(|run| {
                let fallback = std::mem::take(&mut *run.browser_fallback.lock());
                run.page_only || fallback == BrowserFallback::InUse
            })
            .map(|run| run.id)
        {
            self.cancel(id);
        }
    }
}

pub struct LinkDownload {
    data: Entity<AppData>,
    _subscriptions: [Subscription; 3],
    input: Entity<TextareaState>,
    web_tab: bool,
    translation_target: &'static str,
    queue: Queue,
    list_page: usize,
    _browser: Option<browser_bridge::Bridge>,
    history: Option<History>,
    history_error: bool,
    invalid: usize,
    duplicates: usize,
}

// File pickers and actions that grant access never enter the automatic queue.
#[derive(Default, Clone, Copy)]
struct Start {
    allow_cookies: bool,
    install: Option<Tool>,
    choose_video: bool,
    reuse_cookie: bool,
}

enum WebStart {
    Fetch,
    Import(PathBuf),
    Refine,
}

fn web_failure_code(error: &anyhow::Error) -> &'static str {
    error
        .downcast_ref::<Failure>()
        .map_or("web_capture_failed", |failure| failure.code())
}

impl LinkDownload {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&data, |this, data, cx| {
            if data.read(cx).section != Section::Downloads {
                this.queue.leave_page();
            }
            cx.notify();
        });
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(tr("Enter a valid audio or video link."))
        });
        let input_subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.invalid = 0;
                this.duplicates = 0;
                window.refresh();
                cx.notify();
            }
        });
        let locale_subscription =
            cx.observe_global_in::<crate::i18n::InterfaceLocale>(window, |page, window, cx| {
                page.update_link_placeholder(window, cx);
            });
        let library = &data.read(cx).library;
        let history = History::new(library);
        let (queue, history) = match history.load(library) {
            Ok(queue) => (queue, Some(history)),
            Err(_) => {
                log::warn!("Download history could not be read; leaving the existing file intact");
                (Queue::default(), None)
            }
        };
        let browser = if cfg!(test) {
            None
        } else {
            Self::listen_for_browser(cx)
        };
        Self {
            data,
            _subscriptions: [subscription, input_subscription, locale_subscription],
            input,
            web_tab: false,
            translation_target: "zh",
            queue,
            list_page: 1,
            _browser: browser,
            history_error: history.is_none(),
            history,
            invalid: 0,
            duplicates: 0,
        }
    }

    fn save_history(&mut self) {
        if let Some(history) = &self.history {
            self.history_error = history.save(&self.queue).is_err();
        }
    }

    fn remove_tasks(&mut self, remove: impl Fn(&DownloadTask) -> bool, cx: &mut Context<Self>) {
        let paths = self.data.read(cx).library.paths().clone();
        let mut staged = Vec::new();
        self.queue.tasks.retain(|task| {
            if !remove(task) {
                return true;
            }
            staged.extend(task.staged_audio);
            false
        });
        self.save_history();
        for id in staged {
            let _ = std::fs::remove_file(download::staged_audio_path(&paths, id));
        }
        cx.notify();
    }

    fn listen_for_browser(cx: &mut Context<Self>) -> Option<browser_bridge::Bridge> {
        let (bridge, receive) = match browser_bridge::Bridge::start() {
            Ok(server) => server,
            Err(error) => {
                log::warn!("Could not start the local browser capture receiver: {error}");
                return None;
            }
        };
        cx.spawn(async move |page, cx| {
            while let Ok((mut capture, reply)) = receive.recv().await {
                if reply.is_closed() {
                    continue;
                }
                let (url, cookies) = match &mut capture {
                    browser_bridge::Capture::WebLink { url, cookies }
                    | browser_bridge::Capture::Media { url, cookies } => (url, cookies),
                };
                let status = if url.len() > 8192 {
                    400
                } else if let Ok(url) = download::validate_url(url) {
                    if let Some(cookies) = cookies.take() {
                        match cx
                            .background_spawn(async move {
                                download::site_cookies::update_from_browser(&url, &cookies)
                            })
                            .await
                        {
                            Ok(()) => {}
                            Err(Failure::SiteCookiesStorage) => {
                                let _ = reply.try_send(503);
                                continue;
                            }
                            Err(_) => {
                                let _ = reply.try_send(400);
                                continue;
                            }
                        }
                    }
                    page.update(cx, |this, cx| this.accept_browser_capture(capture, cx))
                        .unwrap_or(503)
                } else {
                    400
                };
                let _ = reply.try_send(status);
            }
        })
        .detach();
        Some(bridge)
    }

    fn accept_browser_capture(
        &mut self,
        capture: browser_bridge::Capture,
        cx: &mut Context<Self>,
    ) -> u16 {
        let (url, web) = match capture {
            browser_bridge::Capture::Media { url, .. } => (url, false),
            browser_bridge::Capture::WebLink { url, .. } => (url, true),
        };
        if url.len() > 8192 {
            return 400;
        }
        let Ok(url) = download::validate_url(&url) else {
            return 400;
        };
        let existing = self.queue.tasks.iter().rev().find(|task| {
            task.web == web && task.url == url && !(web && matches!(task.status, Status::Completed))
        });
        if let Some(task) = existing {
            if !web
                || !matches!(
                    task.status,
                    Status::Interrupted
                        | Status::Cancelled
                        | Status::NeedsBrowser
                        | Status::Failed(..)
                )
            {
                return 409;
            }
            self.queue.retry(task.id);
        } else {
            self.queue
                .add_links(&url, (!web).then_some(self.translation_target), false);
        }
        self.save_history();
        self.advance(cx);
        self.data.update(cx, |data, cx| {
            data.show_message(
                tr(if web {
                    "Browser link added to Web Notes"
                } else {
                    "Browser media added to Downloads"
                }),
                cx,
            );
        });
        cx.notify();
        202
    }

    fn open_add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_web_tab(false, window, cx);
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(page) = page.upgrade() else {
                return dialog;
            };
            let view = page.read(cx);
            let current_target = view.translation_target;
            let language_page = page.downgrade();
            let tabs_page = page.downgrade();
            let web = view.web_tab;
            // Tab::icon is icon-only; keep the icon and visible label in the same content row.
            let kind_tab = |id: &'static str, icon: Ico, label: &'static str| {
                Tab::new()
                    .debug_selector(|| id.into())
                    .aria_label(label)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(Icon::new(icon).size(px(14.)))
                            .child(label),
                    )
            };
            let lb = cx.lb();
            let language = Button::new("download-translation-target")
                .ghost()
                .icon(Icon::new(Ico::ChevronDown))
                .label(download_language_label(current_target))
                .dropdown_menu(move |mut menu, _, _| {
                    for code in ["zh", ""].into_iter().chain(
                        CONTENT_LANGUAGES
                            .into_iter()
                            .map(|(code, _)| code)
                            .filter(|code| *code != "zh"),
                    ) {
                        let page = language_page.clone();
                        menu = menu.item(
                            PopupMenuItem::new(download_language_label(code))
                                .checked(code == current_target)
                                .on_click(move |_, window, cx| {
                                    let _ = page.update(cx, |view, cx| {
                                        view.translation_target = code;
                                        cx.notify();
                                    });
                                    window.refresh();
                                }),
                        );
                    }
                    menu.max_h(px(280.)).scrollable(true)
                });
            dialog
                .centered()
                .w(px(440.))
                .p(px(16.))
                .rounded(px(8.))
                .bg(lb.elevated)
                .border_color(lb.separator)
                .shadow_lg()
                .close_button(false)
                .overlay_closable(false)
                .title(
                    div()
                        .text_size(ty::COLUMN_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Add downloads")),
                )
                .child(
                    v_flex()
                        .gap(px(8.))
                        .child(
                            TabBar::new("download-kind")
                                .pill()
                                .self_start()
                                .selected_index(usize::from(web))
                                .child(kind_tab(
                                    "download-media-tab",
                                    Ico::Video,
                                    tr("Audio and video"),
                                ))
                                .child(kind_tab("download-web-tab", Ico::Globe, tr("Web page")))
                                .on_click(move |index, window, cx| {
                                    let _ = tabs_page.update(cx, |view, cx| {
                                        view.set_web_tab(*index == 1, window, cx)
                                    });
                                }),
                        )
                        .child(
                            Textarea::new(&view.input)
                                .aria_label(tr(if web {
                                    "Web page links"
                                } else {
                                    "Video or audio links"
                                }))
                                .appearance(false)
                                .rounded(px(6.))
                                .bg(lb.group_fill)
                                .border_1()
                                .border_color(
                                    if view.input.read(cx).focus_handle(cx).is_focused(window) {
                                        lb.supporting
                                    } else {
                                        lb.separator
                                    },
                                ),
                        )
                        .when(view.invalid > 0, |body| {
                            body.child(div().text_sm().text_color(lb.attention_text).child(format(
                                "{count} invalid link(s) left in the input.",
                                &[("count", view.invalid.to_string())],
                            )))
                        })
                        .when(view.duplicates > 0, |body| {
                            body.child(div().text_sm().text_color(lb.supporting).child(format(
                                "{count} duplicate link(s) skipped.",
                                &[("count", view.duplicates.to_string())],
                            )))
                        }),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .flex_wrap()
                        .justify_between()
                        .when(!web, |footer| {
                            footer.child(
                                h_flex()
                                    .gap(px(4.))
                                    .flex_wrap()
                                    .child(
                                        div()
                                            .text_size(ty::SECONDARY)
                                            .text_color(lb.supporting)
                                            .child(tr("Translation language")),
                                    )
                                    .child(language),
                            )
                        })
                        .child(
                            h_flex()
                                .gap(px(4.))
                                .justify_end()
                                .flex_grow(1.)
                                .child(
                                    Button::new("download-add-close")
                                        .ghost()
                                        .label(tr("Cancel"))
                                        .on_click(|_, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("download-add-submit")
                                        .primary()
                                        .label(tr(if web {
                                            "Capture web page"
                                        } else {
                                            "Download"
                                        }))
                                        .disabled(view.input.read(cx).value().trim().is_empty())
                                        .on_click(move |_, window, cx| {
                                            page.update(cx, |this, cx| this.add(window, cx));
                                        }),
                                ),
                        ),
                )
        });
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn set_web_tab(&mut self, web: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.web_tab = web;
        self.update_link_placeholder(window, cx);
        self.invalid = 0;
        self.duplicates = 0;
        window.refresh();
        cx.notify();
    }

    fn update_link_placeholder(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_placeholder(
                tr(if self.web_tab {
                    "Paste web page links, one per line."
                } else {
                    "Enter a valid audio or video link."
                }),
                window,
                cx,
            );
        });
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.read(cx).section != Section::Downloads {
            return;
        }
        let before = self.queue.tasks.len();
        let (invalid, duplicates) = self.queue.add_links(
            self.input.read(cx).value().as_ref(),
            (!self.web_tab).then_some(self.translation_target),
            !self.web_tab,
        );
        self.input.update(cx, |input, cx| {
            input.set_value(invalid.join("\n"), window, cx)
        });
        self.invalid = invalid.len();
        self.duplicates = duplicates;
        if self.queue.tasks.len() > before {
            self.list_page = 1;
            self.save_history();
            window.close_dialog(cx);
        } else {
            window.refresh();
        }
        self.advance(cx);
        cx.notify();
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.queue.next() {
            self.start(id, Start::default(), cx);
        }
    }

    fn start_web(&mut self, id: usize, action: WebStart, cx: &mut Context<Self>) {
        use web::Capture;
        if self.queue.active.is_some() {
            return;
        }
        let engine = cx
            .try_global::<crate::bridge::EngineHandle>()
            .map(|handle| handle.0.clone());
        let settings = self.data.read(cx).settings.clone();
        let Some(task) = self.queue.task_mut(id).filter(|task| {
            task.web
                && match &action {
                    WebStart::Fetch => matches!(task.status, Status::Queued),
                    WebStart::Import(_) => {
                        task.document.is_none()
                            && matches!(
                                task.status,
                                Status::NeedsBrowser | Status::Failed(..) | Status::Interrupted
                            )
                    }
                    WebStart::Refine => {
                        task.document.is_some() && matches!(task.status, Status::Completed)
                    }
                }
        }) else {
            return;
        };
        let url = task.url.clone();
        let document = task.document.clone();
        let refine = matches!(action, WebStart::Refine);
        let run_id = uuid::Uuid::new_v4();
        let cancel = Arc::new(AtomicBool::new(false));
        task.status = Status::Working(
            tr(if refine {
                "Organizing Markdown"
            } else {
                "Reading web page"
            })
            .into(),
            None,
        );
        self.queue.active = Some(Active {
            id,
            run_id,
            page_only: false,
            cancel: cancel.clone(),
            browser_fallback: Default::default(),
        });
        self.save_history();
        cx.spawn(async move |page, cx| {
            let worker_cancel = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    download::with_download_run(run_id, || {
                        let result = (|| {
                            let capture = match action {
                                WebStart::Fetch => web::fetch(&url, &worker_cancel)?,
                                WebStart::Import(path) => {
                                    Capture::Page(web::import_html(&path, &url)?)
                                }
                                WebStart::Refine => {
                                    let id = document.as_deref().ok_or_else(|| {
                                        anyhow::anyhow!("Text note unavailable")
                                    })?;
                                    let Some(doc) = web::refine(
                                        id,
                                        &url,
                                        engine.as_deref(),
                                        settings,
                                    )? else {
                                        return Ok(None);
                                    };
                                    if worker_cancel.load(Ordering::Relaxed) {
                                        return Ok(None);
                                    }
                                    let mut store =
                                        getnotic_document_core::store::Store::open()?;
                                    store.save(id, &doc)?;
                                    return Ok(Some((id.to_owned(), doc.title.text)));
                                }
                            };
                            if worker_cancel.load(Ordering::Relaxed) {
                                return Ok(None);
                            }
                            match capture {
                                Capture::Page(doc) => {
                                    web::save(doc, &url, &worker_cancel).map(Some)
                                }
                                Capture::NeedsBrowser => anyhow::bail!(tr(
                                    "Desktop capture could not access the page or find its main content."
                                )),
                            }
                        })();
                        if let Err(error) = &result {
                            download::download_event(format_args!(
                                "event=web_task_failed error_code={}",
                                web_failure_code(error)
                            ));
                        }
                        result
                    })
                })
                .await;
            let _ = page.update(cx, |this, cx| {
                let notice = if refine
                    && !matches!(result, Ok(Some(_)))
                    && !cancel.load(Ordering::Relaxed)
                {
                    Some(tr(if result.is_err() {
                        "Local filtering failed. The original note was kept."
                    } else {
                        "No reliable improvement. The original note was kept."
                    }))
                } else {
                    None
                };
                let owns_run = this
                    .queue
                    .active
                    .as_ref()
                    .is_some_and(|active| active.id == id && active.run_id == run_id);
                if !owns_run {
                    return;
                }
                this.queue.active = None;
                if let Some(task) = this.queue.task_mut(id) {
                    task.updated_at = Utc::now();
                    task.status = match result {
                        Ok(Some((document, title))) => {
                            task.document = Some(document);
                            task.title = Some(title);
                            Status::Completed
                        }
                        _ if cancel.load(Ordering::Relaxed) && !refine => Status::Cancelled,
                        Err(error) if !refine => Status::Failed(
                            error.downcast_ref::<Failure>().copied(),
                            error.to_string(),
                        ),
                        _ => Status::Completed,
                    };
                }
                this.save_history();
                this.data.update(cx, |data, cx| {
                    data.mark_library_changed(cx);
                    if let Some(notice) = notice {
                        data.show_message(notice, cx);
                    }
                });
                this.advance(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_web_html(&self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Import browser HTML").into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            if let Ok(Ok(Some(paths))) = picker.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = page.update_in(cx, |this, _, cx| {
                    this.start_web(id, WebStart::Import(path), cx)
                });
            }
        })
        .detach();
    }

    fn remove_site_cookies(&self, id: usize, cx: &mut Context<Self>) {
        let Some(task) = self.queue.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let url = task.url.clone();
        cx.spawn(async move |page, cx| {
            let result = cx
                .background_spawn(async move { download::site_cookies::remove(&url) })
                .await;
            let _ = page.update(cx, |this, cx| {
                if let Err(error) = result {
                    this.data
                        .update(cx, |data, cx| data.show_message(error.to_string(), cx));
                } else {
                    if let Some(task) = this.queue.task_mut(id) {
                        task.cookie = None;
                    }
                    this.save_history();
                    this.data.update(cx, |data, cx| {
                        data.show_message(tr("Site cookies removed."), cx)
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_web_markdown(
        &self,
        document: String,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = getnotic_core::ids::slugify(&title.chars().take(48).collect::<String>());
        let picker = cx.prompt_for_new_path(
            &super::meetings::directories_home(),
            Some(&format!("{file}.md")),
        );
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(path))) = picker.await else {
                return;
            };
            let result = cx
                .background_spawn(async move {
                    use getnotic_document_core::store::Store;
                    let doc = Store::open()?.load(&document)?;
                    super::documents::write_markdown_export(&doc, &Store::root_dir(), &path, false)
                })
                .await;
            let _ = page.update_in(cx, |this, _, cx| {
                this.data.update(cx, |data, cx| match result {
                    Ok(0) => data.show_message(tr("Markdown exported"), cx),
                    Ok(missing) => data.show_error(
                        format(
                            "Exported with {0} missing assets.",
                            &[("0", missing.to_string())],
                        ),
                        cx,
                    ),
                    Err(error) => data.show_error(
                        format(
                            "Could not export Markdown: {0}",
                            &[("0", error.to_string())],
                        ),
                        cx,
                    ),
                })
            });
        })
        .detach();
    }

    fn start(&mut self, id: usize, start: Start, cx: &mut Context<Self>) {
        if self
            .queue
            .tasks
            .iter()
            .any(|task| task.id == id && task.web)
        {
            self.start_web(id, WebStart::Fetch, cx);
            return;
        }
        let on_downloads_page = self.data.read(cx).section == Section::Downloads;
        if self.queue.active.is_some()
            || ((start.allow_cookies
                || start.reuse_cookie
                || start.choose_video
                || start.install.is_some())
                && !on_downloads_page)
        {
            return;
        }
        let Some(task) = self.queue.task_mut(id) else {
            return;
        };
        let cookie = if start.reuse_cookie {
            task.cookie.clone()
        } else {
            None
        };
        let url = task.url.clone();
        let translation_target = task.translation_target.clone();
        let saved = task.saved.clone();
        let staged_audio = task.staged_audio;
        let title = task.title().to_owned();
        let video = task.video.clone().filter(|_| !task.video_saved);
        let picking = start.choose_video;
        let is_video = picking || video.is_some();
        let receiver = picking.then(|| {
            let folder = super::meetings::directories_home();
            let title = saved.as_ref().map_or("video", |m| m.title.as_str());
            let filename = getnotic_core::ids::slugify(&title.chars().take(48).collect::<String>());
            cx.prompt_for_new_path(&folder, Some(&format!("{filename}.mp4")))
        });
        let initial = if is_video {
            Progress::Video
        } else {
            Progress::Reading
        };
        let previous = std::mem::replace(&mut task.status, Status::Working(initial.label(), None));
        let cancel = Arc::new(AtomicBool::new(false));
        let run_id = uuid::Uuid::new_v4();
        let browser_fallback = Arc::new(Mutex::new(
            if on_downloads_page && task.allow_browser_fallback {
                BrowserFallback::Allowed
            } else {
                BrowserFallback::Disabled
            },
        ));
        self.queue.active = Some(Active {
            id,
            run_id,
            page_only: cookie.is_some() || start.allow_cookies || picking,
            cancel: cancel.clone(),
            browser_fallback: browser_fallback.clone(),
        });
        let library = self.data.read(cx).library.clone();
        let settings = self.data.read(cx).settings.clone();
        let language = if matches!(settings.transcription_language.as_str(), "auto" | "") {
            getnotic_i18n::current().code.to_string()
        } else {
            settings.transcription_language.clone()
        };
        cx.spawn(async move |this, cx| {
            let video = if let Some(receiver) = receiver {
                match receiver.await {
                    Ok(Ok(Some(path))) if !cancel.load(Ordering::Relaxed) => Some(path),
                    _ => {
                        let _ = this.update(cx, |this, cx| {
                            let owns_run = this.queue.active.as_ref().is_some_and(|active| {
                                active.id == id && active.run_id == run_id
                            });
                            if !owns_run {
                                return;
                            }
                            if let Some(task) = this.queue.task_mut(id) {
                                task.status = previous;
                            }
                            this.queue.active = None;
                            this.advance(cx);
                            cx.notify();
                        });
                        return;
                    }
                }
            } else {
                video
            };
            let (tx, rx) = async_channel::unbounded();
            let updates = cx.spawn({
                let this = this.clone();
                async move |cx| {
                    while let Ok(progress) = rx.recv().await {
                        let _ = this.update(cx, |this, cx| {
                            this.progress(id, run_id, progress, cx)
                        });
                    }
                }
            });
            let destination = video.clone();
            let token = cancel.clone();
            let (result, cookie, installed) = cx
                .background_spawn(async move {
                    download::with_download_run(run_id, || {
                        let started = std::time::Instant::now();
                        download::download_event(format_args!(
                            "event=run_start task_id={id} video_export={is_video} reuse_local_note={} install={:?} explicit_browser_sign_in={} reuse_browser_profile={}",
                            saved.is_some(), start.install, start.allow_cookies, cookie.is_some(),
                        ));
                        let mut request = Request {
                            url,
                            cookie,
                            language,
                        };
                        let mut installed = None;
                        let result = (|| {
                            let mut previous_stage = None;
                            let mut progress = |p| {
                                let stage = match &p {
                                    Progress::Installing(..) => Some("install_tool"),
                                    Progress::Reading => Some("metadata"),
                                    Progress::Subtitles => Some("subtitles"),
                                    Progress::Audio => Some("audio"),
                                    Progress::Transcribing => Some("transcription"),
                                    Progress::Saving => Some("save_note"),
                                    Progress::Video => Some("video"),
                                    Progress::MediaProcessing => Some("media_processing"),
                                    Progress::Saved(_) => Some("note_saved"),
                                    Progress::Title(_) | Progress::MediaPercent(_) | Progress::StagedAudio(_) => None,
                                };
                                if let Some(stage) = stage && previous_stage != Some(stage) {
                                    download::download_event(format_args!("event=stage stage={stage}"));
                                    previous_stage = Some(stage);
                                }
                                let _ = tx.send_blocking(p);
                            };
                            if let Some(tool) = start.install {
                                download::install_tool(library.paths(), tool, &token, &mut progress)?;
                                installed = Some(tool);
                                progress(initial);
                            }
                            if token.load(Ordering::Relaxed) {
                                return Err(Failure::Cancelled.into());
                            }
                            if start.allow_cookies && request.cookie.is_none() {
                                request.cookie = Some(browser_cookie_argument()?);
                            }
                            if let Some(destination) = destination {
                                acquire_with_browser_fallback(
                                    &mut request,
                                    &browser_fallback,
                                    &token,
                                    browser_cookie_argument,
                                    |request| {
                                        download::save_video(
                                            library.paths(),
                                            request,
                                            &destination,
                                            &token,
                                            &mut progress,
                                        )
                                    },
                                )?;
                            } else {
                                let source = if let Some(meeting) = saved {
                                    download::Downloaded::Note(meeting)
                                } else if let Some(id) = staged_audio.filter(|id| download::staged_audio_path(library.paths(), *id).is_file()) {
                                    download::Downloaded::Audio { id, title }
                                } else {
                                    acquire_with_browser_fallback(
                                        &mut request,
                                        &browser_fallback,
                                        &token,
                                        browser_cookie_argument,
                                        |request| {
                                            download::download(&library, request, &token, &mut progress)
                                        },
                                    )?
                                };
                                let meeting = match source {
                                    download::Downloaded::Note(meeting) => meeting,
                                    download::Downloaded::Audio { id, title } => download::transcribe_staged(
                                        &library, id, &title, &settings, &token, &mut progress,
                                    )?,
                                };
                                download::transcribe(
                                    &library,
                                    &meeting,
                                    &settings,
                                    translation_target.as_deref(),
                                    &token,
                                    &mut progress,
                                )?;
                            }
                            anyhow::Ok(())
                        })();
                        let failure = result.as_ref().err();
                        download::download_event(format_args!(
                            "event=run_finish task_id={id} elapsed_ms={} ok={} cancelled={} failure={:?} io={:?}",
                            started.elapsed().as_millis(), result.is_ok(), token.load(Ordering::Relaxed),
                            failure.and_then(|err| err.downcast_ref::<Failure>()),
                            failure.and_then(|err| err.downcast_ref::<std::io::Error>()).map(std::io::Error::kind),
                        ));
                        (result, request.cookie, installed)
                    })
                })
                .await;
            updates.await;
            let _ = this.update(cx, |this, cx| {
                let owns_run = this.queue.active.as_ref().is_some_and(|active| {
                    active.id == id && active.run_id == run_id
                });
                if !owns_run {
                    return;
                }
                let still_on_page = this.data.read(cx).section == Section::Downloads;
                let cancelled = cancel.load(Ordering::Relaxed);
                let mut completed_note = None;
                if let Some(task) = this.queue.task_mut(id) {
                    if !cancelled && still_on_page && cookie.is_some() {
                        task.cookie = cookie;
                    }
                    task.video = video;
                    task.video_saved = is_video && result.is_ok();
                    task.updated_at = Utc::now();
                    task.status = match result {
                        Ok(()) => {
                            if !is_video {
                                completed_note = task.saved.as_ref().map(|meeting| meeting.id);
                            }
                            Status::Completed
                        }
                        Err(error)
                            if cancelled
                                || error.downcast_ref::<Failure>() == Some(&Failure::Cancelled) =>
                        {
                            Status::Cancelled
                        }
                        Err(error) => {
                            let kind = error.downcast_ref::<Failure>().copied().or_else(|| {
                                start
                                    .install
                                    .filter(|_| installed.is_none())
                                    .map(tool_failure)
                            });
                            download::download_event(format_args!(
                                "event=task_failed error_code={}",
                                kind.map_or("unknown", Failure::code)
                            ));
                            Status::Failed(kind, tr(&error.to_string()).to_owned())
                        }
                    };
                }
                this.queue.active = None;
                if let Some(tool) = installed {
                    this.queue.tool_installed(id, tool);
                }
                this.save_history();
                if let Some(meeting_id) = completed_note {
                    this.data.update(cx, |data, cx| {
                        data.request(AppEvent::ResumeProcessing(meeting_id), cx);
                        data.reload(cx);
                    });
                }
                this.advance(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn progress(
        &mut self,
        id: usize,
        run_id: uuid::Uuid,
        progress: Progress,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self
            .queue
            .active
            .as_ref()
            .filter(|active| active.id == id && active.run_id == run_id)
        else {
            return;
        };
        let cancelled = active.cancel.load(Ordering::Relaxed);
        let Some(task) = self.queue.task_mut(id) else {
            return;
        };
        match progress {
            Progress::StagedAudio(id) => {
                task.staged_audio = Some(id);
                self.save_history();
            }
            Progress::Saved(meeting) => {
                task.saved = Some(meeting);
                task.staged_audio = None;
                self.save_history();
                self.data.update(cx, |data, cx| data.reload(cx));
            }
            Progress::Title(title) => task.title = Some(title),
            progress if !cancelled => {
                let percent = match progress {
                    Progress::MediaPercent(percent) => Some(percent),
                    Progress::Installing(_, done, total) => {
                        Some((done.saturating_mul(100) / total.max(1)).min(100) as u8)
                    }
                    _ => None,
                };
                task.status = Status::Working(progress.label(), percent);
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_details(&self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let (body, retry) = page
                .update(cx, |this, cx| {
                    this.queue
                        .tasks
                        .iter()
                        .find(|task| task.id == id)
                        .map(|task| this.details(task, cx))
                })
                .ok()
                .flatten()
                .map_or((None, None), |(body, retry)| (Some(body), retry));
            dialog
                .w(px(500.))
                .centered()
                .title(
                    div()
                        .text_size(ty::COLUMN_TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Download details")),
                )
                .children(body)
                .footer(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .justify_end()
                        .child(
                            Button::new("download-details-close")
                                .outline()
                                .label(tr("Close"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .children(retry),
                )
        });
    }

    fn details(
        &self,
        task: &DownloadTask,
        cx: &mut Context<Self>,
    ) -> (gpui_kit::Div, Option<Button>) {
        let lb = cx.lb().clone();
        let id = task.id;
        let idle = self.queue.active.is_none();
        let (failure, message) = match &task.status {
            Status::Failed(kind, message) => (*kind, Some(message.clone())),
            _ => (None, None),
        };
        let can_retry = matches!(
            task.status,
            Status::Failed(..) | Status::Interrupted | Status::Cancelled | Status::NeedsBrowser
        );
        let needs_auth = matches!(
            failure,
            Some(Failure::Authentication | Failure::BrowserAccessDenied)
        ) && task.cookie.is_none();
        let tool = match failure {
            Some(Failure::MissingDownloader) => Some(Tool::YtDlp),
            Some(Failure::MissingFfmpeg) => Some(Tool::Ffmpeg),
            Some(Failure::MissingJavascript) => Some(Tool::Deno),
            _ => None,
        };
        let install = tool.filter(|tool| tool.download_bytes() > 0);
        let data = self.data.read(cx);
        let missing: Vec<_> = if failure == Some(Failure::MissingModel) {
            getnotic_engine::missing_model_downloads(
                &download::transcription_models(&data.settings),
                |id| data.models.installed.iter().any(|item| item == id),
            )
        } else {
            Vec::new()
        };
        let downloading = missing.iter().any(|id| {
            data.downloads
                .get(id)
                .is_some_and(|job| job.error.is_none())
        });
        let model_download_failed = missing.iter().any(|id| {
            data.downloads
                .get(id)
                .is_some_and(|job| job.error.is_some())
        });
        let has_missing_models = !missing.is_empty();
        let retry = Start {
            allow_cookies: needs_auth,
            install,
            reuse_cookie: task.cookie.is_some(),
            ..Start::default()
        };
        let explicit = retry.allow_cookies || retry.install.is_some() || retry.reuse_cookie;
        let retry_button = (can_retry && !has_missing_models).then(|| {
            Button::new(("download-retry", id))
                .primary()
                .disabled(explicit && !idle)
                .label(tr(if install.is_some() {
                    "Install and continue"
                } else if !needs_auth
                    && task.video.is_none()
                    && (task.saved.is_some() || task.staged_audio.is_some())
                {
                    "Retry local transcription"
                } else {
                    "Retry"
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.close_dialog(cx);
                    if explicit {
                        this.start(id, retry, cx);
                    } else {
                        this.queue.retry(id);
                        this.advance(cx);
                        cx.notify();
                    }
                }))
        });
        let progress = if let Status::Working(_, percent) = task.status {
            percent
        } else {
            None
        };
        let body = v_flex().gap(px(8.)).text_size(ty::SECONDARY)
            .child(div().font_weight(FontWeight::MEDIUM).child(ui::text::paragraph(task.title().to_owned())))
            .child(div().text_color(lb.supporting).child(ui::text::paragraph(task.url.clone())))
            .child(div().child(task.status_label().to_owned()))
            .when(task.web && matches!(task.status, Status::NeedsBrowser | Status::Failed(..) | Status::Interrupted), |body| {
                let url = task.url.clone();
                body.child(h_flex().gap(px(6.)).flex_wrap()
                    .child(Button::new(("open-browser-web", id)).outline().label(tr("Open in default browser"))
                        .on_click(move |_, _, cx| cx.open_url(&url)))
                    .child(Button::new(("import-browser-web", id)).outline().label(tr("Import browser HTML"))
                        .disabled(!idle)
                        .on_click(cx.listener(move |this, _, window, cx| this.pick_web_html(id, window, cx)))))
            })
            .when_some(progress, |body, percent| body.child(
                div().w_full().h(px(4.)).rounded_full().bg(lb.group_fill)
                    .child(div().h_full().w(relative(f32::from(percent) / 100.)).rounded_full().bg(lb.accent_fill)),
            ))
            .when_some(task.translation_target.as_deref(), |body, target| body.child(
                div().text_color(lb.supporting).child(format!("{}: {}", tr("Translation language"), download_language_label(target))),
            ))
            .when_some(message, |body, message| body.child(div().text_color(lb.attention_text).child(ui::text::paragraph(message))))
                .when_some(install, |details, tool| details.child(div().text_color(lb.supporting).child(format(
                    "Install {tool} in GetNotic ({size} MB).",
                    &[("tool", tool.label().into()), ("size", tool.download_bytes().div_ceil(1_000_000).to_string())],
                ))))
                .when(needs_auth, |details| details.child(div().text_color(lb.supporting)
                    .child(ui::text::paragraph(tr("Retry uses your browser sign-in for this link only, until you leave the downloads page.")))))
                .when(model_download_failed, |details| details.child(div().text_color(lb.attention_text).child(tr("Download failed"))))
                .child(h_flex().gap(px(6.)).flex_wrap()
                .when_some(tool.filter(|_| install.is_none()), |actions, tool| actions.child(
                    Button::new(("download-tool-help", id)).outline().small().label(tr("Installation instructions"))
                        .on_click(move |_, _, cx| cx.open_url(match tool {
                            Tool::YtDlp => "https://github.com/yt-dlp/yt-dlp/wiki/Installation",
                            Tool::Ffmpeg => "https://ffmpeg.org/download.html",
                            Tool::Deno => "https://docs.deno.com/runtime/getting_started/installation/",
                        }))))
                .when(has_missing_models, |actions| actions
                    .child(Button::new(("download-models", id)).outline().small().disabled(downloading)
                        .label(tr(if downloading { "Downloading…" } else { "Download local transcription models" }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.data.update(cx, |data, cx| {
                                for id in &missing {
                                    data.request(
                                        AppEvent::DownloadResource(
                                            getnotic_engine::ResourceId::Model(id.clone()),
                                        ),
                                        cx,
                                    );
                                }
                            });
                        })))
                    .child(Button::new(("download-model-settings", id)).outline().small().label(tr("Open model settings"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.close_dialog(cx);
                            this.data.update(cx, |data, cx| data.open_settings(SettingsCategory::Models, cx));
                        })))));
        (body, retry_button)
    }

    fn row(&self, task: &DownloadTask, divider: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = task.id;
        let pending = task.status.pending();
        let idle = self.queue.active.is_none();
        let cancelling = self
            .queue
            .active
            .as_ref()
            .is_some_and(|run| run.id == id && run.cancel.load(Ordering::Relaxed));
        let meeting = task.saved.as_ref().map(|note| note.id).filter(|_| !pending);
        let document = task.document.clone().filter(|_| !pending);
        let row_document = document.clone();
        let title = task.title().to_owned();
        let can_export =
            !task.web && (matches!(task.status, Status::Completed) || task.video.is_some());
        let menu_page = cx.entity().downgrade();
        let url = task.url.clone();
        let site_cookie_actions = download::site_cookies::supports(&url);
        let actions =
            list_table::more_actions_button(("download-more", id), move |mut menu, _, _| {
                let page = menu_page.clone();
                let url = url.clone();
                menu = menu
                    .item(PopupMenuItem::new(tr("Download details")).on_click(
                        move |_, window, cx| {
                            let _ = page.update(cx, |this, cx| this.open_details(id, window, cx));
                        },
                    ))
                    .item(
                        PopupMenuItem::new(tr("Copy link")).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                        }),
                    );
                if site_cookie_actions {
                    let page = menu_page.clone();
                    menu = menu.item(
                        PopupMenuItem::new(tr("Remove site cookies"))
                            .disabled(!idle)
                            .on_click(move |_, _, cx| {
                                let _ =
                                    page.update(cx, |this, cx| this.remove_site_cookies(id, cx));
                            }),
                    );
                }
                if let Some(meeting) = meeting {
                    let page = menu_page.clone();
                    menu = menu.item(PopupMenuItem::new(tr("Open note")).on_click(
                        move |_, _, cx| {
                            let _ = page.update(cx, |this, cx| this.open_note(meeting, cx));
                        },
                    ));
                }
                if let Some(document) = document.clone() {
                    let open_page = menu_page.clone();
                    let export_page = menu_page.clone();
                    let refine_page = menu_page.clone();
                    let open_id = document.clone();
                    let title = title.clone();
                    menu = menu
                        .item(
                            PopupMenuItem::new(tr("Open text note")).on_click(move |_, _, cx| {
                                let _ = open_page.update(cx, |this, cx| {
                                    this.data.update(cx, |data, cx| {
                                        data.open_document(open_id.clone(), cx)
                                    })
                                });
                            }),
                        )
                        .item(PopupMenuItem::new(tr("Export Markdown")).on_click(
                            move |_, window, cx| {
                                let _ = export_page.update(cx, |this, cx| {
                                    this.export_web_markdown(document.clone(), &title, window, cx)
                                });
                            },
                        ))
                        .item(
                            PopupMenuItem::new(tr("Organize Markdown"))
                                .disabled(!idle)
                                .on_click(move |_, _, cx| {
                                    let _ = refine_page.update(cx, |this, cx| {
                                        this.start_web(id, WebStart::Refine, cx)
                                    });
                                }),
                        );
                }
                if pending {
                    let page = menu_page.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(tr("Cancel"))
                            .disabled(cancelling)
                            .on_click(move |_, _, cx| {
                                let _ = page.update(cx, |this, cx| {
                                    this.queue.cancel(id);
                                    this.save_history();
                                    this.advance(cx);
                                    cx.notify();
                                });
                            }),
                    );
                } else {
                    if can_export {
                        let page = menu_page.clone();
                        menu = menu.item(
                            PopupMenuItem::new(tr("Save video…"))
                                .disabled(!idle)
                                .on_click(move |_, _, cx| {
                                    let _ = page.update(cx, |this, cx| {
                                        this.start(
                                            id,
                                            Start {
                                                choose_video: true,
                                                reuse_cookie: true,
                                                ..Start::default()
                                            },
                                            cx,
                                        )
                                    });
                                }),
                        );
                    }
                    let page = menu_page.clone();
                    menu =
                        menu.separator()
                            .item(PopupMenuItem::new(tr("Remove from list")).on_click(
                                move |_, _, cx| {
                                    let _ = page.update(cx, |this, cx| {
                                        this.remove_tasks(
                                            |task| task.id == id && !task.status.pending(),
                                            cx,
                                        );
                                    });
                                },
                            ));
                }
                menu
            });
        let date = task
            .updated_at
            .with_timezone(&Local)
            .format_localized("%m-%d %A, %H:%M", getnotic_i18n::date_locale())
            .to_string();
        let lb = cx.lb();
        let (icon, color) = match task.status {
            Status::Completed => (Ico::CircleCheck, lb.success_text),
            Status::Failed(..) => (Ico::CircleX, lb.recording_text),
            Status::Working(..) => (Ico::LoaderCircle, lb.accent_text),
            Status::Queued => (Ico::Clock, lb.supporting),
            Status::Interrupted | Status::NeedsBrowser => (Ico::CirclePause, lb.attention_text),
            Status::Cancelled => (Ico::CircleMinus, lb.supporting),
        };
        let status: SharedString = task.status_label().to_owned().into();
        let status_tooltip = status.clone();
        list_table::row(
            ("download-row", id),
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(
                    h_flex()
                        .id(("download-status", id))
                        .size(px(20.))
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .tooltip(move |window, cx| {
                            Tooltip::new(status_tooltip.clone()).build(window, cx)
                        })
                        .child(Icon::new(icon).size(px(16.)).text_color(color)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(task.title().to_owned()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.supporting)
                        .child(tr(if task.web {
                            "Web page"
                        } else {
                            "Audio and video"
                        })),
                ),
            list_table::time_label(date, cx.theme().mono_font_family.clone(), cx),
            actions,
            false,
            divider,
            true,
            cx,
        )
        .debug_selector(|| format!("download-row-{id}"))
        .aria_description(status)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(meeting) = meeting {
                this.open_note(meeting, cx);
            } else if let Some(document) = &row_document {
                this.data
                    .update(cx, |data, cx| data.open_document(document.clone(), cx));
            } else {
                this.open_details(id, window, cx);
            }
        }))
        .into_any_element()
    }

    fn open_note(&self, meeting: uuid::Uuid, cx: &mut Context<Self>) {
        self.data.update(cx, |data, cx| {
            data.open_meeting(meeting, MeetingTab::Summary, None, cx)
        });
    }
}

fn download_language_label(code: &str) -> &'static str {
    match code {
        "" => tr("Do not translate"),
        "zh" => tr("Simplified Chinese"),
        _ => content_language_label(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use getnotic_core::{Library, LibraryPaths, Settings};

    #[gpui::test]
    fn downloads_fill_the_pane(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let mut downloads = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .add_window(|window, cx| {
                gpui_kit::init(cx);
                crate::theme::apply(false, None, cx);
                let data = cx.new(|_| AppData::new(library, Settings::default()));
                let page = cx.new(|cx| LinkDownload::new(data, window, cx));
                downloads = Some(page.clone());
                gpui_kit::component::Root::new(page, window, cx)
            })
            .into();
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        list_table::assert_fills_pane(&mut view);
        assert!(view.debug_bounds("history-footer").is_none());
        let downloads = downloads.unwrap();
        view.update(|_, cx| {
            downloads.update(cx, |page, cx| {
                for i in 0..11 {
                    page.queue
                        .add(&format!("https://example.test/media/{i}"), "", false);
                }
                page.queue.tasks[0].status = Status::Completed;
                cx.notify();
            })
        });
        list_table::assert_fills_pane(&mut view);
        assert!(view.debug_bounds("download-row-10").is_some());
        assert!(view.debug_bounds("download-row-0").is_none());
        list_table::click_control(&mut view, "history-next");
        assert!(view.debug_bounds("download-row-0").is_some());
        assert!(view.debug_bounds("download-row-1").is_none());
        list_table::click_control(&mut view, "download-clear-finished");
        assert!(view.debug_bounds("download-row-1").is_some());
        assert!(view.debug_bounds("download-clear-finished").is_none());
        view.update(|_, cx| {
            let page = downloads.read(cx);
            assert_eq!(page.list_page, 1);
            assert_eq!(page.queue.tasks.len(), 10);
            assert_eq!(page.queue.next(), Some(1));
        });
    }

    #[test]
    fn web_failure_logs_use_codes_not_error_text() {
        let private_detail = anyhow::anyhow!("https://example.test/?token=secret");
        assert_eq!(web_failure_code(&private_detail), "web_capture_failed");

        let cookies_rejected = anyhow::Error::new(Failure::SiteCookiesRejected);
        assert_eq!(web_failure_code(&cookies_rejected), "site_cookies_rejected");
        assert!(!web_failure_code(&private_detail).contains("secret"));
    }

    #[gpui::test]
    fn browser_links_retry_web_task_and_keep_media_separate(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let data = cx.update(|cx| cx.new(|_| AppData::new(library, Settings::default())));
        cx.add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| LinkDownload::new(data, window, cx));
                page.update(cx, |this, cx| {
                    let url = "https://example.test/article";
                    this.queue.active = Some(Active {
                        id: usize::MAX,
                        run_id: uuid::Uuid::new_v4(),
                        page_only: false,
                        cancel: Default::default(),
                        browser_fallback: Default::default(),
                    });
                    let link = || browser_bridge::Capture::WebLink {
                        url: url.into(),
                        cookies: None,
                    };
                    assert!(this.queue.tasks.is_empty());
                    assert_eq!(this.accept_browser_capture(link(), cx), 202);
                    let toast = this.data.read(cx).toast.as_ref().unwrap();
                    assert_eq!(
                        toast.message.as_ref(),
                        tr("Browser link added to Web Notes")
                    );
                    assert!(!toast.is_error);
                    assert_eq!(this.queue.next_id, 1);
                    assert!(matches!(this.queue.tasks[0].status, Status::Queued));
                    this.data.update(cx, |data, cx| data.dismiss_toast(cx));
                    assert_eq!(this.accept_browser_capture(link(), cx), 409);
                    assert!(this.data.read(cx).toast.is_none());
                    this.queue.task_mut(0).unwrap().status = Status::NeedsBrowser;
                    assert_eq!(this.accept_browser_capture(link(), cx), 202);
                    assert_eq!(this.queue.tasks.len(), 1);
                    assert!(matches!(this.queue.tasks[0].status, Status::Queued));
                    this.data.update(cx, |data, cx| data.dismiss_toast(cx));
                    assert_eq!(
                        this.accept_browser_capture(
                            browser_bridge::Capture::Media {
                                url: url.into(),
                                cookies: None,
                            },
                            cx
                        ),
                        202
                    );
                    assert!(this.data.read(cx).toast.is_some());
                    assert_eq!(
                        this.data.read(cx).toast.as_ref().unwrap().message.as_ref(),
                        tr("Browser media added to Downloads")
                    );
                    assert!(!this.queue.tasks[1].web);
                    assert!(!this.queue.tasks[1].allow_browser_fallback);
                    assert!(this.queue.tasks[1].cookie.is_none());
                    this.queue.cancel(0);
                    this.advance(cx);
                    let original = this.queue.task_mut(0).unwrap();
                    original.status = Status::Completed;
                    original.document = Some("original-note".into());
                    assert_eq!(this.accept_browser_capture(link(), cx), 202);
                    assert_eq!(
                        this.queue.tasks[0].document.as_deref(),
                        Some("original-note")
                    );
                    assert!(this.queue.tasks[2].document.is_none());
                });
            })
            .unwrap();
    }

    #[test]
    fn browser_fallback_runs_once_only_for_authorized_auth_failures() {
        for (allowed, cancelled, first_error, expected_attempts) in [
            (true, false, None, 1),
            (true, false, Some(Failure::Download), 1),
            (false, false, Some(Failure::Authentication), 1),
            (true, true, Some(Failure::Authentication), 1),
            (true, false, Some(Failure::Authentication), 2),
        ] {
            let mut request = Request {
                url: "https://example.test/a".into(),
                cookie: None,
                language: "en".into(),
            };
            let fallback = Mutex::new(if allowed {
                BrowserFallback::Allowed
            } else {
                BrowserFallback::Disabled
            });
            let cancel = AtomicBool::new(cancelled);
            let mut attempts = 0;
            let result = acquire_with_browser_fallback(
                &mut request,
                &fallback,
                &cancel,
                || {
                    assert_eq!(expected_attempts, 2);
                    Ok("chrome:Fixture".into())
                },
                |request| {
                    attempts += 1;
                    assert_eq!(
                        request.cookie.as_deref(),
                        (attempts == 2).then_some("chrome:Fixture")
                    );
                    first_error.map_or(Ok(()), |failure| Err(failure.into()))
                },
            );
            assert_eq!(attempts, expected_attempts);
            let failure = result
                .err()
                .and_then(|error| error.downcast::<Failure>().ok());
            if expected_attempts == 2 {
                assert_eq!(failure, Some(Failure::BrowserAccessDenied));
            } else {
                assert_eq!(failure, first_error);
            }
        }
    }

    #[gpui::test]
    fn stale_progress_cannot_overwrite_a_new_run(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let data = cx.update(|cx| cx.new(|_| AppData::new(library, Settings::default())));
        cx.add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| LinkDownload::new(data, window, cx));
                page.update(cx, |page, cx| {
                    page.queue.add("https://example.test/media", "", false);
                    page.queue.tasks[0].status = Status::Completed;
                    let current_run = uuid::Uuid::new_v4();
                    page.queue.active = Some(Active {
                        id: 0,
                        run_id: current_run,
                        page_only: false,
                        cancel: Default::default(),
                        browser_fallback: Default::default(),
                    });

                    page.progress(0, uuid::Uuid::new_v4(), Progress::Transcribing, cx);
                    assert!(matches!(page.queue.tasks[0].status, Status::Completed));

                    page.progress(0, current_run, Progress::Transcribing, cx);
                    assert!(matches!(page.queue.tasks[0].status, Status::Working(..)));
                });
            })
            .unwrap();
    }

    #[gpui::test]
    fn returning_from_downloaded_note_opens_downloads_list(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let data = cx.update(|cx| cx.new(|_| AppData::new(library, Settings::default())));
        cx.add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
                let page = cx.new(|cx| LinkDownload::new(data.clone(), window, cx));
                let meeting = uuid::Uuid::new_v4();
                page.update(cx, |page, cx| page.open_note(meeting, cx));
                assert_eq!(data.read(cx).section, Section::Meetings);
                assert_eq!(
                    data.read(cx).meeting_focus.as_ref().unwrap().meeting_id,
                    meeting
                );

                data.update(cx, |data, cx| data.return_from_meeting(cx));
                assert_eq!(data.read(cx).section, Section::Downloads);
                assert!(data.read(cx).meeting_focus.is_none());

                data.update(cx, |data, cx| {
                    data.navigate(Section::Ask, cx);
                    data.open_meeting_from_ask(meeting, MeetingTab::Summary, None, cx);
                    data.navigate(Section::LiveTranscription, cx);
                    data.go_back(Section::Meetings, cx);
                    assert_eq!(data.meeting_focus.as_ref().unwrap().meeting_id, meeting);
                    data.return_from_meeting(cx);
                });
                assert_eq!(data.read(cx).section, Section::Ask);
            })
            .unwrap();
    }

    #[gpui::test]
    fn viewing_failed_download_details_does_not_retry(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::theme::LbTheme(crate::theme::Palette::light()));
        });
        let mut page_result = None;
        let window: gpui_kit::AnyWindowHandle = cx
            .add_window(|window, cx| {
                let data = cx.new(|_| AppData::new(library, Settings::default()));
                data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
                let page = cx.new(|cx| LinkDownload::new(data, window, cx));
                page_result = Some(page.clone());
                gpui_kit::component::Root::new(page, window, cx)
            })
            .into();
        let page = page_result.unwrap();
        window
            .update(cx, |_, window, cx| {
                page.update(cx, |this, cx| {
                    this.queue.add(
                        "https://example.test/a\nhttps://example.test/b",
                        "zh",
                        false,
                    );
                    this.queue.tasks[0].status =
                        Status::Failed(Some(Failure::Authentication), "Sign in required".into());
                    this.queue.tasks[1].status = Status::Completed;
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                page.update(cx, |this, cx| this.open_details(0, window, cx));
                window.draw(cx).clear(cx);
                assert!(window.has_active_dialog(cx));
                let view = page.read(cx);
                assert!(view.queue.active.is_none());
                assert!(view.queue.tasks[0].cookie.is_none());
                assert!(matches!(view.queue.tasks[0].status, Status::Failed(..)));
            })
            .unwrap();
    }

    #[gpui::test]
    fn download_tabs_show_labels_and_highlight_the_current_mode(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let mut page = None;
        let window = cx.add_window(|window, cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            let downloads = cx.new(|cx| LinkDownload::new(data, window, cx));
            page = Some(downloads.clone());
            gpui_kit::component::Root::new(downloads, window, cx)
        });
        let page = page.unwrap();
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        view.update(|window, cx| page.update(cx, |page, cx| page.open_add_dialog(window, cx)));
        for dark in [false, true] {
            view.update(|window, cx| crate::theme::apply(dark, Some(window), cx));
            for (step, web) in [false, true, false].into_iter().enumerate() {
                view.run_until_parked();
                view.update(|window, cx| window.draw(cx).clear(cx));
                let media = view.debug_bounds("download-media-tab").unwrap();
                let capture = view.debug_bounds("download-web-tab").unwrap();
                assert!(
                    media.size.width > px(48.) && capture.size.width > px(48.),
                    "{media:?} {capture:?}"
                );
                let (active, idle) = if web {
                    (capture, media)
                } else {
                    (media, capture)
                };
                view.update(|window, cx| {
                    assert_eq!(page.read(cx).web_tab, web);
                    let scale = window.scale_factor();
                    assert!(window.painted_quads().iter().any(|q| {
                        q.background.as_solid() == Some(cx.lb().accent_fill)
                            && q.bounds.contains(&active.scale(scale).center())
                            && !q.bounds.contains(&idle.scale(scale).center())
                    }));
                });
                if step < 2 {
                    view.simulate_click(idle.center(), Default::default());
                }
            }
        }
    }

    #[gpui::test]
    fn add_dialog_only_queues_on_submit_and_preserves_invalid_lines(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::theme::LbTheme(crate::theme::Palette::light()));
        });
        let mut page_result = None;
        let window = cx.add_window(|window, cx| {
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
            let page = cx.new(|cx| LinkDownload::new(data, window, cx));
            page_result = Some(page.clone());
            gpui_kit::component::Root::new(page, window, cx)
        });
        let page = page_result.unwrap();
        window
            .update(cx, |_, window, cx| {
                page.update(cx, |page, cx| {
                    page.open_add_dialog(window, cx);
                    assert!(window.has_active_dialog(cx));
                    page.input
                        .update(cx, |input, cx| input.set_value("invalid", window, cx));
                    assert!(page.queue.tasks.is_empty());
                    window.close_dialog(cx);
                    assert!(page.queue.tasks.is_empty());

                    page.open_add_dialog(window, cx);
                    page.add(window, cx);
                    assert!(window.has_active_dialog(cx));
                    assert_eq!(page.invalid, 1);
                    assert!(page.queue.tasks.is_empty());

                    // Simulate an existing worker so the fixture does not contact a website.
                    page.queue.active = Some(Active {
                        id: usize::MAX,
                        run_id: uuid::Uuid::new_v4(),
                        page_only: false,
                        cancel: Default::default(),
                        browser_fallback: Default::default(),
                    });
                    page.input.update(cx, |input, cx| {
                        input.set_value("https://example.test/a\ninvalid", window, cx);
                    });
                    page.set_web_tab(true, window, cx);
                    assert_eq!(
                        page.input.read(cx).value().as_ref(),
                        "https://example.test/a\ninvalid"
                    );
                    page.set_web_tab(false, window, cx);
                    page.add(window, cx);
                    assert!(!window.has_active_dialog(cx));
                    assert_eq!(page.queue.tasks.len(), 1);
                    assert!(page.queue.tasks[0].allow_browser_fallback);
                    assert_eq!(
                        page.queue.tasks[0].translation_target.as_deref(),
                        Some("zh")
                    );
                    assert!(matches!(page.queue.tasks[0].status, Status::Queued));
                    assert_eq!(page.input.read(cx).value().as_ref(), "invalid");

                    page.open_add_dialog(window, cx);
                    assert!(!page.web_tab);
                    page.set_web_tab(true, window, cx);
                    page.input.update(cx, |input, cx| {
                        input.set_value("https://example.test/a", window, cx);
                    });
                    page.add(window, cx);
                    assert!(page.queue.tasks[1].web);
                    assert!(page.queue.tasks[1].translation_target.is_none());
                    assert!(!page.queue.tasks[1].allow_browser_fallback);
                });
            })
            .unwrap();
    }

    #[test]
    fn batch_keeps_valid_links_in_order_and_retries_go_to_the_end() {
        let mut queue = Queue::default();
        let (invalid, duplicates) = queue.add(
            "https://a.test\nhttps://a.test/\n bad address \nhttp://user:password@b.test\nhttps://b.test/other\nhttps://c.test\n",
            "ja",
            true,
        );
        assert_eq!(invalid, ["bad address", "http://user:password@b.test"]);
        assert_eq!(duplicates, 1);
        assert_eq!(queue.add("https://b.test/other", "", false).1, 1);
        assert_eq!(queue.tasks[1].translation_target.as_deref(), Some("ja"));
        assert_eq!(queue.next(), Some(0));

        queue.active = Some(Active {
            id: 0,
            run_id: uuid::Uuid::new_v4(),
            page_only: false,
            cancel: Default::default(),
            browser_fallback: Default::default(),
        });
        assert_eq!(queue.next(), None);
        queue.task_mut(0).unwrap().status =
            Status::Failed(Some(Failure::MissingModel), String::new());
        queue.active = None;
        assert_eq!(queue.next(), Some(1));

        queue.cancel(1);
        assert!(matches!(
            queue.task_mut(1).unwrap().status,
            Status::Cancelled
        ));
        queue.retry(0);
        assert_eq!(queue.next(), Some(2));
        queue.cancel(2);
        assert_eq!(queue.next(), Some(0));
    }

    #[test]
    fn installing_a_tool_releases_other_blocked_public_imports() {
        let mut queue = Queue::default();
        queue.add(
            "https://a.test\nhttps://b.test\nhttps://c.test\nhttps://d.test",
            "zh",
            true,
        );
        for id in [0, 1, 2] {
            queue.task_mut(id).unwrap().status =
                Status::Failed(Some(Failure::MissingFfmpeg), String::new());
        }
        queue.task_mut(2).unwrap().cookie = Some("fixture".into());
        queue.task_mut(3).unwrap().status =
            Status::Failed(Some(Failure::MissingModel), String::new());

        queue.tool_installed(0, Tool::Ffmpeg);
        assert_eq!(queue.next(), Some(1));
        queue.cancel(1);
        assert_eq!(queue.next(), None);
    }

    #[gpui::test]
    fn navigation_cancels_authorized_work_but_keeps_public_work_and_rows(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let data = cx.update(|cx| {
            gpui_kit::init(cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
            data
        });
        let window = cx.add_window(|_, _| gpui_kit::Empty);
        let page = window
            .update(cx, |_, window, cx| {
                cx.new(|cx| LinkDownload::new(data.clone(), window, cx))
            })
            .unwrap();
        let restricted = Arc::new(AtomicBool::new(false));
        cx.update(|cx| {
            page.update(cx, |page, _| {
                page.queue.add("https://a.test\nhttps://b.test", "zh", true);
                page.queue.task_mut(0).unwrap().cookie = Some("chrome:Fixture".into());
                assert!(page.queue.task_mut(1).unwrap().cookie.is_none());
                page.queue.active = Some(Active {
                    id: 0,
                    run_id: uuid::Uuid::new_v4(),
                    page_only: false,
                    cancel: restricted.clone(),
                    browser_fallback: Arc::new(Mutex::new(BrowserFallback::InUse)),
                });
            })
        });
        cx.update(|cx| data.update(cx, |data, cx| data.navigate(Section::Settings, cx)));
        assert!(restricted.load(Ordering::Relaxed));
        cx.update(|cx| {
            let page = page.read(cx);
            assert!(page.queue.tasks.iter().all(|task| task.cookie.is_none()));
            assert!(
                page.queue
                    .tasks
                    .iter()
                    .all(|task| !task.allow_browser_fallback)
            );
            assert_eq!(page.queue.tasks[0].url, "https://a.test/");
            assert!(matches!(page.queue.tasks[1].status, Status::Queued));
        });

        let public = Arc::new(AtomicBool::new(false));
        let pending_grant = Arc::new(Mutex::new(BrowserFallback::Allowed));
        cx.update(|cx| data.update(cx, |data, cx| data.navigate(Section::Downloads, cx)));
        cx.update(|cx| {
            page.update(cx, |page, _| {
                page.queue.active = Some(Active {
                    id: 1,
                    run_id: uuid::Uuid::new_v4(),
                    page_only: false,
                    cancel: public.clone(),
                    browser_fallback: pending_grant.clone(),
                });
            })
        });
        cx.update(|cx| data.update(cx, |data, cx| data.navigate(Section::Settings, cx)));
        assert!(!public.load(Ordering::Relaxed));
        assert!(*pending_grant.lock() == BrowserFallback::Disabled);
    }
}

fn tool_failure(tool: Tool) -> Failure {
    match tool {
        Tool::YtDlp => Failure::MissingDownloader,
        Tool::Ffmpeg => Failure::MissingFfmpeg,
        Tool::Deno => Failure::MissingJavascript,
    }
}

impl Drop for LinkDownload {
    fn drop(&mut self) {
        if let Some(active) = &self.queue.active {
            active.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl super::Page for LinkDownload {
    fn title(&self, _: &App) -> SharedString {
        tr("Web Notes").into()
    }

    fn toolbar(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(
            Button::new("download-add")
                .primary()
                .icon(Icon::new(Ico::Plus))
                .label(tr("Add downloads"))
                .on_click(cx.listener(|this, _, window, cx| this.open_add_dialog(window, cx)))
                .into_any_element(),
        )
    }
}

impl Render for LinkDownload {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let notice = || {
            div()
                .flex_none()
                .px(px(24.))
                .py(px(6.))
                .text_size(ty::SECONDARY)
        };
        let content = list_table::surface(cx)
            .when(self.history_error, |view| {
                view.child(notice().text_color(lb.attention_text).child(tr(
                    "Download history is unavailable. New changes may not be saved.",
                )))
            })
            .when(self.invalid > 0, |view| {
                view.child(notice().text_color(lb.attention_text).child(format(
                    "{count} invalid link(s) left in the input.",
                    &[("count", self.invalid.to_string())],
                )))
            })
            .when(self.duplicates > 0, |view| {
                view.child(notice().text_color(lb.supporting).child(format(
                    "{count} duplicate link(s) skipped.",
                    &[("count", self.duplicates.to_string())],
                )))
            });

        let mut tasks: Vec<_> = self.queue.tasks.iter().collect();
        let pagination = list_table::Pagination::new(&mut self.list_page, tasks.len());
        if tasks.is_empty() {
            return content.child(v_flex().flex_1().items_center().justify_center().child(
                ui::empty_state(Ico::Download, tr("No downloads yet."), "", cx),
            ));
        }
        // Preserve queue order; put the latest results first within each status group.
        tasks.sort_by_key(|task| match task.status {
            Status::Working(..) => (0, None),
            Status::Queued => (1, None),
            Status::Failed(..) | Status::Interrupted | Status::NeedsBrowser => {
                (2, Some(std::cmp::Reverse(task.updated_at)))
            }
            Status::Cancelled | Status::Completed => (3, Some(std::cmp::Reverse(task.updated_at))),
        });
        let has_finished = tasks.iter().any(|task| task.status.finished());
        let rows = tasks[pagination.range()]
            .iter()
            .enumerate()
            .map(|(ix, task)| self.row(task, ix > 0, cx))
            .collect();
        let clear = has_finished.then(|| {
            Button::new("download-clear-finished")
                .debug_selector(|| "download-clear-finished".into())
                .ghost()
                .small()
                .label(tr("Clear finished"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remove_tasks(|task| task.status.finished(), cx);
                }))
                .into_any_element()
        });
        content
            .child(list_table::header(cx))
            .child(pagination.rows("download-rows", rows, cx))
            .child(pagination.footer(clear, cx, |page, target, _| page.list_page = target))
    }
}
