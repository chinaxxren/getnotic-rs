use getnotic_ai::getnotic_api::GetNoticApi;
use getnotic_core::MeetingBookmark;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, ScrollHandle, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};

use super::MeetingsPage;
use crate::pages::ask::{bookmark_preview, bookmark_question, bookmark_text};
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico};
use std::rc::Rc;

#[derive(Clone)]
struct Message {
    id: i64,
    role: String,
    content: String,
    created_at: Option<f64>,
}

pub(crate) struct Panel {
    open: bool,
    expanded: bool,
    width: f32,
    target: Option<String>,
    messages: Vec<Message>,
    input: Entity<TextareaState>,
    bookmarks: Option<Vec<MeetingBookmark>>,
    scroll: ScrollHandle,
    loading: bool,
    generation: u64,
    history_before: Option<i64>,
    history_loading: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
    follow_latest: bool,
    copied_answer: Option<usize>,
    retry_question: Option<(String, String)>,
}

impl Panel {
    pub fn new(window: &mut Window, cx: &mut Context<MeetingsPage>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(3)
                .submit_on_enter(true)
                .placeholder(getnotic_i18n::tr("Ask questions about this meeting only"))
        });
        let subscriptions =
            vec![
                cx.subscribe_in(&input, window, |page, input, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { shift: false, .. })
                        && !input.read(cx).value().trim().is_empty()
                    {
                        page.ask_ai.send(window, cx);
                    }
                }),
            ];
        Self {
            open: false,
            expanded: false,
            width: 420.,
            target: None,
            messages: Vec::new(),
            input,
            bookmarks: None,
            scroll: ScrollHandle::new(),
            loading: false,
            generation: 0,
            history_before: None,
            history_loading: false,
            error: None,
            _subscriptions: subscriptions,
            follow_latest: true,
            copied_answer: None,
            retry_question: None,
        }
    }

    fn api() -> Option<GetNoticApi> {
        Some(GetNoticApi::new(
            getnotic_core::config::Config::global().base_url(),
            getnotic_engine::secrets::getnotic_token()?,
        ))
    }

    pub fn open_for(
        &mut self,
        id: String,
        bookmarks: Vec<MeetingBookmark>,
        window: &mut Window,
        cx: &mut Context<MeetingsPage>,
    ) {
        let changed = self.target.as_ref() != Some(&id);
        self.open_target(id.clone(), cx);
        if changed {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.bookmarks = None;
            self.load_history(id, None, cx);
        }
        if !bookmarks.is_empty() {
            let question = bookmark_question(&self.input.read(cx).value());
            self.input
                .update(cx, |input, cx| input.set_value(question, window, cx));
            self.bookmarks = Some(bookmarks);
        }
        self.input.focus_handle(cx).focus(window, cx);
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.bookmarks = None;
    }

    fn open_target(&mut self, target: String, cx: &mut Context<MeetingsPage>) {
        self.open = true;
        self.expanded = false;
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.messages.clear();
            self.history_before = None;
            self.history_loading = false;
            self.loading = false;
            self.generation = self.generation.wrapping_add(1);
            self.error = None;
            self.retry_question = None;
        }
        cx.notify();
    }

    fn load_history(&mut self, id: String, before: Option<i64>, cx: &mut Context<MeetingsPage>) {
        let Some(api) = Self::api() else { return };
        let generation = self.generation;
        let request_id = id.clone();
        self.history_loading = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api.ask_ai_history(&request_id, 10, before) })
                .await;
            let _ = this.update(cx, |page, cx| {
                let panel = &mut page.ask_ai;
                if panel.generation != generation {
                    return;
                }
                let loading_earlier = before.is_some();
                let was_following = panel.follow_latest;
                panel.history_loading = false;
                match result {
                    Ok(history) => {
                        let library = AppData::global(cx).read(cx).library.clone();
                        if let Ok(session) = library.get_or_create_ask_session_for_source(
                            "official_meeting",
                            &id,
                            "",
                        ) {
                            for message in &history.messages {
                                let _ = library.upsert_external_ask_message(
                                    session.id,
                                    ("official_meeting", &id),
                                    &message.id.to_string(),
                                    &message.role,
                                    &message.content,
                                    message.created_at as f64,
                                );
                            }
                        }
                        let messages = history
                            .messages
                            .into_iter()
                            .map(|m| Message {
                                id: m.id,
                                role: m.role,
                                content: m.content,
                                created_at: Some(m.created_at as f64),
                            })
                            .collect::<Vec<_>>();
                        if before.is_some() {
                            panel.messages.splice(0..0, messages);
                        } else {
                            panel.messages = messages;
                        }
                        panel.history_before = history
                            .has_earlier
                            .then_some(history.next_before_id)
                            .flatten();
                    }
                    Err(err) => panel.error = Some(format!("{err:#}")),
                }
                if !loading_earlier {
                    panel.follow_latest = true;
                    panel.scroll.scroll_to_bottom();
                } else if was_following {
                    panel.scroll.scroll_to_bottom();
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_request(&mut self, question: String, context: String, cx: &mut Context<MeetingsPage>) {
        if self.loading {
            return;
        }
        let Some(id) = self.target.clone() else {
            return;
        };
        let Some(api) = Self::api() else {
            self.error = Some(getnotic_i18n::tr("Sign in to view official meetings").into());
            self.retry_question = Some((question, context));
            return;
        };
        self.loading = true;
        self.error = None;
        self.retry_question = None;
        let generation = self.generation;
        let meeting_id = id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    api.ask_ai(&id, &question, &context)
                        .map_err(|err| (err, question, context))
                })
                .await;
            let _ = this.update(cx, |page, cx| {
                let panel = &mut page.ask_ai;
                if panel.generation != generation {
                    return;
                }
                panel.loading = false;
                let reload_history = result.is_ok();
                match result {
                    Ok(answer) => {
                        let library = AppData::global(cx).read(cx).library.clone();
                        if let Ok(Some(session)) =
                            library.ask_session_for_source("official_meeting", &meeting_id)
                        {
                            if let Err(error) =
                                library.add_ask_message(session.id, "assistant", &answer, &[])
                            {
                                panel.error =
                                    Some(format!("Could not save Ask AI answer: {error:#}"));
                            }
                        }
                        panel.messages.push(Message {
                            id: 0,
                            role: "assistant".into(),
                            content: answer,
                            created_at: Some(getnotic_core::time::to_epoch(chrono::Utc::now())),
                        });
                    }
                    Err((err, question, context)) => {
                        panel.error = Some(format!("{err:#}"));
                        panel.retry_question = Some((question, context));
                    }
                }
                panel.follow_latest = true;
                panel.scroll.scroll_to_bottom();
                if reload_history {
                    panel.load_history(meeting_id, None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<MeetingsPage>) {
        if self.loading {
            return;
        }
        if self.target.is_none() {
            return;
        }
        let question = self.input.read(cx).value().trim().to_string();
        let context = bookmark_text(self.bookmarks.as_deref().unwrap_or_default());
        if question.is_empty() || (self.bookmarks.is_some() && context.trim().is_empty()) {
            return;
        }
        if question.chars().count() > 2000 || context.chars().count() > 120_000 {
            AppData::global(cx).update(cx, |data, cx| {
                data.show_error(
                    getnotic_i18n::tr(
                        "Limit your question to 2,000 characters and excerpts to 120,000.",
                    )
                    .to_string(),
                    cx,
                )
            });
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        let library = AppData::global(cx).read(cx).library.clone();
        let session =
            match library.get_or_create_ask_session_for_source("official_meeting", &target, "") {
                Ok(session) => session,
                Err(error) => {
                    self.error = Some(format!("Could not save Ask AI history: {error:#}"));
                    cx.notify();
                    return;
                }
            };
        if let Err(error) = library.add_ask_message(session.id, "user", &question, &[]) {
            self.error = Some(format!("Could not save Ask AI question: {error:#}"));
            cx.notify();
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.messages.push(Message {
            id: 0,
            role: "user".into(),
            content: question.clone(),
            created_at: None,
        });
        self.bookmarks = None;
        self.start_request(question, context, cx);
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<MeetingsPage>) {
        let Some((question, context)) = self.retry_question.take() else {
            return;
        };
        self.start_request(question, context, cx);
        cx.notify();
    }

    pub fn render(&mut self, cx: &mut Context<MeetingsPage>) -> Option<AnyElement> {
        if !self.open {
            return None;
        }
        let lb = cx.lb().clone();
        let width = px(self.width);
        let can_retry = self.retry_question.is_some() && !self.loading;
        let messages = self
            .messages
            .iter()
            .enumerate()
            .map(|(message_index, message)| {
                let assistant = message.role == "assistant";
                let text = message.content.clone();
                if assistant {
                    let answer = ui::answer_text::parse(&text);
                    let on_citation: ui::answer_text::CiteHandler = Rc::new(|_, _, _| {});
                    v_flex().w_full().gap(px(6.)).mb(px(10.)).child(
                        v_flex()
                            .w_full()
                            .gap(px(6.))
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(lb.accent_wash)
                            .child(ui::answer_text::render(
                                ("meeting-ask-ai-answer", message.id.max(0) as u64),
                                &answer,
                                ui::answer_text::AnswerStyle::editorial(cx),
                                on_citation,
                                cx,
                            ))
                            .child(
                                h_flex()
                                    .w_full()
                                    .justify_end()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        Button::new(format!("ask-ai-copy-{}", message_index))
                                            .ghost()
                                            .small()
                                            .icon(ui::violet_icon(
                                                if self.copied_answer == Some(message_index) {
                                                    Ico::Check
                                                } else {
                                                    Ico::Copy
                                                },
                                            ))
                                            .text_color(
                                                if self.copied_answer == Some(message_index) {
                                                    lb.accent_text
                                                } else {
                                                    lb.text_secondary
                                                },
                                            )
                                            .tooltip(if self.copied_answer == Some(message_index) {
                                                getnotic_i18n::tr("Copied")
                                            } else {
                                                getnotic_i18n::tr("Copy answer")
                                            })
                                            .on_click(cx.listener(move |page, _, _, cx| {
                                                cx.write_to_clipboard(
                                                    gpui_kit::ClipboardItem::new_string(
                                                        text.clone(),
                                                    ),
                                                );
                                                page.ask_ai.copied_answer = Some(message_index);
                                                cx.notify();
                                            })),
                                    )
                                    .children(ui::answer_timestamp(message.created_at, cx)),
                            ),
                    )
                } else {
                    h_flex().w_full().justify_end().mb(px(10.)).child(
                        div()
                            .max_w(px(440.))
                            .px(px(14.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(lb.chip_fill)
                            .text_size(ty::BODY)
                            .line_height(px(22.))
                            .text_color(lb.accent_text)
                            .child(text),
                    )
                }
            });
        let panel = v_flex()
            .h_full()
            .when(!self.expanded, |this| this.w(width))
            .when(self.expanded, |this| this.w_full())
            .flex_none()
            .border_l_1()
            .border_color(lb.separator)
            .bg(lb.window)
            .child(crate::pages::ask::side_header(
                cx,
                [
                    Button::new("ask-ai-expand")
                        .ghost()
                        .label(if self.expanded {
                            getnotic_i18n::tr("Restore")
                        } else {
                            getnotic_i18n::tr("Expand")
                        })
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.ask_ai.expanded = !page.ask_ai.expanded;
                            cx.notify();
                        })),
                    Button::new("ask-ai-width")
                        .ghost()
                        .label(if self.width < 600. {
                            getnotic_i18n::tr("Widen")
                        } else {
                            getnotic_i18n::tr("Narrow")
                        })
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.ask_ai.width = if page.ask_ai.width < 600. { 720. } else { 420. };
                            cx.notify();
                        })),
                    Button::new("ask-ai-close")
                        .ghost()
                        .label(getnotic_i18n::tr("Close"))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.ask_ai.close();
                            cx.notify();
                        })),
                ],
            ))
            .child(
                div()
                    .id("ask-ai-messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .vertical_scrollbar(&self.scroll)
                    .on_scroll(cx.listener(|page, _, _, cx| {
                        let offset = page.ask_ai.scroll.offset();
                        let max = page.ask_ai.scroll.max_offset();
                        page.ask_ai.follow_latest = max.y + offset.y < px(96.);
                        if offset.y.abs() < px(96.) && !page.ask_ai.history_loading {
                            if let (Some(before), Some(id)) =
                                (page.ask_ai.history_before, page.ask_ai.target.clone())
                            {
                                page.ask_ai.load_history(id, Some(before), cx);
                            }
                        }
                        cx.notify();
                    }))
                    .p(px(16.))
                    .gap(px(14.))
                    .children(messages)
                    .when(self.loading, |this| {
                        this.child(
                            div()
                                .w_full()
                                .px(px(14.))
                                .py(px(14.))
                                .rounded(px(8.))
                                .bg(lb.accent_wash)
                                .text_color(lb.text_secondary)
                                .child(getnotic_i18n::tr("Generating\u{2026}")),
                        )
                    })
                    .when_some(self.error.as_ref(), |this, error| {
                        this.child(
                            h_flex()
                                .w_full()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .px(px(14.))
                                .py(px(12.))
                                .rounded(px(8.))
                                .bg(lb.attention_text.opacity(0.12))
                                .text_color(lb.attention_text)
                                .child(div().flex_1().child(error.clone()))
                                .when(can_retry, |this| {
                                    this.child(
                                        Button::new("ask-ai-retry")
                                            .outline()
                                            .min_w(px(72.))
                                            .label(getnotic_i18n::tr("Retry"))
                                            .on_click(cx.listener(|page, _, _, cx| {
                                                page.ask_ai.retry(cx);
                                            })),
                                    )
                                }),
                        )
                    }),
            )
            .when_some(self.bookmarks.as_ref(), |panel, bookmarks| {
                panel.child(bookmark_preview(
                    bookmarks,
                    |page, id| {
                        if let Some(items) = &mut page.ask_ai.bookmarks {
                            items.retain(|item| item.id != id);
                        }
                    },
                    cx,
                ))
            })
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(lb.separator)
                    .p(px(12.))
                    .items_stretch()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(88.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(lb.separator)
                            .bg(lb.chip_fill)
                            .child(
                                Textarea::new(&self.input)
                                    .size_full()
                                    .appearance(false)
                                    .text_size(ty::BODY),
                            ),
                    )
                    .child(
                        Button::new("ask-ai-send")
                            .disabled(
                                !self.loading && self.bookmarks.as_ref().is_some_and(Vec::is_empty),
                            )
                            .outline()
                            .h(px(52.))
                            .min_w(px(112.))
                            .icon(ui::violet_icon(if self.loading {
                                Ico::CircleStop
                            } else {
                                Ico::CircleArrowUp
                            }))
                            .label(if self.loading {
                                getnotic_i18n::tr("Stop")
                            } else {
                                getnotic_i18n::tr("Send")
                            })
                            .text_color(lb.text)
                            .on_click(cx.listener(|page, _, window, cx| {
                                if page.ask_ai.loading {
                                    page.ask_ai.stop(cx);
                                } else {
                                    page.ask_ai.send(window, cx);
                                }
                            })),
                    ),
            )
            .into_any_element();
        Some(panel)
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    pub fn stop(&mut self, cx: &mut Context<MeetingsPage>) {
        if self.loading {
            self.loading = false;
            self.generation = self.generation.wrapping_add(1);
            cx.notify();
        }
    }
}

fn v_flex() -> gpui_kit::Div {
    div().flex().flex_col()
}
fn h_flex() -> gpui_kit::Div {
    div().flex()
}
