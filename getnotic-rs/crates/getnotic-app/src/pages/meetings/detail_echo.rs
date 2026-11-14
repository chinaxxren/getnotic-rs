//! The meeting detail page in EchoMind's layout: the transcript, translation
//! and bilingual modes, the Apple Notes style summary and the mind map.

use std::collections::HashMap;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use getnotic_ai::getnotic_summary::MindmapNode;

use super::MeetingsPage;
use super::model::MeetingDoc;
use super::official::Load;
use crate::i18n::h_flex;
use crate::ui::{self, Ico, echo};

impl MeetingsPage {
    /// Plain text and Markdown for the selected transcript or summary tab.
    pub(super) fn selected_tab_content(&self) -> Option<(String, String)> {
        let doc = self.doc.as_ref()?;
        if self.tab == crate::state::MeetingTab::Review {
            return None;
        }

        match self.shown_tab() {
            mode @ 0..=2 => {
                let turns = match &self.official.transcript {
                    Load::Loading => return None,
                    Load::Ready(items) if !items.is_empty() => server_turns(items),
                    _ => local_turns(doc),
                };
                transcript_tab_content(&turns, mode)
            }
            4 => match &self.official.summary {
                Load::Loading | Load::Generating | Load::Empty | Load::Failed(_) => None,
                Load::Ready(markdown) => Some(summary_content(markdown)),
                Load::Off => local_summary_content(doc),
            },
            3 => {
                let notes = match &self.official.manual_notes {
                    Load::Ready(text) => text.clone(),
                    Load::Empty => String::new(),
                    _ => doc.notes.clone(),
                };
                Some((notes.clone(), notes))
            }
            _ => None,
        }
    }

    pub(super) fn selected_search_segments(&self) -> Vec<String> {
        let Some(doc) = self.doc.as_ref() else {
            return Vec::new();
        };
        if self.tab == crate::state::MeetingTab::Review {
            return Vec::new();
        }
        match self.shown_tab() {
            mode @ 0..=2 => {
                let turns = match &self.official.transcript {
                    Load::Ready(items) if !items.is_empty() => server_turns(items),
                    Load::Loading => return Vec::new(),
                    _ => local_turns(doc),
                };
                transcript_search_segments(&turns, mode)
            }
            4 => match &self.official.summary {
                Load::Ready(markdown) => markdown_visible_lines(markdown)
                    .into_iter()
                    .map(|(line, _, _, _)| line)
                    .collect(),
                Load::Loading | Load::Generating | Load::Empty | Load::Failed(_) => Vec::new(),
                Load::Off => local_summary_search_segments(doc),
            },
            3 => match &self.official.manual_notes {
                Load::Ready(text) if !text.trim().is_empty() => vec![text.clone()],
                Load::Empty => Vec::new(),
                Load::Loading => Vec::new(),
                _ if !doc.notes.trim().is_empty() => vec![doc.notes.clone()],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    pub(super) fn render_manual_notes(
        &self,
        doc: &MeetingDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let e = echo::echo(cx);
        let notes = match &self.official.manual_notes {
            Load::Ready(text) => text.as_str(),
            Load::Empty => "",
            _ => doc.notes.as_str(),
        };
        if notes.trim().is_empty() {
            return empty(getnotic_i18n::tr("No manual notes"), cx);
        }
        div()
            .w_full()
            .text_size(px(15.))
            .line_height(px(24.))
            .text_color(e.transcript)
            .child(notes.to_string())
            .into_any_element()
    }

    /// 转录 / 翻译 / 转录和翻译: one block per speaker turn.
    pub(super) fn render_echo_transcript(
        &self,
        doc: &MeetingDoc,
        mode: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let e = echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        self.find_anchors.borrow_mut().clear();
        // (start, speaker name, speaker color, text, translation) per turn.
        // An official meeting shows the server's transcript and translations,
        // as the web meeting page reads them (`/api/meetings/{id}/download`).
        let (turns, server_error) = match &self.official.transcript {
            super::official::Load::Ready(items) if !items.is_empty() => (server_turns(items), None),
            super::official::Load::Loading => {
                return empty(getnotic_i18n::tr("Syncing transcript\u{2026}"), cx);
            }
            super::official::Load::Failed(message) => (local_turns(doc), Some(message.clone())),
            _ => (local_turns(doc), None),
        };
        if turns.is_empty() {
            return empty(getnotic_i18n::tr("No transcript yet"), cx);
        }
        let has_translations = turns.iter().any(|t| !t.4.is_empty());
        // Keep each single-language tab limited to its own text. The web
        // translated view also omits rows whose translation is not ready.
        let turns = turns
            .into_iter()
            .filter(|turn| match mode {
                0 => !turn.3.trim().is_empty(),
                1 => !turn.4.trim().is_empty(),
                _ => !turn.3.trim().is_empty() || !turn.4.trim().is_empty(),
            })
            .collect::<Vec<_>>();
        if turns.is_empty() {
            return empty(
                if mode == 1 {
                    getnotic_i18n::tr("No translation yet")
                } else {
                    getnotic_i18n::tr("No transcript yet")
                },
                cx,
            );
        }
        let mut segment = 0;
        let items: Vec<AnyElement> = turns
            .into_iter()
            .enumerate()
            .map(|(ix, (start, name, color, text, translated))| {
                // 翻译 shows the translation in place of the original when
                // there is one; 转录和翻译 shows it below.
                let (primary, secondary) = match mode {
                    1 => (translated, None),
                    2 if !translated.trim().is_empty() => (text, Some(translated)),
                    _ => (text, None),
                };
                let primary_segment = segment;
                segment += 1;
                let secondary_segment = secondary.as_ref().map(|_| {
                    let ix = segment;
                    segment += 1;
                    ix
                });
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
                            .id(("find-transcript", primary_segment))
                            .text_size(px(14.))
                            .line_height(px(21.))
                            .text_color(e.transcript)
                            .anchor_scroll(self.find_anchor(primary_segment))
                            .child(self.highlighted_find_text(&primary, primary_segment, cx)),
                    )
                    .when_some(
                        secondary.zip(secondary_segment),
                        |this, (translated, ix)| {
                            this.child(
                                div()
                                    .id(("find-translation", ix))
                                    .text_size(px(13.))
                                    .line_height(px(19.))
                                    .text_color(e.secondary)
                                    .anchor_scroll(self.find_anchor(ix))
                                    .child(self.highlighted_find_text(&translated, ix, cx)),
                            )
                        },
                    )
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
                        .child(getnotic_i18n::format("{message}; showing the transcript saved on this PC for now.", &[("message", message.clone())])),
                )
            })
            .when(mode == 2 && !has_translations, |this| {
                // Bilingual mode keeps the original visible when no translation exists.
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
                        .child(getnotic_i18n::tr("This meeting has no translation yet, so the original transcript is shown.")),
                )
            })
            .children(items)
            .into_any_element()
    }

