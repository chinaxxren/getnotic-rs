//! The meeting detail page in EchoMind's layout: the transcript, translation
//! and bilingual modes, the Apple Notes style summary and the mind map.

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use getnotic_core::ActionStatus;

use getnotic_ai::getnotic_summary::MindmapNode;

use super::MeetingsPage;
use super::model::MeetingDoc;
use super::official::Load;
use crate::i18n::h_flex;
use crate::ui::{self, Ico, echo};

/// Index of 转录 in [`echo::DETAIL_TABS`]; 翻译 and 转录和翻译 follow it.
pub(super) const TAB_TRANSCRIPT: usize = 0;

impl MeetingsPage {
    /// 转录 / 翻译 / 转录和翻译: one block per speaker turn.
    pub(super) fn render_echo_transcript(
        &self,
        doc: &MeetingDoc,
        mode: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        // (start, speaker name, speaker color, text, translation) per turn.
        // An official meeting shows the server's transcript and translations,
        // as the web meeting page reads them (`/api/meetings/{id}/download`).
        let (turns, server_error) = match &self.official.transcript {
            super::official::Load::Ready(items) if !items.is_empty() => (server_turns(items), None),
            super::official::Load::Loading => {
                return empty("正在同步转录…", cx);
            }
            super::official::Load::Failed(message) => (local_turns(doc), Some(message.clone())),
            _ => (local_turns(doc), None),
        };
        if turns.is_empty() {
            return empty("暂无转录内容", cx);
        }
        let has_translations = turns.iter().any(|t| !t.4.is_empty());
        let items: Vec<AnyElement> = turns
            .into_iter()
            .enumerate()
            .map(|(ix, (start, name, color, text, translated))| {
                // 翻译 shows the translation in place of the original when
                // there is one; 转录和翻译 shows it below.
                let (primary, secondary) = match mode {
                    1 if !translated.is_empty() => (translated, None),
                    2 if !translated.is_empty() => (text, Some(translated)),
                    _ => (text, None),
                };
                v_flex()
                    .gap(px(2.))
                    .pb(px(10.))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(echo::speaker(color))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .id(("echo-stamp", ix))
                                    .text_size(px(11.5))
                                    .font_family(mono.clone())
                                    .text_color(e.muted)
                                    .cursor_pointer()
                                    .hover(|style| style.underline())
                                    .child(getnotic_core::time::timer(start))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.focus_at = Some(start);
                                        if this.player.is_some() {
                                            this.play_from(start, cx);
                                        }
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .line_height(px(21.))
                            .text_color(e.transcript)
                            .child(primary),
                    )
                    .when_some(secondary, |this, translated| {
                        this.child(
                            div()
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .text_color(e.secondary)
                                .child(translated),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        v_flex()
            .gap(px(10.))
            // The server copy could not be loaded: say why, then show the
            // transcript kept on this computer.
            .when_some(server_error, |this, message| {
                this.child(
                    h_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(e.well)
                        .text_size(px(12.))
                        .text_color(e.secondary)
                        .child(ui::icon(Ico::TriangleAlert, px(14.), e.secondary))
                        .child(format!("{message}，暂时显示本机保存的转录。")),
                )
            })
            .when(mode != TAB_TRANSCRIPT && !has_translations, |this| {
                // No translation for this meeting: say so instead of showing nothing.
                this.child(
                    h_flex()
                        .gap(px(8.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .bg(e.well)
                        .text_size(px(12.))
                        .text_color(e.secondary)
                        .child(ui::icon(Ico::Languages, px(14.), e.secondary))
                        .child("这场会议还没有译文，暂时显示原文。"),
                )
            })
            .children(items)
            .into_any_element()
    }

    /// 会议总结: 核心摘要, 决议事项 and 待办任务 with round checkboxes.
    pub(super) fn render_echo_summary(&self, doc: &MeetingDoc, cx: &mut Context<Self>) -> AnyElement {
        // An official meeting shows the summary the server writes after the
        // recording (`useMeetingSummaryGenerate.ts`), never a local one.
        // 手动总结 opens from the ⋯ menu (`open_template_dialog`).
        let official = match &self.official.summary {
            Load::Off => None,
            Load::Loading => Some(notice("正在生成总结…", cx)),
            Load::Empty => Some(empty("会议总结尚未生成", cx)),
            Load::Failed(message) => Some(notice_owned(format!("总结生成失败：{message}"), cx)),
            Load::Ready(markdown) => Some(markdown_view(markdown, cx)),
        };
        if let Some(content) = official {
            return v_flex()
                .gap(px(20.))
                .when_some(self.manual_error(), |this, text| {
                    this.child(notice_owned(text, cx))
                })
                .child(content)
                .into_any_element();
        }
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        let mut brief: Vec<String> = doc.recap.clone();
        if brief.is_empty()
            && let Some(first) = doc
                .summary_body
                .split("\n\n")
                .map(str::trim)
                .find(|p| !p.is_empty() && !p.starts_with('#'))
        {
            brief.push(first.to_string());
        }
        if brief.is_empty() && doc.decisions.is_empty() && doc.actions.is_empty() {
            return empty("会议总结尚未生成", cx);
        }
        let heading = |text: &'static str| {
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .font_family(mono.clone())
                .text_color(e.muted)
                .child(text)
        };
        let section = || {
            v_flex()
                .gap(px(12.))
                .pt(px(16.))
                .border_t_1()
                .border_color(e.border)
        };
        let orange = echo::hex(0xFF9500);
        let actions: Vec<AnyElement> = doc
            .actions
            .iter()
            .enumerate()
            .map(|(ix, action)| {
                let done = matches!(action.status, ActionStatus::Done);
                let id = action.id.clone();
                let owner = action
                    .owner_label
                    .clone()
                    .or_else(|| action.owner.clone())
                    .unwrap_or_default();
                h_flex()
                    .id(("echo-action", ix))
                    .gap(px(12.))
                    .py(px(4.))
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .size(px(16.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .when(done, |this| {
                                this.bg(orange)
                                    .border_color(orange)
                                    .child(ui::icon(Ico::Check, px(11.), echo::hex(0xFFFFFF)))
                            })
                            .when(!done, |this| this.border_color(e.control_border)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(14.))
                            .when(done, |this| this.line_through().text_color(e.muted))
                            .when(!done, |this| this.text_color(e.transcript))
                            .child(action.text.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_family(mono.clone())
                            .text_color(e.muted)
                            .child(owner),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let status = if done { ActionStatus::Open } else { ActionStatus::Done };
                        this.set_action_status(id.clone(), status, cx);
                    }))
                    .into_any_element()
            })
            .collect();

        v_flex()
            .gap(px(32.))
            .when(!brief.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap(px(8.))
                        .child(heading(localized_heading("核心摘要", "Executive Brief")))
                        .children(brief.into_iter().map(|point| {
                            div()
                                .text_size(px(15.))
                                .line_height(px(25.))
                                .text_color(e.transcript)
                                .child(point)
                        })),
                )
            })
            .when(!doc.decisions.is_empty(), |this| {
                this.child(
                    section()
                        .child(heading(localized_heading("决议事项", "Key Decisions")))
                        .children(doc.decisions.iter().map(|decision| {
                            h_flex()
                                .gap(px(8.))
                                .items_start()
                                .text_size(px(14.))
                                .text_color(e.body)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_family(mono.clone())
                                        .text_color(e.muted)
                                        .child("•"),
                                )
                                .child(div().flex_1().min_w_0().child(decision.text.clone()))
                        })),
                )
            })
            .when(!actions.is_empty(), |this| {
                this.child(
                    section()
                        .child(heading(localized_heading("待办任务", "Action Checklist")))
                        .child(v_flex().gap(px(8.)).children(actions)),
                )
            })
            .into_any_element()
    }

    /// 思维导图: the server's mind map for an official meeting, read or
    /// generated after its summary (`MeetingRightMindmapTab.tsx`).
    pub(super) fn render_echo_mindmap(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.official.mindmap {
            Load::Loading => notice("正在生成思维导图…", cx),
            Load::Failed(message) => notice_owned(format!("思维导图生成失败：{message}"), cx),
            Load::Ready(root) => match self.official.mindmap_graph.clone() {
                Some(graph) => div()
                    .size_full()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(echo::echo(cx).border)
                    .child(graph)
                    .into_any_element(),
                None => {
                    let e = echo::echo(cx);
                    v_flex().gap(px(6.)).child(mindmap_node(root, 0, &e)).into_any_element()
                }
            },
            Load::Off | Load::Empty => empty("这场会议还没有思维导图", cx),
        }
    }
}

fn localized_heading(chinese: &'static str, english: &'static str) -> &'static str {
    if getnotic_i18n::current().code.starts_with("zh") {
        chinese
    } else {
        english
    }
}

/// One mind map branch: the root as a title, each level indented under a
/// left rule in the speaker colors.
fn mindmap_node(node: &MindmapNode, depth: usize, e: &echo::Echo) -> AnyElement {
    let color = echo::speaker(depth.saturating_sub(1));
    let label = (!node.text.is_empty()).then(|| {
        div()
            .text_size(px(if depth == 0 { 16. } else { 14. }))
            .font_weight(if depth <= 1 { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
            .text_color(if depth == 0 { e.text } else { e.transcript })
            .child(node.text.clone())
    });
    v_flex()
        .gap(px(6.))
        .children(label)
        .when(!node.children.is_empty(), |this| {
            this.child(
                v_flex()
                    .gap(px(6.))
                    .ml(px(if node.text.is_empty() { 0. } else { 12. }))
                    .pl(px(12.))
                    .when(depth > 0, |this| this.border_l_2().border_color(color.opacity(0.5)))
                    .children(node.children.iter().map(|child| mindmap_node(child, depth + 1, e))),
            )
        })
        .into_any_element()
}

/// A server summary in Markdown: headings, list items and paragraphs.
fn markdown_view(markdown: &str, cx: &App) -> AnyElement {
    let e = echo::echo(cx);
    v_flex()
        .gap(px(10.))
        .children(markdown.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).map(|line| {
            let text = line.trim_start();
            if let Some(rest) = text.strip_prefix('#') {
                let level = 1 + rest.chars().take_while(|c| *c == '#').count();
                div()
                    .pt(px(if level <= 2 { 12. } else { 6. }))
                    .text_size(px(if level == 1 { 18. } else if level == 2 { 15. } else { 14. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(e.text)
                    .child(rest.trim_start_matches('#').trim().replace("**", ""))
            } else if let Some(item) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
                let indent = line.chars().take_while(|c| c.is_whitespace()).count() / 2;
                div()
                    .pl(px(12. + 16. * indent as f32))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .text_color(e.transcript)
                    .child(format!("• {}", item.replace("**", "")))
            } else {
                div()
                    .text_size(px(14.))
                    .line_height(px(23.))
                    .text_color(e.transcript)
                    .child(text.replace("**", ""))
            }
        }))
        .into_any_element()
}

fn notice(text: &'static str, cx: &App) -> AnyElement {
    notice_owned(text.to_string(), cx)
}

/// A muted centered line for loading and failure states.
fn notice_owned(text: String, cx: &App) -> AnyElement {
    let e = echo::echo(cx);
    v_flex()
        .py(px(96.))
        .items_center()
        .gap(px(8.))
        .child(ui::icon(Ico::Sparkles, px(28.), e.muted))
        .child(div().text_size(px(13.)).text_color(e.secondary).child(text))
        .into_any_element()
}

/// Appends one transcript row to a turn, with a space only between Latin text.
/// (start, speaker name, speaker color, text, translation) for one turn.
type Turn = (f64, gpui_kit::SharedString, usize, String, String);

/// Turns from the server transcript; speakers are colored in the order
/// they first speak, like the web meeting page.
fn server_turns(items: &[getnotic_ai::getnotic_transcript::TranscriptItem]) -> Vec<Turn> {
    let mut speakers: Vec<String> = Vec::new();
    items
        .iter()
        .map(|item| {
            let key = item.speaker.trim().to_lowercase();
            let color = match speakers.iter().position(|s| *s == key) {
                Some(ix) => ix,
                None => {
                    speakers.push(key);
                    speakers.len() - 1
                }
            };
            let name = super::model::display_label(&item.speaker, false);
            (item.start, name.into(), color, item.text.clone(), item.translation.clone())
        })
        .collect()
}

/// Turns from the local transcript, with live translations saved beside it
/// matched to the turn they fall in by start time.
fn local_turns(doc: &MeetingDoc) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for row in &doc.rows {
        match turns.last_mut() {
            Some(last) if !row.begins_turn => join_text(&mut last.3, &row.text),
            _ => turns.push((row.start, row.name.clone(), row.color, row.text.to_string(), String::new())),
        }
    }
    let saved = doc
        .transcript
        .as_ref()
        .map(|t| t.translations.clone())
        .unwrap_or_default();
    let starts: Vec<f64> = turns.iter().map(|t| t.0).collect();
    for (ix, turn) in turns.iter_mut().enumerate() {
        let from = starts[ix];
        let until = starts.get(ix + 1).copied().unwrap_or(f64::INFINITY);
        for item in saved.iter().filter(|t| {
            (t.start >= from - 0.5 && t.start < until - 0.5) || (ix == 0 && t.start < from)
        }) {
            join_text(&mut turn.4, &item.text);
        }
    }
    turns
}

fn join_text(into: &mut String, next: &str) {
    let next = next.trim();
    if next.is_empty() {
        return;
    }
    let spaced = into
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric() || c.is_ascii_punctuation())
        && next.starts_with(|c: char| c.is_ascii());
    if spaced {
        into.push(' ');
    }
    into.push_str(next);
}

fn empty(text: &'static str, cx: &App) -> AnyElement {
    let e = echo::echo(cx);
    v_flex()
        .py(px(96.))
        .items_center()
        .gap(px(8.))
        .child(ui::icon(Ico::FileText, px(32.), e.muted))
        .child(div().text_size(px(12.)).text_color(e.muted).child(text))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::join_text;

    #[test]
    fn joins_chinese_without_spaces_and_latin_with_one() {
        let mut zh = String::from("参见剑圣大人，");
        join_text(&mut zh, "不好。");
        assert_eq!(zh, "参见剑圣大人，不好。");
        let mut en = String::from("Hello,");
        join_text(&mut en, "world");
        assert_eq!(en, "Hello, world");
    }
}
