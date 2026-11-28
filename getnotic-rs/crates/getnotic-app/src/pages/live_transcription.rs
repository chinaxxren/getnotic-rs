//! Live transcription (EchoMind's 实时转录): record, follow the live preview
//! and keep manual notes. The header controls come from [`Page::leading`] and
//! [`Page::toolbar`], so the shell's title bar stays the window drag region.

use std::time::Duration;

use getnotic_engine::AudioSource;
use getnotic_engine::{LivePreviewCommand, LivePreviewState};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, list, px, relative,
};
use uuid::Uuid;

use crate::i18n::{self, h_flex};
use crate::pages::Page;
use crate::state::{AppData, AppEvent, RecordingState, Section};
use crate::theme::{metric, ty};
use crate::ui::echo;
use crate::ui::{self, Ico};

/// Bar heights of EchoMind's level meter, on an 18 px scale.
const WAVE: [f32; 7] = [6., 12., 18., 10., 16., 8., 14.];
pub struct LiveTranscriptionPage {
    data: Entity<AppData>,
    notes: Entity<TextareaState>,
    notes_minimized: bool,
    transcript_state: ListState,
    seen_lines: usize,
    live_follow: bool,
    /// The meeting being recorded, used to keep the elapsed-time display moving.
    recording: Option<Uuid>,
    notes_meeting: Option<Uuid>,
    notes_saved: String,
    notes_remote_saved: String,
    notes_save_task: Option<Task<()>>,
    _subscription: Subscription,
    _notes_subscription: Subscription,
}