    /// 笔记总结: 核心摘要, 决议事项 and 待办任务 with round checkboxes.
    pub(super) fn render_echo_summary(
        &self,
        doc: &MeetingDoc,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // An official meeting shows the summary the server writes after the
        // recording (`useMeetingSummaryGenerate.ts`), never a local one.
        // 手动总结 opens from the ⋯ menu (`open_template_dialog`).
        let official = match &self.official.summary {
            Load::Off => None,
            Load::Loading => Some(notice(getnotic_i18n::tr("Loading summary\u{2026}"), cx)),
            Load::Generating => Some(notice(getnotic_i18n::tr("Generating summary\u{2026}"), cx)),
            Load::Empty => Some(self.summary_empty_state(cx)),
            Load::Failed(message) => Some(notice_owned(
                getnotic_i18n::format(
                    "Could not load summary: {message}",
                    &[("message", message.clone())],
                ),
                cx,
            )),
            Load::Ready(markdown) => Some(markdown_view(self, markdown, cx)),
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
        self.find_anchors.borrow_mut().clear();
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
        if brief.is_empty() && doc.decisions.is_empty() {
            return self.summary_empty_state(cx);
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
        let brief_count = brief.len();
        v_flex()
            .gap(px(32.))
            .when(!brief.is_empty(), |this| {
                this.child(
                    v_flex()
                        .gap(px(8.))
                        .child(heading(getnotic_i18n::tr("Executive Brief")))
                        .children(brief.into_iter().enumerate().map(|(ix, point)| {
                            div()
                                .id(("find-recap", ix))
                                .text_size(px(15.))
                                .line_height(px(25.))
                                .text_color(e.transcript)
                                .anchor_scroll(self.find_anchor(ix))
                                .child(self.highlighted_find_text(&point, ix, cx))
                        })),
                )
            })
            .when(!doc.decisions.is_empty(), |this| {
                let decision_offset = brief_count;
                this.child(
                    section()
                        .child(heading(getnotic_i18n::tr("Key Decisions")))
                        .children(doc.decisions.iter().enumerate().map(|(ix, decision)| {
                            let segment = decision_offset + ix;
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
                                .child(
                                    div()
                                        .id(("find-decision", segment))
                                        .flex_1()
                                        .min_w_0()
                                        .anchor_scroll(self.find_anchor(segment))
                                        .child(self.highlighted_find_text(
                                            &decision.text,
                                            segment,
                                            cx,
                                        )),
                                )
                        })),
                )
            })
            .into_any_element()
    }

    fn summary_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let e = echo::echo(cx);
        v_flex()
            .py(px(96.))
            .items_center()
            .gap(px(12.))
            .child(ui::icon(Ico::FileText, px(32.), e.muted))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(e.muted)
                    .child(getnotic_i18n::tr("The summary has not been generated yet")),
            )
            .when(self.can_open_summary_dialog(), |this| {
                this.child(
                    Button::new("summary-empty-generate")
                        .primary()
                        .label(getnotic_i18n::tr("Generate summary"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_summary_dialog(window, cx)),
                        ),
                )
            })
            .into_any_element()
    }

