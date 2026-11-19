//! A link-only local note dialog, separate from the official upload sheet.
use crate::{
    i18n::h_flex,
    state::{AppData, AppEvent, MeetingTab},
    theme::LbThemeExt as _,
};
use getnotic_core::Meeting;
use getnotic_engine::link_download::{self as download, Failure, Progress, Request};
use gpui_kit::component::{
    Disableable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, Focusable as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div, px,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) fn open(data: Entity<AppData>, window: &mut Window, cx: &mut App) {
    let sheet = cx.new(|cx| LinkDownload::new(data, window, cx));
    let cancel = sheet.read(cx).cancel.clone();
    sheet.read(cx).input.focus_handle(cx).focus(window, cx);
    window.open_dialog(cx, move |dialog, _, _| {
        let cancel = cancel.clone();
        dialog
            .title(getnotic_i18n::tr("Link Download"))
            .w(px(580.))
            .overlay_closable(false)
            .on_close(move |_, _, _| {
                cancel.store(true, Ordering::Relaxed);
            })
            .child(sheet.clone())
    });
}

enum Update {
    Progress(Progress),
    Cookie(String),
}

struct LinkDownload {
    data: Entity<AppData>,
    _subscription: Subscription,
    input: Entity<InputState>,
    cancel: Arc<AtomicBool>,
    busy: bool,
    status: String,
    error: Option<String>,
    failure: Option<Failure>,
    active_url: String,
    cookie: Option<String>,
    saved: Option<Meeting>,
    complete: bool,
    ffmpeg_missing: bool,
    downloader_missing: bool,
    video_path: Option<std::path::PathBuf>,
}

