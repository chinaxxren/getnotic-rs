//! A meeting the GetNotic server recorded, loaded the way the web meeting
//! page loads it: the transcript (retried while the server answers 503), the
//! automatic summary (its job polled until it finishes) and then the mind
//! map (read, or generated when there is none). Each part arrives on its own
//! so the tabs fill in as the server answers.

use std::fs;
use std::path::Path;
use std::time::Duration;

use getnotic_ai::getnotic_summary::{MindmapNode, SummaryClient, SummaryState};
use getnotic_ai::getnotic_transcript::{self, TranscriptError, TranscriptItem};
use gpui_kit::{AppContext as _, Context, Task};
use uuid::Uuid;

use super::MeetingsPage;

fn should_wait_for_auto_summary(opened_after_recording: bool, enabled: bool) -> bool {
    opened_after_recording && enabled
}

fn cache_transcript(path: &Path, items: &[TranscriptItem]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec(items)?)?;
    Ok(())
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

#[derive(Default)]
pub(crate) struct Official {
    pub meeting: Option<Uuid>,
    pub transcript: Load<Vec<TranscriptItem>>,
    pub summary: Load<String>,
    pub mindmap: Load<MindmapNode>,
    pub manual_notes: Load<String>,
    /// The laid-out graph for a ready mind map.
    pub mindmap_graph: Option<gpui_kit::Entity<crate::ui::flow::FlowGraph>>,
    _tasks: Vec<Task<()>>,
}

impl MeetingsPage {
    /// Starts loading the shown meeting from the server, or clears the
    /// official state for a meeting this computer transcribed.
    pub(super) fn load_official(&mut self, cx: &mut Context<Self>) {
        let meeting = self
            .doc
            .as_ref()
            .map(|d| (d.meeting.clone(), d.folder.clone()));
        let server_id = meeting.as_ref().and_then(|(m, _)| m.getnotic_meeting_id());
        let token = getnotic_engine::secrets::getnotic_token();
        let (Some((meeting, folder)), Some(id), Some(token)) = (meeting, server_id, token) else {
            self.official = Official::default();
            self.update_find_matches();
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
                mindmap_graph: None,
                _tasks: Vec::new(),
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
        let transcript_cache = id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
            .then(|| folder.join(format!("getnotic-transcript-{id}.json")));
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
            transcript: Load::Loading,
            summary: if wait_for_auto_summary {
                Load::Generating
            } else {
                Load::Loading
            },
            mindmap: Load::Loading,
            manual_notes: Load::Loading,
            mindmap_graph: None,
            _tasks: Vec::new(),
        };
        self.update_find_matches();

        let transcript = {
            let (base, token, id) = (base.clone(), token.clone(), id.clone());
            cx.spawn(async move |this, cx| {
                let result: Result<Vec<TranscriptItem>, TranscriptError> = cx.background_executor().spawn(async move {
                    if let Some(path) = &transcript_cache {
                        if let Ok(bytes) = fs::read(path) {
                            if let Ok(items) = serde_json::from_slice::<Vec<TranscriptItem>>(&bytes)
                                && !items.is_empty()
                            {
                                log::info!("official meeting detail: using cached server transcript local={local} turns={}", items.len());
                                return Ok(items);
                            }
                        }
                    }
                    let items = getnotic_transcript::fetch(&base, &token, &id)?;
                    if !items.is_empty()
                        && let Some(path) = &transcript_cache
                    {
                        if let Err(err) = cache_transcript(path, &items) {
                            log::warn!("could not cache server transcript local={local}: {err:#}");
                        }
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
        // The mind map is made from the summary, so it follows it.
        let summary = cx.spawn(async move |this, cx| {
            let client = SummaryClient::new(&base, &token);
            let summary = {
                let (client, id) = (client.clone(), id.clone());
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
                this.official.summary = match summary {
                    SummaryState::Ready(markdown) if markdown.trim().is_empty() => Load::Empty,
                    SummaryState::Ready(markdown) => Load::Ready(markdown),
                    SummaryState::None => Load::Empty,
                    SummaryState::Failed(message) => Load::Failed(message),
                };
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
                    let markdown = match client.mindmap(&id)? {
                        Some(markdown) => markdown,
                        None => client.generate_mindmap(&id)?,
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
        self.official._tasks = vec![transcript, summary, manual_notes];
        self.load_manual_summary(&manual_id, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_auto_opened_meetings_with_the_setting_enabled_wait_for_a_job() {
        assert!(should_wait_for_auto_summary(true, true));
        assert!(!should_wait_for_auto_summary(true, false));
        assert!(!should_wait_for_auto_summary(false, true));
    }

    #[test]
    fn transcript_cache_creates_missing_parent_directories() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("meeting/transcript.json");
        let items = vec![TranscriptItem {
            speaker: "Speaker 1".into(),
            start: 1.0,
            text: "Hello".into(),
            translation: String::new(),
        }];

        cache_transcript(&path, &items).unwrap();

        let cached: Vec<TranscriptItem> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(cached, items);
    }
}
