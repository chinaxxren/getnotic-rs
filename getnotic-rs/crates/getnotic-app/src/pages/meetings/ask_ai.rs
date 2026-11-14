use getnotic_ai::getnotic_api::GetNoticApi;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputEvent;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};

use super::MeetingsPage;
use crate::state::{AppData, AppEvent};
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico};
use std::rc::Rc;

#[derive(Clone)]
struct Message {
    id: i64,
    role: String,
    content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Official(String),
    Local(uuid::Uuid),
}

pub(crate) struct Panel {
    open: bool,
    expanded: bool,
    width: f32,
    target: Option<Target>,
    messages: Vec<Message>,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    loading: bool,
    generation: u64,
    history_before: Option<i64>,
    history_loading: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
    follow_latest: bool,
    copied_answer: Option<usize>,
    retry_question: Option<String>,
    pending_request: Option<uuid::Uuid>,
}

impl Panel {
    pub fn new(window: &mut Window, cx: &mut Context<MeetingsPage>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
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
            pending_request: None,
        }
    }

    fn api() -> Option<GetNoticApi> {
        Some(GetNoticApi::new(
            getnotic_core::config::Config::global().base_url(),
            getnotic_engine::secrets::getnotic_token()?,
        ))
    }

    pub fn open_for(&mut self, id: String, cx: &mut Context<MeetingsPage>) {
        let changed = self.target != Some(Target::Official(id.clone()));
        self.open_target(Target::Official(id.clone()), cx);
        if changed {
            self.load_history(id, None, cx);
        }
    }

    pub fn open_local_for(&mut self, id: uuid::Uuid, cx: &mut Context<MeetingsPage>) {
        let changed = self.target != Some(Target::Local(id));
        self.open_target(Target::Local(id), cx);
        if changed {
            self.load_local_history(id, cx);
        }
    }

    fn open_target(&mut self, target: Target, cx: &mut Context<MeetingsPage>) {
        self.open = true;
        self.expanded = false;
        if self.target.as_ref() != Some(&target) {
            self.target = Some(target);
            self.messages.clear();
            self.history_before = None;
            self.history_loading = false;
            self.loading = false;
            self.pending_request = None;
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
                                    "official_meeting",
                                    &id,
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

    fn load_local_history(&mut self, id: uuid::Uuid, cx: &mut Context<MeetingsPage>) {
        let library = AppData::global(cx).read(cx).library.clone();
        let Ok(Some(session)) = library.ask_session_for_source("local_meeting", &id.to_string())
        else {
            self.messages.clear();
            return;
        };
        self.messages = library
            .ask_messages(session.id)
            .unwrap_or_default()
            .into_iter()
            .map(|message| Message {
                id: 0,
                role: message.role,
                content: message.content,
            })
            .collect();
        self.follow_latest = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn save_local_message(
        &mut self,
        meeting_id: uuid::Uuid,
        role: &str,
        content: &str,
        cx: &mut Context<MeetingsPage>,
    ) -> anyhow::Result<()> {
        let library = AppData::global(cx).read(cx).library.clone();
        let session = library.get_or_create_ask_session_for_source(
            "local_meeting",
            &meeting_id.to_string(),
            "",
        )?;
        library.add_ask_message(session.id, role, content, &[])?;
        Ok(())
    }

    fn start_request(&mut self, question: String, cx: &mut Context<MeetingsPage>) {
        if self.loading {
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        if let Target::Local(meeting_id) = target {
            self.start_local_request(meeting_id, question, cx);
            return;
        }
        let Target::Official(id) = target else {
            unreachable!();
        };
        let Some(api) = Self::api() else { return };
        self.loading = true;
        self.error = None;
        self.retry_question = None;
        let generation = self.generation;
        let retry_question = question.clone();
        let meeting_id = id.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { api.ask_ai(&id, &question) })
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
                        });
                    }
                    Err(err) => {
                        panel.error = Some(format!("{err:#}"));
                        panel.retry_question = Some(retry_question);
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
        if question.is_empty() {
            return;
        }
        let Some(target) = self.target.clone() else {
            return;
        };
        let library = AppData::global(cx).read(cx).library.clone();
        let (source_type, source_id) = match &target {
            Target::Official(id) => ("official_meeting", id.clone()),
            Target::Local(id) => ("local_meeting", id.to_string()),
        };
        let session =
            match library.get_or_create_ask_session_for_source(source_type, &source_id, "") {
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
        });
        self.start_request(question, cx);
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<MeetingsPage>) {
        let Some(question) = self.retry_question.clone() else {
            return;
        };
        self.start_request(question, cx);
        cx.notify();
    }

    fn start_local_request(
        &mut self,
        meeting_id: uuid::Uuid,
        question: String,
        cx: &mut Context<MeetingsPage>,
    ) {
        self.loading = true;
        self.error = None;
        self.retry_question = None;
        let request_id = uuid::Uuid::new_v4();
        self.pending_request = Some(request_id);
        let history = self
            .messages
            .iter()
            .take(self.messages.len().saturating_sub(1))
            .map(|message| (message.role.clone(), message.content.clone()))
            .collect();
        AppData::global(cx).update(cx, |data, cx| {
            data.request(
                AppEvent::AskMeeting {
                    meeting_id,
                    request_id,
                    question,
                    history,
                    answer_language: getnotic_i18n::current().code.into(),
                },
                cx,
            );
        });
        cx.notify();
    }

    pub fn apply_results(
        &mut self,
        results: Vec<(uuid::Uuid, Result<String, String>)>,
        cx: &mut Context<MeetingsPage>,
    ) {
        for (request_id, result) in results {
            if self.pending_request != Some(request_id) {
                continue;
            }
            self.pending_request = None;
            self.loading = false;
            match result {
                Ok(answer) => {
                    if let Some(Target::Local(meeting_id)) = self.target.clone() {
                        if let Err(error) =
                            self.save_local_message(meeting_id, "assistant", &answer, cx)
                        {
                            self.error = Some(format!("Could not save Ask AI answer: {error:#}"));
                        }
                    }
                    self.messages.push(Message {
                        id: 0,
                        role: "assistant".into(),
                        content: answer,
                    });
                }
                Err(error) => {
                    self.error = Some(error);
                    self.retry_question = self
                        .messages
                        .last()
                        .filter(|message| message.role == "user")
                        .map(|message| message.content.clone());
                }
            }
            self.follow_latest = true;
            self.scroll.scroll_to_bottom();
            cx.notify();
        }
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
                            .gap(px(12.))
                            .px(px(14.))
                            .py(px(14.))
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
                                h_flex().w_full().justify_end().child(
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
                                        .text_color(if self.copied_answer == Some(message_index) {
                                            lb.accent_text
                                        } else {
                                            lb.text_secondary
                                        })
                                        .tooltip(if self.copied_answer == Some(message_index) {
                                            getnotic_i18n::tr("Copied")
                                        } else {
                                            getnotic_i18n::tr("Copy answer")
                                        })
                                        .on_click(cx.listener(move |page, _, _, cx| {
                                            cx.write_to_clipboard(
                                                gpui_kit::ClipboardItem::new_string(text.clone()),
                                            );
                                            page.ask_ai.copied_answer = Some(message_index);
                                            cx.notify();
                                        })),
                                ),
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
            .child(
                h_flex()
                    .h(px(48.))
                    .flex_none()
                    .px(px(16.))
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(lb.separator)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(lb.text)
                            .child(getnotic_i18n::tr("Ask AI")),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .child(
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
                            )
                            .child(
                                Button::new("ask-ai-width")
                                    .ghost()
                                    .label(if self.width < 600. {
                                        getnotic_i18n::tr("Widen")
                                    } else {
                                        getnotic_i18n::tr("Narrow")
                                    })
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.ask_ai.width =
                                            if page.ask_ai.width < 600. { 720. } else { 420. };
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("ask-ai-close")
                                    .ghost()
                                    .label(getnotic_i18n::tr("Close"))
                                    .on_click(cx.listener(|page, _, _, cx| {
                                        page.ask_ai.open = false;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .id("ask-ai-messages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .vertical_scrollbar(&self.scroll)
                    .on_scroll_wheel(cx.listener(|page, _, _, cx| {
                        let offset = page.ask_ai.scroll.offset();
                        let max = page.ask_ai.scroll.max_offset();
                        page.ask_ai.follow_latest = max.y + offset.y < px(96.);
                        if offset.y.abs() < px(96.) && !page.ask_ai.history_loading {
                            if let (Some(before), Some(Target::Official(id))) =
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
                            .h(px(52.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(lb.separator)
                            .bg(lb.chip_fill)
                            .child(
                                Input::new(&self.input)
                                    .appearance(false)
                                    .text_size(ty::BODY),
                            ),
                    )
                    .child(
                        Button::new("ask-ai-send")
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
            self.pending_request = None;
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