impl LiveTranscriptionPage {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .placeholder(crate::i18n::placeholder(
                    "Write down key points and questions here to create personalized class notes.",
                    window,
                    cx,
                ))
        });
        let note_subscription =
            cx.subscribe_in(&notes, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.schedule_notes_save(cx);
                }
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
        cx.spawn(async move |this, cx| {
            loop {
                smol::Timer::after(Duration::from_secs(15)).await;
                if this
                    .update(cx, |this, cx| this.schedule_notes_save(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let transcript_state = ListState::new(0, ListAlignment::Top, px(600.));
        transcript_state.set_follow_mode(gpui_kit::FollowMode::Tail);
        Self {
            data,
            notes,
            notes_minimized: false,
            transcript_state,
            seen_lines: 0,
            live_follow: true,
            recording: None,
            notes_meeting: None,
            notes_saved: String::new(),
            notes_remote_saved: String::new(),
            notes_save_task: None,
            _subscription: subscription,
            _notes_subscription: note_subscription,
        }
    }

    fn send(&self, command: LivePreviewCommand, cx: &mut Context<Self>) {
        log::info!("live transcript UI: sending command={command:?}");
        self.data.update(cx, |data, cx| {
            data.request(AppEvent::LivePreview(command), cx)
        });
    }

    /// Follows the engine-owned session and keeps the newest line in view.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let (meeting, line_count) = {
            let data = self.data.read(cx);
            (
                data.recording.meeting().map(|meeting| meeting.id),
                data.live_preview.lines.len(),
            )
        };
        self.recording = meeting;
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
            pill("live-pause", e.control, e.control_text, e.control_border)
                .border_1()
                .border_color(e.control_border)
                .child(if paused {
                    ui::icon(Ico::Play, px(14.), e.control_text).into_any_element()
                } else {
                    pause_glyph(e.control_text).into_any_element()
                })
                .child(if paused {
                    getnotic_i18n::tr("Start")
                } else {
                    getnotic_i18n::tr("Pause")
                })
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
            pill("live-start", e.primary, e.primary_text, e.border)
                .hover(move |style| style.bg(e.primary_hover))
                .child(ui::icon(Ico::Play, px(14.), e.primary_text))
                .child(getnotic_i18n::tr("Start"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.data.update(cx, |data, cx| data.start_recording(cx));
                }))
        };
        let stop = pill("live-stop", e.primary, e.primary_text, e.border)
            .hover(move |style| style.bg(e.primary_hover))
            .child(div().size(px(8.)).rounded_full().bg(e.accent))
            .child(getnotic_i18n::tr("Stop"))
            .on_click(cx.listener(|this, _, _, cx| {
                if this.data.read(cx).recording.is_active() {
                    this.flush_notes(cx);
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
            .child(
                super::back_button("live-back", e.control_text).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.data
                            .update(cx, |data, cx| data.go_back(Section::Meetings, cx));
                    },
                )),
            )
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

    fn microphone_menu(&self, cx: &App) -> impl IntoElement {
        let data = self.data.read(cx);
        let selected = data.settings.microphone_device.clone();
        let mut devices = data.audio_inputs.clone();
        if !selected.is_empty() && !devices.iter().any(|device| device.as_ref() == selected) {
            devices.push(selected.clone().into());
        }
        Button::new("live-microphone")
            .outline()
            .label(if selected.is_empty() {
                getnotic_i18n::tr("System default").into()
            } else {
                SharedString::from(selected.clone())
            })
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.scrollable(devices.len() > 12).item(
                    PopupMenuItem::new(getnotic_i18n::tr("System default"))
                        .checked(selected.is_empty())
                        .on_click(|_, _, cx| {
                            AppData::global(cx).update(cx, |data, cx| {
                                data.update_settings(|s| s.microphone_device.clear(), cx)
                            })
                        }),
                );
                for device in &devices {
                    let value = device.to_string();
                    menu = menu.item(
                        PopupMenuItem::new(device.clone())
                            .checked(value == selected)
                            .on_click(move |_, _, cx| {
                                AppData::global(cx).update(cx, |data, cx| {
                                    data.update_settings(
                                        |s| s.microphone_device = value.clone(),
                                        cx,
                                    )
                                })
                            }),
                    );
                }
                menu
            })
    }

    fn schedule_notes_save(&mut self, cx: &mut Context<Self>) {
        let Some(meeting_id) = self.notes_meeting else {
            return;
        };
        let text = self.notes.read(cx).value().to_string();
        let remote_id = self.data.read(cx).live_preview.server_meeting_id.clone();
        if text == self.notes_saved && (remote_id.is_none() || text == self.notes_remote_saved) {
            return;
        }
        self.notes_save_task = Some(cx.spawn(async move |this, cx| {
            smol::Timer::after(Duration::from_millis(600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notes_meeting == Some(meeting_id) {
                    this.save_notes(cx);
                }
            });
        }));
    }

    fn save_notes(&mut self, cx: &mut Context<Self>) {
        let Some(meeting_id) = self.notes_meeting else {
            return;
        };
        let text = self.notes.read(cx).value().to_string();
        let (meeting, library, remote_id) = {
            let data = self.data.read(cx);
            (
                data.recording
                    .meeting()
                    .filter(|m| m.id == meeting_id)
                    .cloned()
                    .or_else(|| data.meeting(meeting_id).cloned()),
                data.library.clone(),
                data.live_preview.server_meeting_id.clone(),
            )
        };
        let Some(meeting) = meeting else { return };
        let local_dirty = text != self.notes_saved;
        let remote_dirty = remote_id.is_some() && text != self.notes_remote_saved;
        if !local_dirty && !remote_dirty {
            return;
        }
        let local_text = text.clone();
        let remote_text = text.clone();
        self.notes_save_task = Some(cx.spawn(async move |this, cx| {
            let (local_result, remote_result) = cx
                .background_spawn(async move {
                    let local_result = if local_dirty {
                        library
                            .save_notes(&meeting, &local_text)
                            .and_then(|()| library.reindex_meeting(&meeting))
                    } else {
                        Ok(())
                    };
                    let remote_result = if remote_dirty {
                        match (remote_id, getnotic_engine::secrets::getnotic_token()) {
                            (Some(id), Some(token)) => getnotic_ai::getnotic_api::GetNoticApi::new(
                                getnotic_core::config::Config::global().base_url(),
                                token,
                            )
                            .save_manual_note(&id, &remote_text),
                            (Some(_), None) => {
                                Err(anyhow::anyhow!("GetNotic login token is unavailable"))
                            }
                            (None, _) => Ok(()),
                        }
                    } else {
                        Ok(())
                    };
                    (local_result, remote_result)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match local_result {
                    Ok(()) => {
                        if local_dirty {
                            this.notes_saved = text.clone();
                        }
                    }
                    Err(error) => log::warn!("could not save live manual notes: {error:#}"),
                }
                match remote_result {
                    Ok(()) if remote_dirty => this.notes_remote_saved = text,
                    Ok(()) => {}
                    Err(error) => {
                        log::warn!("could not sync live manual notes to GetNotic: {error:#}")
                    }
                }
                cx.notify();
            });
        }));
    }

    fn flush_notes(&mut self, cx: &mut Context<Self>) {
        self.save_notes(cx);
        let data = self.data.clone();
        let task = self.notes_save_task.take();
        cx.spawn(async move |_, cx| {
            if let Some(task) = task {
                task.await;
            }
            let _ = data.update(cx, |data, cx| data.stop_recording(cx));
        })
        .detach();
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
        let recording_active = self.data.read(cx).recording.is_active();
        let data_source = self.data.clone();
        let data_target = self.data.clone();
        let source_current = source.clone();
        let target_current = target.clone();
        let source_menu = Button::new("live-source-language")
            .outline()
            .h(metric::CONTROL_HEIGHT)
            .disabled(recording_active)
            .label(i18n::content_language_label(&source))
            .dropdown_menu(move |mut menu, _, _| {
                for (code, label) in i18n::CONTENT_LANGUAGES {
                    let data = data_source.clone();
                    let current = source_current.clone();
                    menu = menu.item(
                        PopupMenuItem::new(getnotic_i18n::tr(label))
                            .checked(code == current)
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| {
                                    data.update_settings(
                                        |s| s.live_source_language = code.into(),
                                        cx,
                                    )
                                });
                            }),
                    );
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        let target_menu = Button::new("live-target-language")
            .outline()
            .h(metric::CONTROL_HEIGHT)
            .disabled(recording_active)
            .label(i18n::content_language_label(&target))
            .dropdown_menu(move |mut menu, _, _| {
                for (code, label) in i18n::CONTENT_LANGUAGES {
                    let data = data_target.clone();
                    let current = target_current.clone();
                    menu = menu.item(
                        PopupMenuItem::new(getnotic_i18n::tr(label))
                            .checked(code == current)
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| {
                                    data.update_settings(
                                        |s| s.live_target_language = code.into(),
                                        cx,
                                    )
                                });
                            }),
                    );
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        h_flex()
            .items_center()
            .gap(px(14.))
            .child(
                Button::new("show-live-hud")
                    .ghost()
                    .small()
                    .border_1()
                    .border_color(e.border)
                    .rounded(px(6.))
                    .h(metric::CONTROL_HEIGHT)
                    .disabled(!recording_active)
                    .text_color(e.text)
                    .icon(ui::icon(Ico::PictureInPicture2, px(14.), e.text))
                    .label(getnotic_i18n::tr("Floating window"))
                    .on_click(move |_, window, cx| {
                        crate::hud::set_visible(true, cx);
                        window.remove_window();
                    }),
            )
            .child(
                h_flex()
                    .h(metric::CONTROL_HEIGHT)
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.body)
                            .child(getnotic_i18n::tr("Translation")),
                    )
                    .child(
                        echo::switch("live-translation", translation, &e)
                            .when(recording_active, |this| this.opacity(0.5))
                            .when(!recording_active, |this| {
                                this.on_click(cx.listener(|this, _, _, cx| {
                                    this.data.update(cx, |data, cx| {
                                        data.update_settings(
                                            |s| s.live_translation = !s.live_translation,
                                            cx,
                                        )
                                    });
                                }))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .id("live-languages")
                    .h(metric::CONTROL_HEIGHT)
                    .items_center()
                    .gap(px(8.))
                    .when(!recording_active, |this| {
                        this.cursor_pointer().hover(|style| style.opacity(0.8))
                    })
                    .when(recording_active, |this| this.opacity(0.5))
                    .child(source_menu)
                    .when(translation, |this| {
                        this.child(
                            div()
                                .text_size(px(12.))
                                .font_family(mono)
                                .text_color(e.muted)
                                .child("→"),
                        )
                        .child(target_menu)
                    }),
            )
            .into_any_element()
    }
}

