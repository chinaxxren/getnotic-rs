//! Live transcription (EchoMind's 实时转录): record, follow the live preview
//! and keep manual notes. The header controls come from [`Page::leading`] and
//! [`Page::toolbar`], so the shell's title bar stays the window drag region.

use std::time::Duration;

use getnotic_engine::{LivePreviewCommand, LivePreviewState};
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, list, px, relative,
};
use uuid::Uuid;

use crate::i18n::h_flex;
use crate::pages::Page;
use crate::state::{AppData, AppEvent, MeetingTab, RecordingState};
use crate::theme::ty;
use crate::ui::echo;
use crate::ui::{self, Ico};

/// Bar heights of EchoMind's level meter, on an 18 px scale.
const WAVE: [f32; 7] = [6., 12., 18., 10., 16., 8., 14.];
const LIVE_LANGUAGES: [(&str, &str); 60] = [
    ("en", "English"),
    ("es", "Spanish"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("fr", "French"),
    ("de", "German"),
    ("ar", "Arabic"),
    ("ms", "Malay"),
    ("id", "Indonesian"),
    ("vi", "Vietnamese"),
    ("ru", "Russian"),
    ("hi", "Hindi"),
    ("af", "Afrikaans"),
    ("sq", "Albanian"),
    ("az", "Azerbaijani"),
    ("eu", "Basque"),
    ("be", "Belarusian"),
    ("bn", "Bengali"),
    ("bs", "Bosnian"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("gl", "Galician"),
    ("el", "Greek"),
    ("gu", "Gujarati"),
    ("he", "Hebrew"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("kn", "Kannada"),
    ("kk", "Kazakh"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mk", "Macedonian"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("no", "Norwegian"),
    ("fa", "Persian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("pa", "Punjabi"),
    ("ro", "Romanian"),
    ("sr", "Serbian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sw", "Swahili"),
    ("sv", "Swedish"),
    ("tl", "Tagalog"),
    ("ta", "Tamil"),
    ("te", "Telugu"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("cy", "Welsh"),
];

fn language_label(code: &str) -> &'static str {
    LIVE_LANGUAGES
        .iter()
        .find(|(value, _)| *value == code)
        .map(|(_, label)| *label)
        .unwrap_or("中文")
}

pub struct LiveTranscriptionPage {
    data: Entity<AppData>,
    notes: Entity<TextareaState>,
    notes_minimized: bool,
    transcript_state: ListState,
    seen_lines: usize,
    live_follow: bool,
    /// The meeting being recorded, so 结束 can open it once it is saved.
    recording: Option<Uuid>,
    preview_requested: bool,
    stop_requested: bool,
    _subscription: Subscription,
}

impl LiveTranscriptionPage {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder("此处手动记录课堂重点和难点，会为您生成高度个性化的课堂笔记")
        });
        let subscription = cx.observe(&data, |_, _, cx| cx.notify());
        // The recording timer advances between engine events.
        cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_millis(500)).await;
                let ticking = this.update(cx, |this, cx| {
                    if this.recording.is_some() {
                        cx.notify();
                    }
                });
                if ticking.is_err() {
                    break;
                }
            }
        })
        .detach();
        let transcript_state = ListState::new(0, ListAlignment::Bottom, px(600.));
        transcript_state.set_follow_mode(gpui_kit::FollowMode::Tail);
        Self {
            data,
            notes,
            notes_minimized: false,
            transcript_state: ListState::new(0, ListAlignment::Bottom, px(600.)),
            seen_lines: 0,
            live_follow: true,
            recording: None,
            preview_requested: false,
            stop_requested: false,
            _subscription: subscription,
        }
    }

    fn send(&self, command: LivePreviewCommand, cx: &mut Context<Self>) {
        log::info!("live transcript UI: sending command={command:?}");
        self.data.update(cx, |data, cx| {
            data.request(AppEvent::LivePreview(command), cx)
        });
    }

    /// Starts the live preview with each recording, opens the saved meeting
    /// after 结束, and keeps the newest line in view.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (meeting, preview_off, line_count) = {
            let data = self.data.read(cx);
            (
                data.recording.meeting().map(|meeting| meeting.id),
                data.live_preview.state == LivePreviewState::Off,
                data.live_preview.lines.len(),
            )
        };
        match meeting {
            Some(id) => {
                self.recording = Some(id);
                if preview_off && !self.preview_requested {
                    self.preview_requested = true;
                    self.send(
                        LivePreviewCommand::Start {
                            from_beginning: true,
                        },
                        cx,
                    );
                }
            }
            None => {
                if let Some(id) = self.recording.take()
                    && self.stop_requested
                {
                    let data = self.data.clone();
                    cx.defer(move |cx| {
                        data.update(cx, |data, cx| {
                            data.open_meeting(id, MeetingTab::Transcript, None, cx)
                        })
                    });
                }
                self.preview_requested = false;
                self.stop_requested = false;
            }
        }
        if line_count != self.seen_lines {
            if line_count > self.seen_lines {
                self.transcript_state.splice(
                    self.seen_lines..self.seen_lines,
                    line_count - self.seen_lines,
                );
            } else {
                self.transcript_state.splice(line_count..self.seen_lines, 0);
            }
            self.seen_lines = line_count;
        } else if line_count > 0 {
            self.transcript_state.splice(line_count - 1..line_count, 1);
        }
    }

    /// 开始 / 暂停 / 结束, the level meter and the timer.
    fn controls(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        let (recording, paused, elapsed) = {
            let data = self.data.read(cx);
            let elapsed = match &data.recording {
                RecordingState::Recording {
                    elapsed_seconds, ..
                } => *elapsed_seconds,
                RecordingState::Idle => 0.0,
            };
            (
                data.recording.is_active(),
                data.live_preview.state == LivePreviewState::Paused,
                elapsed,
            )
        };
        let live = recording && !paused;

        let primary = if recording {
            // Pauses the live transcript; the recording itself keeps running.
            pill("live-pause", e.control, e.control_text)
                .border_1()
                .border_color(e.control_border)
                .child(if paused {
                    ui::icon(Ico::Play, px(14.), e.control_text).into_any_element()
                } else {
                    pause_glyph(e.control_text).into_any_element()
                })
                .child(if paused { "开始" } else { "暂停" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let command = if paused {
                        LivePreviewCommand::Start {
                            from_beginning: false,
                        }
                    } else {
                        LivePreviewCommand::Pause
                    };
                    this.send(command, cx);
                }))
        } else {
            pill("live-start", e.primary, e.primary_text)
                .hover(move |style| style.bg(e.primary_hover))
                .child(ui::icon(Ico::Play, px(14.), e.primary_text))
                .child("开始")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.data.update(cx, |data, cx| data.start_recording(cx));
                }))
        };
        let stop = pill("live-stop", e.primary, e.primary_text)
            .hover(move |style| style.bg(e.primary_hover))
            .child(div().size(px(8.)).rounded_full().bg(e.primary_text))
            .child("结束")
            .on_click(cx.listener(|this, _, _, cx| {
                if this.data.read(cx).recording.is_active() {
                    this.stop_requested = true;
                    this.data.update(cx, |data, cx| data.stop_recording(cx));
                }
            }));
        let meter = h_flex()
            .h(px(16.))
            .gap(px(2.5))
            .items_center()
            .children(WAVE.iter().map(|bar| {
                let height = if live { (bar / 18. * 14.).max(4.) } else { 4. };
                div()
                    .w(px(1.5))
                    .h(px(height))
                    .rounded_full()
                    .bg(if live { e.wave_live } else { e.wave_idle })
                    .opacity(if live { 0.9 } else { 0.6 })
            }));

        h_flex()
            .items_center()
            .gap(px(14.))
            .child(primary)
            .child(stop)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(8.))
                    .child(meter)
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_family(mono)
                            .text_color(e.secondary)
                            .child(getnotic_core::time::timer(elapsed)),
                    ),
            )
            .into_any_element()
    }

    /// 翻译, the language pair and the window utilities.
    fn utilities(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        // The 翻译 switch and language pair are settings: the engine sends them
        // as `language_hints` when the next recording starts.
        let (translation, source, target) = {
            let settings = &self.data.read(cx).settings;
            (
                settings.live_translation,
                settings.live_source_language.clone(),
                settings.live_target_language.clone(),
            )
        };
        let data_source = self.data.clone();
        let data_target = self.data.clone();
        let source_current = source.clone();
        let target_current = target.clone();
        let source_menu = Button::new("live-source-language")
            .outline()
            .label(language_label(&source))
            .dropdown_menu(move |mut menu, _, _| {
                for (code, label) in LIVE_LANGUAGES {
                    let data = data_source.clone();
                    let current = source_current.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(code == current).on_click(
                        move |_, _, cx| {
                            data.update(cx, |data, cx| {
                                data.update_settings(|s| s.live_source_language = code.into(), cx)
                            });
                        },
                    ));
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        let target_menu = Button::new("live-target-language")
            .outline()
            .label(language_label(&target))
            .dropdown_menu(move |mut menu, _, _| {
                for (code, label) in LIVE_LANGUAGES {
                    let data = data_target.clone();
                    let current = target_current.clone();
                    menu = menu.item(PopupMenuItem::new(label).checked(code == current).on_click(
                        move |_, _, cx| {
                            data.update(cx, |data, cx| {
                                data.update_settings(|s| s.live_target_language = code.into(), cx)
                            });
                        },
                    ));
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        h_flex()
            .items_center()
            .gap(px(14.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.body)
                            .child("翻译"),
                    )
                    .child(echo::switch("live-translation", translation, &e).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.data.update(cx, |data, cx| {
                                data.update_settings(
                                    |s| s.live_translation = !s.live_translation,
                                    cx,
                                )
                            });
                        }),
                    )),
            )
            .child(
                h_flex()
                    .id("live-languages")
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.8))
                    .child(source_menu)
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_family(mono)
                            .text_color(e.muted)
                            .child("→"),
                    )
                    .child(target_menu),
            )
            .child(echo::utilities(&self.data, cx))
            .into_any_element()
    }
}

