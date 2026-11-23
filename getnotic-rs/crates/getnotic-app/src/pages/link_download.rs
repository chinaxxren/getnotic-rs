//! Queue and local history for subtitle-first imports and explicit video exports.
mod history;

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
    checkbox::Checkbox,
    input::{InputEvent, Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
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
    fn add(
        &mut self,
        input: &str,
        target: &str,
        allow_browser_fallback: bool,
    ) -> (Vec<String>, usize) {
        let mut seen: HashSet<_> = self.tasks.iter().map(|task| task.url.clone()).collect();
        let mut invalid = Vec::new();
        let mut duplicates = 0;
        for line in input.lines().map(str::trim).filter(|line| !line.is_empty()) {
            match download::validate_url(line) {
                Ok(url) if seen.insert(url.clone()) => {
                    self.tasks.push(DownloadTask {
                        id: self.next_id,
                        url,
                        translation_target: Some(target.into()),
                        status: Status::Queued,
                        saved: None,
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
                    Status::Failed(..) | Status::Cancelled | Status::Interrupted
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
    _subscriptions: [Subscription; 2],
    input: Entity<TextareaState>,
    translation_target: &'static str,
    allow_browser_fallback: bool,
    queue: Queue,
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
                .placeholder(crate::i18n::placeholder(
                    "Enter a valid audio or video link.",
                    window,
                    cx,
                ))
        });
        let input_subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.invalid = 0;
                this.duplicates = 0;
                window.refresh();
                cx.notify();
            }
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
        Self {
            data,
            _subscriptions: [subscription, input_subscription],
            input,
            translation_target: "zh",
            allow_browser_fallback: true,
            queue,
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

    fn open_add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(page) = page.upgrade() else {
                return dialog;
            };
            let view = page.read(cx);
            let current_target = view.translation_target;
            let language_page = page.downgrade();
            let browser_page = page.downgrade();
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
                            Textarea::new(&view.input)
                                .aria_label(tr("Video or audio links"))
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
                        })
                        .child(
                            Checkbox::new("download-browser-sign-in")
                                .label(tr("Use default browser sign-in if needed"))
                                .checked(view.allow_browser_fallback)
                                .on_click(move |checked, window, cx| {
                                    let _ = browser_page.update(cx, |view, cx| {
                                        view.allow_browser_fallback = *checked;
                                        cx.notify();
                                    });
                                    window.refresh();
                                }),
                        ),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .flex_wrap()
                        .justify_between()
                        .child(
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
                                        .label(tr("Download"))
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

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.read(cx).section != Section::Downloads {
            return;
        }
        let before = self.queue.tasks.len();
        let (invalid, duplicates) = self.queue.add(
            self.input.read(cx).value().as_ref(),
            self.translation_target,
            self.allow_browser_fallback,
        );
        self.input.update(cx, |input, cx| {
            input.set_value(invalid.join("\n"), window, cx)
        });
        self.invalid = invalid.len();
        self.duplicates = duplicates;
        if self.queue.tasks.len() > before {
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

    fn start(&mut self, id: usize, start: Start, cx: &mut Context<Self>) {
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
        let browser_fallback = Arc::new(Mutex::new(
            if on_downloads_page && task.allow_browser_fallback {
                BrowserFallback::Allowed
            } else {
                BrowserFallback::Disabled
            },
        ));
        self.queue.active = Some(Active {
            id,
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
        let run_id = uuid::Uuid::new_v4();

        cx.spawn(async move |this, cx| {
            let video = if let Some(receiver) = receiver {
                match receiver.await {
                    Ok(Ok(Some(path))) if !cancel.load(Ordering::Relaxed) => Some(path),
                    _ => {
                        let _ = this.update(cx, |this, cx| {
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
                        let _ = this.update(cx, |this, cx| this.progress(id, progress, cx));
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
                                    Progress::Title(_) | Progress::MediaPercent(_) => None,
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
                                let meeting = match saved {
                                    Some(meeting) => meeting,
                                    None => acquire_with_browser_fallback(
                                        &mut request,
                                        &browser_fallback,
                                        &token,
                                        browser_cookie_argument,
                                        |request| {
                                            download::download(&library, request, &token, &mut progress)
                                        },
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

    fn progress(&mut self, id: usize, progress: Progress, cx: &mut Context<Self>) {
        let Some(active) = self.queue.active.as_ref().filter(|active| active.id == id) else {
            return;
        };
        let cancelled = active.cancel.load(Ordering::Relaxed);
        let Some(task) = self.queue.task_mut(id) else {
            return;
        };
        match progress {
            Progress::Saved(meeting) => {
                task.saved = Some(meeting);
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
            Status::Failed(..) | Status::Interrupted | Status::Cancelled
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
            download::transcription_models(&data.settings)
                .into_iter()
                .filter(|id| !data.models.installed.contains(id))
                .collect()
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
                } else if !needs_auth && task.video.is_none() && task.saved.is_some() {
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
                                    data.request(AppEvent::DownloadModel(id.clone()), cx);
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
        let can_export = matches!(task.status, Status::Completed) || task.video.is_some();
        let menu_page = cx.entity().downgrade();
        let url = task.url.clone();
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
                if let Some(meeting) = meeting {
                    let page = menu_page.clone();
                    menu = menu.item(PopupMenuItem::new(tr("Open note")).on_click(
                        move |_, _, cx| {
                            let _ = page.update(cx, |this, cx| this.open_note(meeting, cx));
                        },
                    ));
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
                                        this.queue
                                            .tasks
                                            .retain(|task| task.id != id || task.status.pending());
                                        this.save_history();
                                        cx.notify();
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
            Status::Interrupted => (Ico::CirclePause, lb.attention_text),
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
                ),
            list_table::time_label(date, cx.theme().mono_font_family.clone(), cx),
            actions,
            false,
            divider,
            false,
            cx,
        )
        .aria_description(status)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(meeting) = meeting {
                this.open_note(meeting, cx);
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
                assert!(data.read(cx).return_to.is_none());

                data.update(cx, |data, cx| {
                    data.navigate(Section::Ask, cx);
                    data.open_meeting_from_ask(meeting, MeetingTab::Summary, None, cx);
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
        let (window, page) = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::theme::LbTheme(crate::theme::Palette::light()));
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
            gpui_kit::open_window(Default::default(), cx, |window, cx| {
                cx.new(|cx| LinkDownload::new(data, window, cx))
            })
            .unwrap()
        });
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
    fn add_dialog_only_queues_on_submit_and_preserves_invalid_lines(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let (window, page) = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_global(crate::theme::LbTheme(crate::theme::Palette::light()));
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Downloads, cx));
            gpui_kit::open_window(Default::default(), cx, |window, cx| {
                cx.new(|cx| LinkDownload::new(data, window, cx))
            })
            .unwrap()
        });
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
                        page_only: false,
                        cancel: Default::default(),
                        browser_fallback: Default::default(),
                    });
                    page.input.update(cx, |input, cx| {
                        input.set_value("https://example.test/a\ninvalid", window, cx);
                    });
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
        tr("Downloaded Notes").into()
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
        let content = list_table::page_frame()
            .gap(px(8.))
            .when(self.history_error, |view| {
                view.child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.attention_text)
                        .child(tr(
                            "Download history is unavailable. New changes may not be saved.",
                        )),
                )
            })
            .when(self.invalid > 0, |view| {
                view.child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.attention_text)
                        .child(format(
                            "{count} invalid link(s) left in the input.",
                            &[("count", self.invalid.to_string())],
                        )),
                )
            })
            .when(self.duplicates > 0, |view| {
                view.child(
                    div()
                        .text_size(ty::SECONDARY)
                        .text_color(lb.supporting)
                        .child(format(
                            "{count} duplicate link(s) skipped.",
                            &[("count", self.duplicates.to_string())],
                        )),
                )
            });

        let mut tasks: Vec<_> = self.queue.tasks.iter().collect();
        if tasks.is_empty() {
            return content.child(
                list_table::surface(cx).child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(ui::empty_state(
                            Ico::Download,
                            tr("No downloads yet."),
                            "",
                            cx,
                        )),
                ),
            );
        }
        // Preserve queue order; put the latest results first within each status group.
        tasks.sort_by_key(|task| match task.status {
            Status::Working(..) => (0, None),
            Status::Queued => (1, None),
            Status::Failed(..) | Status::Interrupted => {
                (2, Some(std::cmp::Reverse(task.updated_at)))
            }
            Status::Cancelled | Status::Completed => (3, Some(std::cmp::Reverse(task.updated_at))),
        });
        let has_finished = tasks.iter().any(|task| task.status.finished());
        let e = ui::echo::echo(cx);
        content.child(
            list_table::surface(cx)
                .child(list_table::header(cx))
                .child(
                    v_flex()
                        .id("download-rows")
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .overflow_y_scroll()
                        .children(
                            tasks
                                .into_iter()
                                .enumerate()
                                .map(|(ix, task)| self.row(task, ix > 0, cx)),
                        ),
                )
                .when(has_finished, |table| {
                    table.child(
                        h_flex()
                            .flex_none()
                            .h(px(48.))
                            .px(px(24.))
                            .justify_end()
                            .border_t_1()
                            .border_color(e.border)
                            .bg(e.header)
                            .child(
                                Button::new("download-clear-finished")
                                    .ghost()
                                    .small()
                                    .label(tr("Clear finished"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.queue.tasks.retain(|task| !task.status.finished());
                                        this.save_history();
                                        cx.notify();
                                    })),
                            ),
                    )
                }),
        )
    }
}