    /// 思维导图: the server's mind map for an official meeting, read or
    /// generated after its summary (`MeetingRightMindmapTab.tsx`).
    pub(super) fn render_echo_mindmap(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.official.mindmap {
            Load::Loading | Load::Generating => {
                notice(getnotic_i18n::tr("Generating mind map\u{2026}"), cx)
            }
            Load::Failed(message) => notice_owned(
                getnotic_i18n::format(
                    "Could not generate mind map: {message}",
                    &[("message", message.clone())],
                ),
                cx,
            ),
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
                    v_flex()
                        .gap(px(6.))
                        .child(mindmap_node(root, 0, &e))
                        .into_any_element()
                }
            },
            Load::Off | Load::Empty => {
                empty(getnotic_i18n::tr("This meeting has no mind map yet"), cx)
            }
        }
    }
}

/// One mind map branch: the root as a title, each level indented under a
/// left rule in the speaker colors.
fn mindmap_node(node: &MindmapNode, depth: usize, e: &echo::Echo) -> AnyElement {
    let color = echo::speaker(depth.saturating_sub(1));
    let label = (!node.text.is_empty()).then(|| {
        div()
            .text_size(px(if depth == 0 { 16. } else { 14. }))
            .font_weight(if depth <= 1 {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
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
                    .when(depth > 0, |this| {
                        this.border_l_2().border_color(color.opacity(0.5))
                    })
                    .children(
                        node.children
                            .iter()
                            .map(|child| mindmap_node(child, depth + 1, e)),
                    ),
            )
        })
        .into_any_element()
}

/// A server summary in Markdown: headings, list items and paragraphs.
fn markdown_view(page: &MeetingsPage, markdown: &str, cx: &App) -> AnyElement {
    let e = echo::echo(cx);
    page.find_anchors.borrow_mut().clear();
    v_flex()
        .gap(px(10.))
        .children(
            markdown_visible_lines(markdown)
                .into_iter()
                .enumerate()
                .map(|(ix, (display, heading_level, indent, list_item))| {
                    let heading = heading_level > 0;
                    div()
                        .id(("find-summary", ix))
                        .pl(px(indent))
                        .pt(px(if heading {
                            if heading_level <= 2 { 12. } else { 6. }
                        } else {
                            0.
                        }))
                        .text_size(px(match heading_level {
                            1 => 18.,
                            2 => 15.,
                            _ => 14.,
                        }))
                        .when(!heading, |this| {
                            this.line_height(px(if list_item { 22. } else { 23. }))
                        })
                        .when(heading, |this| this.font_weight(FontWeight::SEMIBOLD))
                        .text_color(if heading { e.text } else { e.transcript })
                        .anchor_scroll(page.find_anchor(ix))
                        .child(page.highlighted_find_text(&display, ix, cx))
                }),
        )
        .into_any_element()
}

fn markdown_visible_lines(markdown: &str) -> Vec<(String, usize, f32, bool)> {
    markdown
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let text = line.trim_start();
            if let Some(rest) = text.strip_prefix('#') {
                let level = 1 + rest.chars().take_while(|ch| *ch == '#').count();
                (
                    getnotic_i18n::tr(rest.trim_start_matches('#').trim()).to_string(),
                    level,
                    0.,
                    false,
                )
            } else if let Some(item) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
                let indent = line.chars().take_while(|c| c.is_whitespace()).count() / 2;
                (
                    format!("• {}", item.replace("**", "")),
                    0,
                    12. + 16. * indent as f32,
                    true,
                )
            } else {
                (
                    localize_summary_metadata(text).replace("**", ""),
                    0,
                    0.,
                    false,
                )
            }
        })
        .collect()
}

