//! A meeting the GetNotic server recorded, loaded the way the web meeting
//! page loads it: the transcript (retried while the server answers 503), the
//! automatic summary (its job polled until it finishes) and then the mind
//! map (read, or generated when there is none). Each part arrives on its own
//! so the tabs fill in as the server answers.

use std::time::Duration;

use getnotic_ai::getnotic_summary::{MindmapNode, SummaryClient, SummaryState};
use getnotic_ai::getnotic_transcript::{self, TranscriptError, TranscriptItem};
use getnotic_core::MeetingBookmark;
use gpui_kit::{AppContext as _, Context, Task};
use uuid::Uuid;

use super::MeetingsPage;

fn should_wait_for_auto_summary(opened_after_recording: bool, enabled: bool) -> bool {
    opened_after_recording && enabled
}

/// One part of an official meeting.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Load<T> {
    /// Not an official meeting, or nothing asked yet.
    #[default]
    Off,
    Loading,
    Generating,
    Ready(T),
    /// The server has none.
    Empty,
    Failed(String),
}

impl From<SummaryState> for Load<String> {
    fn from(summary: SummaryState) -> Self {
        match summary {
            SummaryState::Ready(markdown) if !markdown.trim().is_empty() => Self::Ready(markdown),
            SummaryState::Ready(_) | SummaryState::None => Self::Empty,
            SummaryState::QuotaExhausted => {
                Self::Failed(getnotic_i18n::tr("Summary quota exhausted.").into())
            }
            SummaryState::TranscriptTooShort => Self::Failed(
                getnotic_i18n::tr("The transcript is too short to generate a summary.").into(),
            ),
            SummaryState::Failed(message) => Self::Failed(message),
        }
    }
}

#[derive(Default)]
pub(crate) struct Official {
    pub meeting: Option<Uuid>,
    pub bookmark_meeting: Option<Uuid>,
    pub transcript: Load<Vec<TranscriptItem>>,
    pub summary: Load<String>,
    pub mindmap: Load<MindmapNode>,
    pub manual_notes: Load<String>,
    pub bookmarks: Load<Vec<MeetingBookmark>>,
    pub selected_bookmarks: std::collections::HashSet<String>,
    pub bookmark_busy: bool,
    /// The laid-out graph for a ready mind map.
    pub mindmap_graph: Option<gpui_kit::Entity<crate::ui::flow::FlowGraph>>,
    _tasks: Vec<Task<()>>,
}

impl Official {
    pub(super) fn ask_bookmarks(&self, single: Option<&str>) -> Vec<MeetingBookmark> {
        let Load::Ready(items) = &self.bookmarks else {
            return Vec::new();
        };
        items
            .iter()
            .filter(|item| match single {
                Some(id) => item.id == id,
                None => self.selected_bookmarks.contains(&item.id),
            })
            .cloned()
            .collect()
    }

    pub(super) fn select_all_bookmarks(&mut self, checked: bool) {
        self.selected_bookmarks.clear();
        if checked && let Load::Ready(items) = &self.bookmarks {
            self.selected_bookmarks
                .extend(items.iter().map(|item| item.id.clone()));
        }
    }
}