impl Page for LiveTranscriptionPage {
    fn title(&self, _: &App) -> SharedString {
        "实时转录".into()
    }

    fn leading(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.controls(cx))
    }

    fn toolbar(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.utilities(cx))
    }
}

impl Render for LiveTranscriptionPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity().downgrade();
        self.transcript_state
            .set_scroll_handler(move |event, _, cx| {
                let following = event.is_following_tail;
                let _ = page.update(cx, |this, cx| {
                    if this.live_follow != following {
                        this.live_follow = following;
                        cx.notify();
                    }
                });
            });
        self.sync(cx);
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        let (recording, notice, lines) = {
            let data = self.data.read(cx);
            let preview = &data.live_preview;
            let notice = match &preview.state {
                LivePreviewState::Failed(message) => Some(message.clone()),
                _ => preview.status.clone(),
            };
            (data.recording.is_active(), notice, preview.lines.clone())
        };

        let canvas = if lines.is_empty() {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_center()
                .when(!recording, |this| {
                    this.child(
                        div()
                            .size(px(48.))
                            .mb(px(12.))
                            .rounded_full()
                            .bg(e.well)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui::icon(Ico::Play, px(20.), e.muted)),
                    )
                    .child(
                        div()
                            .mb(px(4.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.body)
                            .child("点击左上角「开始」开启实时语音转录"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(e.muted)
                            .child("自动识别不同发言人声纹并同步输出中英双语字幕"),
                    )
                })
                .when_some(notice.filter(|_| recording), |this, notice| {
                    this.child(div().text_size(px(12.)).text_color(e.muted).child(notice))
                })
                .into_any_element()
        } else {
            div()
                .id("live-transcript")
                .size_full()
                .relative()
                .child(
                    list(
                        self.transcript_state.clone(),
                        cx.processor(move |this, ix: usize, _, cx| {
                            let data = this.data.read(cx);
                            let preview = &data.live_preview;
                            let Some(line) = preview.lines.get(ix) else {
                                return div().into_any_element();
                            };
                            let index = ix;
                            let last = preview.lines.len().saturating_sub(1);
                            let running = preview.state == LivePreviewState::Running;
                            let show_translation = data.settings.live_translation;
                            let name_color = live_speaker(line);
                            let translation = (show_translation
                                && !line.translation.trim().is_empty())
                            .then(|| line.translation.clone());
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(name_color.1)
                                                .child(name_color.0),
                                        )
                                        .child(
                                            if running
                                                && (line.live
                                                    || (index == last && line.speaker.is_empty()))
                                            {
                                                div()
                                                    .text_size(px(11.))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(e.live)
                                                    .child("正在转录")
                                            } else {
                                                div()
                                                    .text_size(px(11.))
                                                    .font_family(mono.clone())
                                                    .text_color(e.muted)
                                                    .child(getnotic_core::time::timer(line.time))
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_size(px(15.))
                                        .line_height(relative(1.5))
                                        .text_color(e.transcript)
                                        .child(line.text.clone()),
                                )
                                .when_some(translation, |this, text| {
                                    this.child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(relative(1.45))
                                            .text_color(e.secondary)
                                            .child(text),
                                    )
                                })
                                .into_any_element()
                        }),
                    )
                    .size_full()
                    .px(px(40.))
                    .py(px(16.)),
                )
                .when(!self.transcript_state.is_following_tail(), |this| {
                    this.child(
                        div().absolute().bottom(px(12.)).right(px(16.)).child(
                            h_flex()
                                .id("live-follow")
                                .min_h(px(36.))
                                .px(px(12.))
                                .gap(px(6.))
                                .items_center()
                                .rounded_full()
                                .bg(e.card)
                                .border_1()
                                .border_color(e.border)
                                .text_size(px(12.))
                                .text_color(e.text)
                                .cursor_pointer()
                                .child(ui::icon(Ico::ArrowDown, px(14.), e.body))
                                .child("跟随最新转录")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.live_follow = true;
                                    this.transcript_state
                                        .set_follow_mode(gpui_kit::FollowMode::Tail);
                                    cx.notify();
                                })),
                        ),
                    )
                })
                .into_any_element()
        };

        let notes = (!self.notes_minimized).then(|| {
            v_flex()
                .flex_none()
                .border_t_1()
                .border_color(e.border)
                .bg(e.page)
                .child(
                    h_flex()
                        .h(px(36.))
                        .px(px(24.))
                        .gap(px(6.))
                        .items_center()
                        .bg(e.header)
                        .border_b_1()
                        .border_color(e.border)
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(e.text)
                                .child("手动笔记"),
                        )
                        .child(
                            div()
                                .id("live-notes-minimize")
                                .p(px(4.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(move |style| style.bg(e.nav_hover))
                                .child(corners(e.secondary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notes_minimized = true;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div().px(px(24.)).pt(px(12.)).pb(px(20.)).child(
                        div()
                            .rounded(px(16.))
                            .border_1()
                            .border_color(e.notes_border)
                            .bg(e.card)
                            .p(px(16.))
                            .text_size(px(12.))
                            .child(Textarea::new(&self.notes).appearance(false)),
                    ),
                )
        });

        v_flex()
            .size_full()
            .relative()
            .bg(e.page)
            .child(div().flex_1().min_h_0().child(canvas))
            .children(notes)
            .when(self.notes_minimized, |this| {
                this.child(
                    div().absolute().bottom(px(24.)).right(px(32.)).child(
                        h_flex()
                            .id("live-notes-restore")
                            .h(px(32.))
                            .px(px(16.))
                            .gap(px(8.))
                            .items_center()
                            .rounded_full()
                            .bg(e.card)
                            .border_1()
                            .border_color(e.notes_border)
                            .shadow_lg()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.text)
                            .child(ui::icon(Ico::PenLine, px(14.), e.body))
                            .child("手动笔记")
                            .child(corners(e.muted))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.notes_minimized = false;
                                cx.notify();
                            })),
                    ),
                )
            })
    }
}