fn localize_summary_metadata(line: &str) -> String {
    let pieces = line.split(" · ").collect::<Vec<_>>();
    if pieces.len() < 2 {
        return line.to_string();
    }
    let Some(items) = pieces
        .iter()
        .map(|piece| {
            let rest = piece.strip_prefix("**")?;
            let (label, value) = rest.split_once(":**")?;
            Some((label, value.trim()))
        })
        .collect::<Option<Vec<_>>>()
    else {
        return line.to_string();
    };
    items
        .into_iter()
        .map(|(label, value)| {
            let value = if matches!(label, "Template" | "Language") {
                getnotic_i18n::tr(value)
            } else {
                value
            };
            format!("**{}:** {value}", getnotic_i18n::tr(label))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn local_summary_search_segments(doc: &MeetingDoc) -> Vec<String> {
    let mut segments = doc.recap.clone();
    if segments.is_empty()
        && let Some(first) = doc
            .summary_body
            .split("\n\n")
            .map(str::trim)
            .find(|p| !p.is_empty() && !p.starts_with('#'))
    {
        segments.push(first.to_string());
    }
    segments.extend(doc.decisions.iter().map(|decision| decision.text.clone()));
    segments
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

fn transcript_search_segments(turns: &[Turn], mode: usize) -> Vec<String> {
    let mut segments = Vec::new();
    for (_, _, _, original, translation) in turns {
        match mode {
            0 if !original.trim().is_empty() => segments.push(original.clone()),
            1 if !translation.trim().is_empty() => segments.push(translation.clone()),
            2 if !original.trim().is_empty() || !translation.trim().is_empty() => {
                segments.push(original.clone());
                if !translation.trim().is_empty() {
                    segments.push(translation.clone());
                }
            }
            _ => {}
        }
    }
    segments
}

#[cfg(test)]
mod search_tests {
    use super::{Turn, transcript_search_segments};

    #[test]
    fn bilingual_search_segments_follow_rendered_rows_even_when_translation_is_missing() {
        let turns: Vec<Turn> = vec![
            (0., "A".into(), 0, String::new(), "译文".into()),
            (1., "B".into(), 1, "原文".into(), String::new()),
        ];
        assert_eq!(transcript_search_segments(&turns, 2), ["", "译文", "原文"]);
        assert_eq!(transcript_search_segments(&turns, 1), ["译文"]);
        assert_eq!(transcript_search_segments(&turns, 0), ["原文"]);
    }
}

fn transcript_tab_content(turns: &[Turn], mode: usize) -> Option<(String, String)> {
    let title = match mode {
        0 => getnotic_i18n::tr("Transcript"),
        1 => getnotic_i18n::tr("Translation"),
        2 => getnotic_i18n::tr("Transcript and Translation"),
        _ => return None,
    };
    let mut text = Vec::new();
    let mut markdown = Vec::new();
    for (start, speaker, _, original, translation) in turns {
        let original = original.trim();
        let translation = translation.trim();
        let (primary, secondary) = match mode {
            0 => (original, None),
            1 => (translation, None),
            _ => (original, (!translation.is_empty()).then_some(translation)),
        };
        if primary.is_empty() && secondary.is_none() {
            continue;
        }
        let stamp = getnotic_core::time::stamp(*start);
        if !primary.is_empty() || secondary.is_some() {
            text.push(format!("[{stamp}] {speaker}: {primary}"));
            markdown.push(format!("[{stamp}] **{speaker}**: {primary}"));
        }
        if let Some(secondary) = secondary {
            text.push(format!("    {secondary}"));
            markdown.push(format!("  > {secondary}"));
        }
    }
    if text.is_empty() {
        return None;
    }
    Some((
        text.join("\n"),
        format!("## {title}\n\n{}\n", markdown.join("\n\n")),
    ))
}

fn summary_content(markdown: &str) -> (String, String) {
    (markdown_text(markdown), markdown.trim().to_string())
}

fn local_summary_content(doc: &MeetingDoc) -> Option<(String, String)> {
    if let Some(summary) = doc.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        return Some(summary_content(summary));
    }

    let mut markdown = String::new();
    let mut brief = doc.recap.clone();
    if brief.is_empty()
        && let Some(first) = doc
            .summary_body
            .split("\n\n")
            .map(str::trim)
            .find(|p| !p.is_empty() && !p.starts_with('#'))
    {
        brief.push(first.to_string());
    }
    if !brief.is_empty() {
        markdown.push_str(&format!(
            "## {}\n\n{}\n\n",
            getnotic_i18n::tr("Executive Brief"),
            brief.join("\n\n")
        ));
    }
    if !doc.decisions.is_empty() {
        markdown.push_str(&format!("## {}\n\n", getnotic_i18n::tr("Key Decisions")));
        for decision in &doc.decisions {
            markdown.push_str(&format!("- {}\n", decision.text));
        }
        markdown.push('\n');
    }
    (!markdown.is_empty()).then(|| summary_content(&markdown))
}

fn markdown_text(markdown: &str) -> String {
    markdown
        .lines()
        .map(|line| {
            let line = line.trim();
            let line = line.trim_start_matches('#').trim();
            let line = line.strip_prefix("> ").unwrap_or(line);
            let line = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .map_or_else(|| line.to_string(), |item| format!("• {item}"));
            line.replace("**", "").replace('`', "")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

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
            (
                item.start,
                name.into(),
                color,
                item.text.clone(),
                item.translation.clone(),
            )
        })
        .collect()
}

/// Turns from the local transcript. The grouping is shared with the official
/// transcript parser so both sources use the same speaker and sentence rules.
fn local_turns(doc: &MeetingDoc) -> Vec<Turn> {
    if let Some(markdown) = doc.transcript_markdown.as_deref() {
        let parsed = getnotic_core::Transcript::markdown_turns(markdown);
        if !parsed.is_empty() {
            let mut speakers = Vec::<String>::new();
            return parsed
                .into_iter()
                .map(|item| {
                    let key = item.speaker.trim().to_lowercase();
                    let color = match speakers.iter().position(|speaker| speaker == &key) {
                        Some(ix) => ix,
                        None => {
                            speakers.push(key);
                            speakers.len() - 1
                        }
                    };
                    (
                        item.start,
                        super::model::display_label(&item.speaker, false).into(),
                        color,
                        item.text,
                        item.translation,
                    )
                })
                .collect();
        }
    }
    let labels: HashMap<_, _> = doc
        .rows
        .iter()
        .map(|row| (row.speaker.clone(), (row.name.clone(), row.color)))
        .collect();
    let messages = doc
        .rows
        .iter()
        .map(|row| getnotic_ai::getnotic_transcript::TranscriptMessage {
            text: Some(row.text.to_string()),
            timestamp: Some(row.start * 1000.0),
            speaker: Some(row.speaker.clone()),
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let items = getnotic_ai::getnotic_transcript::build_items(&messages);
    let mut turns: Vec<Turn> = items
        .into_iter()
        .map(|item| {
            let key = item.speaker.trim().to_lowercase();
            let (name, color) = labels
                .get(&key)
                .cloned()
                .unwrap_or_else(|| (super::model::display_label(&item.speaker, false).into(), 0));
            (item.start, name, color, item.text, item.translation)
        })
        .collect();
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
    use super::{
        Turn, join_text, localize_summary_metadata, summary_content, transcript_tab_content,
    };

    #[test]
    fn exports_the_selected_transcript_language() {
        let turns: Vec<Turn> = vec![(1., "Alice".into(), 0, "Hello".into(), "你好".into())];
        assert_eq!(
            transcript_tab_content(&turns, 0).unwrap().0,
            "[00:00:01] Alice: Hello"
        );
        assert_eq!(
            transcript_tab_content(&turns, 1).unwrap().0,
            "[00:00:01] Alice: 你好"
        );
        assert_eq!(
            transcript_tab_content(&turns, 2).unwrap().0,
            "[00:00:01] Alice: Hello\n    你好"
        );
        assert!(transcript_tab_content(&turns, 4).is_none());
    }

    #[test]
    fn copies_summary_as_plain_text_and_keeps_markdown_for_export() {
        let (text, markdown) = summary_content("## Decision\n\n- **Ship** it");
        assert_eq!(text, "Decision\n\n• Ship it");
        assert_eq!(markdown, "## Decision\n\n- **Ship** it");
    }

    #[test]
    fn localizes_stored_summary_metadata_without_changing_markdown() {
        getnotic_i18n::set_language("zh-Hans");
        assert_eq!(
            localize_summary_metadata(
                "**Duration:** 4 min · **App:** Recording · **Template:** Meeting · **Language:** Simplified Chinese (Mandarin) · **Model:** opus"
            ),
            "**时长:** 4 min · **应用:** Recording · **模板:** 会议 · **语言:** 简体中文（普通话） · **模型:** opus"
        );
        getnotic_i18n::set_language("en");
    }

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