impl MeetingsPage {
    /// Starts loading the shown meeting from the server, or clears the
    /// official state for a meeting this computer transcribed.
    pub(super) fn load_official(&mut self, cx: &mut Context<Self>) {
        let meeting = self.doc.as_ref().map(|d| d.meeting.clone());
        let server_id = meeting.as_ref().and_then(|m| m.getnotic_meeting_id());
        let token = getnotic_engine::secrets::getnotic_token();
        let transcript_library = self.data.read(cx).library.clone();
        let Some(meeting) = meeting else {
            self.official = Official::default();
            self.update_find_matches();
            return;
        };
        let (Some(id), Some(token)) = (server_id, token) else {
            if meeting.server_meeting_id.is_some() {
                self.official = Official {
                    bookmark_meeting: Some(meeting.id),
                    bookmarks: Load::Failed(
                        getnotic_i18n::tr("Sign in to view official meetings").into(),
                    ),
                    ..Official::default()
                };
                self.update_find_matches();
                return;
            }
            if self.official.bookmark_meeting == Some(meeting.id) {
                return;
            }
            let local_id = meeting.id;
            let library = transcript_library;
            self.official = Official {
                bookmark_meeting: Some(local_id),
                bookmarks: Load::Loading,
                ..Official::default()
            };
            self.update_find_matches();
            let bookmarks = cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { library.classroom_bookmarks(&meeting) })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this.official.bookmark_meeting != Some(local_id) {
                        return;
                    }
                    this.official.bookmarks = match result {
                        Ok(items) if items.is_empty() => Load::Empty,
                        Ok(items) => Load::Ready(items),
                        Err(err) => Load::Failed(err.to_string()),
                    };
                    cx.notify();
                });
            });
            self.official._tasks = vec![bookmarks];
            return;
        };
        let (just_stopped, wait_for_auto_summary) = self.data.update(cx, |data, _| {
            if data.auto_summary_expected_meeting == Some(meeting.id) {
                data.auto_summary_expected_meeting = None;
                (
                    true,
                    should_wait_for_auto_summary(
                        true,
                        data.official_auto_summary_enabled.unwrap_or(false),
                    ),
                )
            } else {
                (false, false)
            }
        });
        if just_stopped && self.official.meeting == Some(meeting.id) {
            self.official = Official::default();
        }
        if self.official.meeting == Some(meeting.id) {
            return;
        }
        // Offline: show the local transcript and retry once the network is back.
        if !getnotic_platform::network::maybe_online() {
            log::info!(
                "official meeting detail: offline; retaining local transcript for {}",
                meeting.short_id()
            );
            let local = meeting.id;
            self.official = Official {
                meeting: None,
                bookmark_meeting: Some(local),
                transcript: Load::Failed(getnotic_i18n::tr("Network unavailable").into()),
                summary: Load::Failed(
                    getnotic_i18n::tr("Unavailable offline. Will load when connected.").into(),
                ),
                mindmap: Load::Failed(
                    getnotic_i18n::tr("Unavailable offline. Will load when connected.").into(),
                ),
                manual_notes: Load::Failed(
                    getnotic_i18n::tr("Unavailable offline. Will load when connected.").into(),
                ),
                bookmarks: Load::Failed(
                    getnotic_i18n::tr("Unavailable offline. Will load when connected.").into(),
                ),
                ..Official::default()
            };
            self.update_find_matches();
            let wait = cx.spawn(async move |this, cx| {
                while !getnotic_platform::network::maybe_online() {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                }
                let _ = this.update(cx, |this, cx| {
                    if this.doc.as_ref().map(|d| d.meeting.id) == Some(local) {
                        this.load_official(cx);
                        cx.notify();
                    }
                });
            });
            self.official._tasks = vec![wait];
            return;
        }
        let base = getnotic_core::config::Config::global().base_url();
        let local = meeting.id;
        log::info!(
            "official meeting detail: loading server transcript and summary for {}",
            meeting.short_id()
        );
        let notes_base = base.clone();
        let notes_token = token.clone();
        let notes_id = id.clone();
        let notes_library = self.data.read(cx).library.clone();
        let notes_meeting = meeting.clone();
        self.official = Official {
            meeting: Some(local),
            bookmark_meeting: Some(local),
            transcript: Load::Loading,
            summary: if wait_for_auto_summary {
                Load::Generating
            } else {
                Load::Loading
            },
            mindmap: Load::Loading,
            manual_notes: Load::Loading,
            bookmarks: Load::Loading,
            ..Official::default()
        };
        self.update_find_matches();

        let transcript = {
            let (base, token, id) = (base.clone(), token.clone(), id.clone());
            cx.spawn(async move |this, cx| {
                let transcript_library = transcript_library.clone();
                let result: Result<Vec<TranscriptItem>, TranscriptError> = cx.background_executor().spawn(async move {
                    if let Ok(Some(markdown)) = transcript_library.official_transcript(&meeting) {
                        let items = getnotic_transcript::from_markdown(&markdown);
                        if !items.is_empty() {
                            return Ok(items);
                        }
                    }
                    let items = getnotic_transcript::fetch(&base, &token, &id)?;
                    if !items.is_empty() {
                        let _ = transcript_library.save_official_transcript(
                            &meeting,
                            &getnotic_transcript::to_markdown(&items),
                        );
                    }
                    Ok(items)
                }).await;
                let _ = this.update(cx, |this, cx| {
                    if this.official.meeting != Some(local) {
                        return;
                    }
                    this.official.transcript = match result {
                        Ok(items) if items.is_empty() => {
                            log::info!("official meeting detail: server transcript empty local={local}");
                            Load::Empty
                        }
                        Ok(items) => {
                            log::info!("official meeting detail: server transcript loaded local={local} turns={}", items.len());
                            Load::Ready(items)
                        }
                        Err(err) => {
                            log::warn!("server transcript for meeting {local}: {err:#}");
                            Load::Failed(err.to_string())
                        }
                    };
                    this.update_find_matches();
                    cx.notify();
                });
            })
        };

        let manual_id = id.clone();
        let summary_id = id.clone();
        let mindmap_id = id.clone();
        // The mind map is made from the summary, so it follows it.
        let summary = cx.spawn(async move |this, cx| {
            let client = SummaryClient::new(&base, &token);
            let summary = {
                let (client, id) = (client.clone(), summary_id.clone());
                cx.background_executor().spawn(async move {
                    if wait_for_auto_summary {
                        client.wait_for_summary(&id, || {})
                    } else {
                        client.load_summary(&id)
                    }
                }).await
            };
            let has_summary = matches!(summary, SummaryState::Ready(_));
            log::info!("official meeting detail: summary request completed local={local} ready={has_summary}");
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != Some(local) {
                    return;
                }
                this.official.summary = summary.into();
                if !has_summary {
                    this.official.mindmap = Load::Empty;
                }
                this.update_find_matches();
                cx.notify();
            });
            if !has_summary {
                return;
            }
            let mindmap = cx.background_executor().spawn(async move {
                    let markdown = match client.mindmap(&mindmap_id)? {
                        Some(markdown) => markdown,
                        None => client.generate_mindmap(&mindmap_id)?,
                    };
                    getnotic_ai::getnotic_summary::parse_mindmap(&markdown).map_err(|err| {
                        getnotic_ai::getnotic_summary::ApiError { status: None, message: err.to_string() }
                    })
                })
                .await;
            log::info!("official meeting detail: mind map request completed local={local} success={}", mindmap.is_ok());
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != Some(local) {
                    return;
                }
                this.official.mindmap = match mindmap {
                    Ok(node) if node.text.is_empty() && node.children.is_empty() => Load::Empty,
                    Ok(node) => {
                        this.official.mindmap_graph = Some(super::mindmap::build(&node, cx));
                        Load::Ready(node)
                    }
                    Err(err) => Load::Failed(err.message),
                };
                cx.notify();
            });
        });
        let manual_notes = cx.spawn(async move |this, cx| {
            let content = cx
                .background_executor()
                .spawn(async move {
                    let client =
                        getnotic_ai::getnotic_api::GetNoticApi::new(notes_base, notes_token);
                    client.manual_note(&notes_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != Some(local) {
                    return;
                }
                match content {
                    Ok(content) => {
                        let text = content.unwrap_or_default();
                        this.official.manual_notes = if text.is_empty() {
                            Load::Empty
                        } else {
                            Load::Ready(text.clone())
                        };
                        let library = notes_library.clone();
                        let meeting = notes_meeting.clone();
                        cx.background_spawn(async move {
                            if library.save_notes(&meeting, &text).is_ok() {
                                let _ = library.reindex_meeting(&meeting);
                            }
                        })
                        .detach();
                    }
                    Err(err) => {
                        log::warn!("could not load GetNotic manual note local={local}: {err:#}");
                        this.official.manual_notes = Load::Failed(err.to_string());
                    }
                }
                this.update_find_matches();
                cx.notify();
            });
        });
        let bookmarks_base = getnotic_core::config::Config::global().base_url();
        let bookmarks_token = getnotic_engine::secrets::getnotic_token().unwrap_or_default();
        let bookmarks_id = id.clone();
        let bookmarks = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    getnotic_ai::getnotic_api::GetNoticApi::new(bookmarks_base, bookmarks_token)
                        .list_meeting_bookmarks(&bookmarks_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.official.meeting != Some(local) {
                    return;
                }
                this.official.bookmarks = match result {
                    Ok(items) => {
                        if items.is_empty() {
                            Load::Empty
                        } else {
                            Load::Ready(
                                items
                                    .into_iter()
                                    .map(|item| MeetingBookmark {
                                        id: item.id,
                                        source_ranges: item
                                            .source_ranges
                                            .into_iter()
                                            .map(|range| {
                                                getnotic_core::MeetingBookmarkSourceRange {
                                                    utterance_id: range.utterance_id,
                                                    start: range.start,
                                                    end: range.end,
                                                }
                                            })
                                            .collect(),
                                        transcript_text: item.transcript_text,
                                        translation_text: item.translation_text,
                                        speaker: item.speaker,
                                        time_label: item.time_label,
                                        timestamp: item.timestamp,
                                        created_at: item.created_at,
                                    })
                                    .collect(),
                            )
                        }
                    }
                    Err(err) => Load::Failed(err.to_string()),
                };
                cx.notify();
            });
        });
        self.official._tasks = vec![transcript, summary, manual_notes, bookmarks];
        self.load_manual_summary(&manual_id, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classroom_selection_follows_list_order_not_click_order_or_creation_time() {
        let bookmark = |id: &str| MeetingBookmark {
            id: id.into(),
            source_ranges: vec![],
            transcript_text: format!("Original {id}"),
            translation_text: "Not selected".into(),
            speaker: "Teacher".into(),
            time_label: "00:12".into(),
            timestamp: 12.,
            created_at: 1,
        };
        let mut state = Official {
            bookmarks: Load::Ready(vec![bookmark("3"), bookmark("1"), bookmark("2")]),
            ..Default::default()
        };
        state.selected_bookmarks.insert("2".into());
        state.selected_bookmarks.insert("3".into());
        assert_eq!(
            crate::pages::ask::bookmark_text(&state.ask_bookmarks(None)),
            "Original 3\n\n---\n\nOriginal 2"
        );
        state.select_all_bookmarks(true);
        assert_eq!(state.ask_bookmarks(None).len(), 3);
        state.select_all_bookmarks(false);
        assert!(state.ask_bookmarks(None).is_empty());
        assert_eq!(state.ask_bookmarks(Some("1")), [bookmark("1")]);
    }

    #[test]
    fn only_auto_opened_meetings_with_the_setting_enabled_wait_for_a_job() {
        assert!(should_wait_for_auto_summary(true, true));
        assert!(!should_wait_for_auto_summary(true, false));
        assert!(!should_wait_for_auto_summary(false, true));
    }
}
