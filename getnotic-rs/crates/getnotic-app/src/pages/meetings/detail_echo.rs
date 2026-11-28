//! The meeting detail page in EchoMind's layout: the transcript, translation
//! and bilingual modes, the Apple Notes style summary and the mind map.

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

    /// The complete summary, using the same Markdown view for local and official notes.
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
        match doc.summary.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(markdown) => markdown_view(self, markdown, cx),
            None => self.summary_empty_state(cx),
        }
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

/// A summary in Markdown: headings, list items and paragraphs.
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
    markdown_visible_lines(doc.summary.as_deref().unwrap_or_default())
        .into_iter()
        .map(|(line, _, _, _)| line)
        .collect()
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
    doc.summary
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(summary_content)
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

/// Local and official notes share grouping, translation pairing and speaker styling.
fn local_turns(doc: &MeetingDoc) -> Vec<Turn> {
    doc.transcript
        .as_ref()
        .map(local_transcript_turns)
        .unwrap_or_default()
}

fn local_transcript_turns(transcript: &getnotic_core::Transcript) -> Vec<Turn> {
    use getnotic_ai::getnotic_transcript::{TranscriptMessage, build_items};
    let messages = transcript
        .segments
        .iter()
        .map(|segment| TranscriptMessage {
            text: Some(segment.text.clone()),
            timestamp: Some(segment.start),
            speaker: Some(getnotic_core::Transcript::canonical_speaker_key(
                &segment.speaker,
            )),
            ..Default::default()
        })
        .chain(
            transcript
                .translations
                .iter()
                .map(|translation| TranscriptMessage {
                    text: Some(translation.text.clone()),
                    timestamp: Some(translation.start),
                    speaker: Some(getnotic_core::Transcript::canonical_speaker_key(
                        &translation.speaker,
                    )),
                    language: Some(translation.language.clone()),
                    translation_status: Some("translation".into()),
                    ..Default::default()
                }),
        )
        .collect::<Vec<_>>();
    // Keep leading silence when mapping server-relative turns back to local audio.
    let offset = messages
        .iter()
        .find_map(|message| message.timestamp.filter(|time| time.is_finite()))
        .unwrap_or_default();
    let mut items = build_items(&messages);
    for item in &mut items {
        item.start += offset;
    }
    server_turns(&items)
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
        Turn, local_transcript_turns, localize_summary_metadata, summary_content,
        transcript_tab_content,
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
    fn local_summary_keeps_later_sections_for_display_search_and_export() {
        use getnotic_core::{Library, LibraryPaths};
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let meeting = library
            .create_meeting("Downloaded note", "Link", chrono::Utc::now())
            .unwrap();
        let summary =
            "## TL;DR\nBrief introduction.\n\n## Follow-up\n- **Verify** the final delivery.";
        library.save_summary(&meeting, summary).unwrap();
        let doc = super::super::model::load(&library, meeting);
        let (text, markdown) = super::local_summary_content(&doc).unwrap();
        assert_eq!(markdown, summary);
        assert!(text.contains("Verify the final delivery."));
        let visible: Vec<_> = super::markdown_visible_lines(summary)
            .into_iter()
            .map(|(line, _, _, _)| line)
            .collect();
        assert!(
            visible
                .iter()
                .any(|line| line.contains("Verify the final delivery."))
        );
        assert_eq!(super::local_summary_search_segments(&doc), visible);

        library.save_summary(&doc.meeting, " \n").unwrap();
        let empty = super::super::model::load(&library, doc.meeting);
        assert!(super::local_summary_content(&empty).is_none());
        assert!(super::local_summary_search_segments(&empty).is_empty());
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
    fn local_detail_groups_like_official_and_keeps_audio_time_and_translations() {
        use getnotic_core::model::{Segment, TurnTranslation};
        let transcript = getnotic_core::Transcript {
            segments: vec![
                Segment {
                    start: 5.25,
                    end: 6.,
                    speaker: " Alice ".into(),
                    text: "Hello,".into(),
                    confidence: None,
                    timing_precision: None,
                    attribution: None,
                },
                Segment {
                    start: 7.25,
                    end: 8.,
                    speaker: "alice".into(),
                    text: "world.".into(),
                    confidence: None,
                    timing_precision: None,
                    attribution: None,
                },
                Segment {
                    start: 9.25,
                    end: 10.,
                    speaker: "bob".into(),
                    text: "Next.".into(),
                    confidence: None,
                    timing_precision: None,
                    attribution: None,
                },
            ],
            translations: vec![
                TurnTranslation {
                    start: 5.25,
                    speaker: "alice".into(),
                    text: "你好，".into(),
                    ..Default::default()
                },
                TurnTranslation {
                    start: 7.25,
                    speaker: "ALICE".into(),
                    text: "世界。".into(),
                    ..Default::default()
                },
                TurnTranslation {
                    start: 9.25,
                    speaker: "bob".into(),
                    text: "下一个。".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let turns = local_transcript_turns(&transcript);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].0, 5.25);
        assert_eq!(turns[1].0, 9.25);
        assert_eq!(turns[0].3, "Hello, world.");
        assert_eq!(turns[0].4, "你好，世界。");
        assert_eq!(turns[1].4, "下一个。");
        assert_eq!((turns[0].2, turns[1].2), (0, 1));
        assert_eq!(
            super::transcript_search_segments(&turns, 0),
            ["Hello, world.", "Next."]
        );
        assert_eq!(
            super::transcript_search_segments(&turns, 1),
            ["你好，世界。", "下一个。"]
        );
        assert_eq!(
            super::transcript_search_segments(&turns, 2),
            ["Hello, world.", "你好，世界。", "Next.", "下一个。"]
        );
    }

    #[test]
    fn local_detail_preserves_translation_only_rows() {
        let transcript = getnotic_core::Transcript {
            translations: vec![getnotic_core::model::TurnTranslation {
                start: 12.5,
                speaker: "alice".into(),
                text: "仅有译文".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let turns = local_transcript_turns(&transcript);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].0, 12.5);
        assert!(turns[0].3.is_empty());
        assert_eq!(super::transcript_search_segments(&turns, 1), ["仅有译文"]);
        assert!(super::transcript_search_segments(&turns, 0).is_empty());
    }

    #[test]
    fn local_voice_note_detail_splits_long_chinese_transcript_into_readable_rows() {
        use getnotic_core::model::Segment;
        let phrase = "需要大幅增加钢材用量，更厚的龙骨，更密集的肋骨，更厚的外板，";
        let text = format!("{}{phrase}最终形成恶性循环。", phrase.repeat(8));
        let transcript = getnotic_core::Transcript {
            segments: vec![Segment {
                start: 12.0,
                end: 30.0,
                speaker: "Speaker 1".into(),
                text: text.clone(),
                confidence: None,
                timing_precision: None,
                attribution: None,
            }],
            ..Default::default()
        };

        let turns = local_transcript_turns(&transcript);

        assert!(turns.len() > 1);
        assert_eq!(
            turns.iter().map(|turn| turn.3.as_str()).collect::<String>(),
            text
        );
        assert!(turns.iter().all(|turn| turn.3.chars().count() <= 80));
    }
}