/// Header control sized to match the meeting history's 新建转录 action.
fn pill(id: &'static str, bg: Hsla, fg: Hsla) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .min_h(px(32.))
        .px(px(14.))
        .py(px(6.))
        .gap(px(6.))
        .items_center()
        .rounded(px(8.))
        .bg(bg)
        .text_color(fg)
        .text_size(ty::CONTROL)
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
}

fn pause_glyph(color: Hsla) -> Div {
    h_flex()
        .gap(px(2.))
        .child(div().w(px(2.)).h(px(10.)).rounded(px(1.)).bg(color))
        .child(div().w(px(2.)).h(px(10.)).rounded(px(1.)).bg(color))
}

/// The two-corner glyph EchoMind uses to shrink and restore the notes.
fn corners(color: Hsla) -> Div {
    div()
        .relative()
        .size(px(14.))
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(2.))
                .size(px(4.))
                .border_t_1()
                .border_l_1()
                .border_color(color),
        )
        .child(
            div()
                .absolute()
                .bottom(px(2.))
                .right(px(2.))
                .size(px(4.))
                .border_b_1()
                .border_r_1()
                .border_color(color),
        )
}

/// The pulsing green bar after the line being transcribed.
/// "说话人 N" in EchoMind's colors when the server separates speakers;
/// the local preview only tells the microphone from system audio.
fn live_speaker(line: &getnotic_engine::LiveLine) -> (String, Hsla) {
    let label = line.speaker.trim();
    if label.is_empty() {
        return if line.mine {
            ("我".into(), echo::speaker(0))
        } else {
            ("对方".into(), echo::speaker(1))
        };
    }
    let digits: String = label.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.parse::<usize>() {
        Ok(n) if n > 0 => (format!("说话人 {n}"), echo::speaker(n - 1)),
        _ if label.eq_ignore_ascii_case("unknown") => ("说话人 1".into(), echo::speaker(0)),
        _ => (label.to_string(), echo::speaker(0)),
    }
}

/// The flag shown for a language code in the 🇨🇳 → 🇺🇸 pair.
fn language_flag(code: &str) -> &'static str {
    match code {
        "en" => "🇺🇸",
        _ => "🇨🇳",
    }
}