impl LinkDownload {
    fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&data, |_, _, cx| cx.notify());
        Self {
            data,
            _subscription: subscription,
            input: cx.new(|cx| InputState::new(window, cx).placeholder("https://…")),
            cancel: Arc::new(AtomicBool::new(false)),
            busy: false,
            status: String::new(),
            error: None,
            failure: None,
            active_url: String::new(),
            cookie: None,
            saved: None,
            complete: false,
            ffmpeg_missing: download::executable("ffmpeg").is_none(),
            downloader_missing: download::executable("yt-dlp").is_none(),
            video_path: None,
        }
    }

    fn start(&mut self, allow_cookies: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let raw = self.input.read(cx).value().trim().to_owned();
        let url = match download::validate_url(&raw) {
            Ok(url) => url,
            Err(_) => {
                self.error = Some(getnotic_i18n::tr("Enter one HTTP or HTTPS video link.").into());
                cx.notify();
                return;
            }
        };
        if url != self.active_url {
            self.active_url = url.clone();
            self.cookie = None;
            self.saved = None;
            self.complete = false;
            // Authorization belongs to the link that failed, not newly edited input.
            if allow_cookies {
                self.error = Some(
                    getnotic_i18n::tr("The link changed. Download it without cookies first.")
                        .into(),
                );
                self.failure = None;
                cx.notify();
                return;
            }
        }
        self.ffmpeg_missing = download::executable("ffmpeg").is_none();
        self.downloader_missing = download::executable("yt-dlp").is_none();
        self.busy = true;
        self.error = None;
        self.failure = None;
        self.cancel.store(false, Ordering::Relaxed);
        self.status = Progress::Reading.label();
        let cancel = self.cancel.clone();
        let library = self.data.read(cx).library.clone();
        let settings = self.data.read(cx).settings.clone();
        let language = if matches!(settings.transcription_language.as_str(), "auto" | "") {
            getnotic_i18n::current().code.to_string()
        } else {
            settings.transcription_language.clone()
        };
        let cookie = self.cookie.clone();
        let saved = self.saved.clone();
        let (tx, rx) = async_channel::unbounded();
        let updates = cx.spawn(async move |this, cx| {
            while let Ok(update) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        match update {
                            Update::Cookie(cookie) => this.cookie = Some(cookie),
                            Update::Progress(Progress::Saved(meeting)) => {
                                this.saved = Some(meeting);
                                this.data.update(cx, |data, cx| data.reload(cx));
                            }
                            Update::Progress(progress) => this.status = progress.label(),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let cookie = if allow_cookies && cookie.is_none() {
                        let profile = getnotic_platform::browser_profile::default_profile()
                            .map_err(|_| anyhow::Error::from(Failure::Browser))?;
                        let cookie = profile.cookie_argument();
                        let _ = tx.send_blocking(Update::Cookie(cookie.clone()));
                        Some(cookie)
                    } else {
                        cookie
                    };
                    let request = Request {
                        url,
                        cookie,
                        language,
                    };
                    let mut progress = |p| {
                        let _ = tx.send_blocking(Update::Progress(p));
                    };
                    let meeting = match saved {
                        Some(meeting) => meeting,
                        None => download::download(&library, &request, &cancel, &mut progress)?,
                    };
                    progress(Progress::Saved(meeting.clone()));
                    download::transcribe(&library, &meeting, &settings, &cancel, &mut progress)?;
                    anyhow::Ok(meeting)
                })
                .await;
            updates.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(meeting) => {
                        let meeting_id = meeting.id;
                        this.saved = Some(meeting);
                        this.complete = true;
                        this.status = getnotic_i18n::tr("Saved to local notes.").into();
                        this.data.update(cx, |data, cx| {
                            data.request(AppEvent::ResumeProcessing(meeting_id), cx);
                            data.reload(cx);
                        });
                    }
                    Err(error) => {
                        this.status.clear();
                        this.failure = error.downcast_ref::<Failure>().copied();
                        this.error = Some(if let Some(failure) = this.failure {
                            if failure == Failure::Authentication && this.cookie.is_some() {
                                getnotic_i18n::tr("The website rejected the browser login. Sign in to the website in your default browser and retry.").into()
                            } else { failure.to_string() }
                        } else {
                            getnotic_i18n::tr(&error.to_string()).into()
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn export_video(&mut self, allow_cookies: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut request = Request {
            url: self.active_url.clone(),
            cookie: self.cookie.clone(),
            language: String::new(),
        };
        let folder = super::directories_home();
        let filename = format!(
            "{}.mp4",
            getnotic_core::ids::slugify(
                &self
                    .saved
                    .as_ref()
                    .map(|m| m.title.as_str())
                    .unwrap_or("video")
                    .chars()
                    .take(48)
                    .collect::<String>()
            )
        );
        let receiver = (!allow_cookies).then(|| cx.prompt_for_new_path(&folder, Some(&filename)));
        let retry_path = self.video_path.clone();
        let cancel = self.cancel.clone();
        self.cancel.store(false, Ordering::Relaxed);
        self.busy = true;
        self.error = None;
        self.failure = None;
        self.status = Progress::Video.label();
        cx.spawn(async move |this, cx| {
            let path = match receiver {
                Some(receiver) => match receiver.await { Ok(Ok(path)) => path, _ => None },
                None => retry_path,
            };
            let mut granted_cookie = None;
            let result = if let Some(path) = path {
                let _ = this.update(cx, |this, _| this.video_path = Some(path.clone()));
                let (result, cookie) = cx.background_spawn(async move {
                    if allow_cookies && request.cookie.is_none() {
                        match getnotic_platform::browser_profile::default_profile() {
                            Ok(profile) => request.cookie = Some(profile.cookie_argument()),
                            Err(_) => return (Err(Failure::Browser.into()), None),
                        }
                    }
                    let result = download::save_video(&request, &path, &cancel);
                    (result, request.cookie)
                }).await;
                granted_cookie = cookie;
                result
            } else { Err(Failure::Cancelled.into()) };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                if granted_cookie.is_some() { this.cookie = granted_cookie; }
                match result {
                    Ok(()) => this.status = getnotic_i18n::tr("Video saved.").into(),
                    Err(error) => {
                        this.status.clear();
                        this.failure = error.downcast_ref::<Failure>().copied();
                        this.error = Some(if this.failure == Some(Failure::Authentication) && this.cookie.is_some() {
                            getnotic_i18n::tr("The website rejected the browser login. Sign in to the website in your default browser and retry.").into()
                        } else { error.to_string() });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl Render for LinkDownload {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lb = cx.lb().clone();
        let needs_auth = self.failure == Some(Failure::Authentication) && self.cookie.is_none();
        let data = self.data.read(cx);
        let missing: Vec<_> = if self.failure == Some(Failure::MissingModel) {
            download::transcription_models(&data.settings)
                .into_iter()
                .filter(|id| !data.models.installed.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        let models_missing = !missing.is_empty();
        let downloading = missing.iter().any(|id| {
            data.downloads
                .get(id)
                .is_some_and(|job| job.error.is_none())
        });
        let download_failed = missing.iter().any(|id| {
            data.downloads
                .get(id)
                .is_some_and(|job| job.error.is_some())
        });
        v_flex().gap(px(16.)).w_full().max_h((window.viewport_size().height - px(160.)).max(px(240.))).overflow_y_scrollbar()
            .child(div().text_color(lb.text_secondary).child(getnotic_i18n::tr("Subtitles first. If unavailable, download audio and transcribe on this device.")))
            .child(div().child(getnotic_i18n::tr("Video link")))
            .child(Input::new(&self.input).disabled(self.busy || self.saved.is_some()))
            .when(self.ffmpeg_missing || self.failure == Some(Failure::MissingFfmpeg), |view| view.child(
                v_flex().gap(px(8.)).child(div().text_color(lb.text_secondary).child(Failure::MissingFfmpeg.to_string()))
                    .child(Button::new("link-install-ffmpeg").outline().label(getnotic_i18n::tr("Download FFmpeg")).on_click(|_, _, cx| { cx.open_url("https://ffmpeg.org/download.html"); }))
            ))
            .when(self.downloader_missing || self.failure == Some(Failure::MissingDownloader), |view| view.child(
                Button::new("link-install-ytdlp").outline().label(getnotic_i18n::tr("Download yt-dlp")).on_click(|_, _, cx| { cx.open_url("https://github.com/yt-dlp/yt-dlp/wiki/Installation"); })
            ))
            .when(!self.status.is_empty(), |view| view.child(div().text_color(lb.text_secondary).child(self.status.clone())))
            .when_some(self.error.clone(), |view, error| view.child(div().text_color(lb.attention_text).child(error)))
            .when(download_failed, |view| view.child(div().text_color(lb.attention_text).child(getnotic_i18n::tr("Download failed"))))
            .when(needs_auth, |view| view.child(div().text_color(lb.text_secondary).child(getnotic_i18n::tr("Cookies stay on this device and are used only to access this website. Permission applies to this link in this dialog."))))
            .when(models_missing, |view| view.child(
                Button::new("link-install-models").outline().disabled(downloading)
                    .label(getnotic_i18n::tr(if downloading { "Downloading…" } else { "Download local transcription models" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.data.update(cx, |data, cx| {
                            for id in &missing {
                                data.request(AppEvent::DownloadModel(id.clone()), cx);
                            }
                        });
                    }))
            ))
            .child(h_flex().gap(px(8.)).justify_end()
                .child(Button::new("link-cancel").outline().label(getnotic_i18n::tr(if self.busy { "Cancel" } else { "Close" })).on_click(cx.listener(|this, _, window, cx| {
                    this.cancel.store(true, Ordering::Relaxed);
                    if this.busy { this.status = getnotic_i18n::tr("Cancelling…").into(); cx.notify(); } else { window.close_dialog(cx); }
                })))
                .when(!self.complete, |row| row.child(Button::new("link-download").primary().disabled(self.busy || models_missing)
                    .label(getnotic_i18n::tr(if needs_auth { "Allow and retry" } else if self.saved.is_some() { "Retry local transcription" } else { "Download" }))
                    .on_click(cx.listener(move |this, _, _, cx| this.start(needs_auth, cx)))))
                .when(self.complete, |row| row
                    .child(Button::new("link-save-video").outline().disabled(self.busy).label(getnotic_i18n::tr(if needs_auth { "Allow and retry" } else { "Save video…" })).on_click(cx.listener(move |this, _, _, cx| this.export_video(needs_auth, cx))))
                    .child(Button::new("link-open-note").primary().disabled(self.busy).label(getnotic_i18n::tr("Open local note")).on_click(cx.listener(|this, _, window, cx| {
                        if let Some(meeting) = &this.saved {
                            this.data.update(cx, |data, cx| data.open_meeting(meeting.id, MeetingTab::Summary, None, cx));
                            window.close_dialog(cx);
                        }
                    })))
                )
            )
    }
}