impl Page for LiveTranscriptionPage {
    fn title(&self, _: &App) -> SharedString {
        getnotic_i18n::tr("Live transcription").into()
    }

    fn leading(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.controls(cx))
    }

    fn toolbar(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(self.utilities(cx))
    }
}

impl Render for LiveTranscriptionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let active_meeting = self.data.read(cx).recording.meeting().cloned();
        if let Some(meeting) = active_meeting {
            if self.notes_meeting != Some(meeting.id) {
                self.notes_meeting = Some(meeting.id);
                let library = self.data.read(cx).library.clone();
                let text = library.notes(&meeting).unwrap_or_default();
                self.notes_saved = text.clone();
                self.notes_remote_saved.clear();
                self.notes
                    .update(cx, |input, cx| input.set_value(text, window, cx));
            }
        } else if self.notes_meeting.is_some() {
            self.notes_meeting = None;
            self.notes_save_task = None;
        }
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
        let (recording, notice, network_notice, lines) = {
            let data = self.data.read(cx);
            let preview = &data.live_preview;
            let notice = match &preview.state {
                LivePreviewState::Failed(message) => Some(message.clone()),
                _ => preview.status.clone(),
            };
            (
                data.recording.is_active(),
                notice,
                preview.network_notice(),
                preview.lines.clone(),
            )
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
                            .child(getnotic_i18n::tr(
                                "Select Start in the top left to begin live transcription",
                            )),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(e.secondary)
                                    .child(getnotic_i18n::tr("Choose an audio input")),
                            )
                            .child(
                                Button::new("live-audio-source")
                                    .outline()
                                    .text_color(e.accent)
                                    .disabled(recording)
                                    .label(match self.data.read(cx).recording_audio_source {
                                        AudioSource::Microphone => {
                                            getnotic_i18n::tr("Microphone only")
                                        }
                                        AudioSource::System => getnotic_i18n::tr("System audio"),
                                        AudioSource::Both => {
                                            getnotic_i18n::tr("Microphone + system audio")
                                        }
                                    })
                                    .dropdown_menu(|mut menu, _, _| {
                                        menu = menu
                                            .item(
                                                PopupMenuItem::new(getnotic_i18n::tr(
                                                    "Microphone only",
                                                ))
                                                .on_click(|_, _, cx| {
                                                    AppData::global(cx).update(cx, |data, cx| {
                                                        data.recording_audio_source =
                                                            AudioSource::Microphone;
                                                        cx.notify();
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(getnotic_i18n::tr(
                                                    "System audio",
                                                ))
                                                .on_click(|_, _, cx| {
                                                    AppData::global(cx).update(cx, |data, cx| {
                                                        data.recording_audio_source =
                                                            AudioSource::System;
                                                        cx.notify();
                                                    });
                                                }),
                                            )
                                            .item(
                                                PopupMenuItem::new(getnotic_i18n::tr(
                                                    "Microphone + system audio",
                                                ))
                                                .on_click(|_, _, cx| {
                                                    AppData::global(cx).update(cx, |data, cx| {
                                                        data.recording_audio_source =
                                                            AudioSource::Both;
                                                        cx.notify();
                                                    });
                                                }),
                                            );
                                        menu
                                    }),
                            ),
                    )
                    .when(
                        self.data.read(cx).recording_audio_source != AudioSource::System,
                        |this| {
                            this.child(
                                h_flex()
                                    .mt(px(8.))
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(e.secondary)
                                            .child(getnotic_i18n::tr("Microphone")),
                                    )
                                    .child(self.microphone_menu(cx)),
                            )
                        },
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
                                .px(px(40.))
                                .py(px(8.))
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
                                                    .child(getnotic_i18n::tr("Transcribing"))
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
                    .size_full(),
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
                                .child(getnotic_i18n::tr("Follow latest transcript"))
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
                .bg(e.page)
                .border_t_1()
                .border_color(e.border)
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
                                .child(getnotic_i18n::tr("Manual notes")),
                        )
                        .child(
                            div()
                                .id("live-notes-minimize")
                                .p(px(4.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(move |style| style.bg(e.nav_hover))
                                .child(ui::icon(Ico::Minimize, px(14.), e.secondary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notes_minimized = true;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div().h(px(190.)).child(
                        div()
                            .mx_0()
                            .h(px(190.))
                            .rounded(px(16.))
                            .bg(e.card)
                            .border_1()
                            .border_color(e.border)
                            .px(px(16.))
                            .py(px(12.))
                            .text_size(px(12.))
                            .child(Textarea::new(&self.notes).appearance(false)),
                    ),
                )
        });

        v_flex()
            .size_full()
            .relative()
            .bg(e.page)
            .when_some(network_notice.filter(|_| recording), |this, notice| {
                this.child(
                    div()
                        .px(px(24.))
                        .py(px(8.))
                        .text_size(ty::SECONDARY)
                        .text_color(e.text)
                        .child(notice),
                )
            })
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
                            .child(getnotic_i18n::tr("Manual notes"))
                            .child(ui::icon(Ico::Expand, px(14.), e.muted))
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
fn pill(id: &'static str, bg: Hsla, fg: Hsla, border: Hsla) -> Stateful<Div> {
    h_flex()
        .id(id)
        .flex_none()
        .min_h(px(32.))
        .px(px(14.))
        .py(px(6.))
        .gap(px(6.))
        .items_center()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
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

/// The pulsing green bar after the line being transcribed.
/// "说话人 N" in EchoMind's colors when the server separates speakers;
/// the local preview only tells the microphone from system audio.
pub(crate) fn live_speaker(line: &getnotic_engine::LiveLine) -> (String, Hsla) {
    let label = line.speaker.trim();
    let digits: String = label.chars().filter(|c| c.is_ascii_digit()).collect();
    match digits.parse::<usize>() {
        Ok(n) if n > 0 => (
            getnotic_i18n::format("Speaker {n}", &[("n", n.to_string())]),
            echo::speaker(n - 1),
        ),
        _ if label.is_empty() || label.eq_ignore_ascii_case("unknown") => (
            getnotic_i18n::format("Speaker {n}", &[("n", "1".into())]),
            echo::speaker(0),
        ),
        _ => (label.to_string(), echo::speaker(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_speaker_uses_neutral_label_without_a_cluster() {
        let mut line = getnotic_engine::LiveLine {
            time: 0.0,
            text: String::new(),
            speaker: String::new(),
            translation: String::new(),
            live: true,
        };
        for (label, number) in [("", "1"), ("unknown", "1"), ("2", "2")] {
            line.speaker = label.into();
            assert_eq!(
                live_speaker(&line).0,
                getnotic_i18n::format("Speaker {n}", &[("n", number.into())])
            );
        }
    }
}
