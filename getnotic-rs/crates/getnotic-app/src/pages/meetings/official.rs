//! A meeting the GetNotic server recorded, loaded the way the web meeting
//! page loads it: the transcript (retried while the server answers 503), the
//! automatic summary (its job polled until it finishes) and then the mind
//! map (read, or generated when there is none). Each part arrives on its own
//! so the tabs fill in as the server answers.

use std::fs;
use std::time::Duration;

use getnotic_ai::getnotic_summary::{MindmapNode, SummaryClient, SummaryState};
use getnotic_ai::getnotic_transcript::{self, TranscriptError, TranscriptItem};
use gpui_kit::{Context, Task};
use uuid::Uuid;

use super::MeetingsPage;

/// One part of an official meeting.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Load<T> {
    /// Not an official meeting, or nothing asked yet.
    #[default]
    Off,
    Loading,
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
            return;
        };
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
                transcript: Load::Failed("网络不可用".into()),
                summary: Load::Failed("网络不可用，联网后自动加载".into()),
                mindmap: Load::Failed("网络不可用，联网后自动加载".into()),
                mindmap_graph: None,
                _tasks: Vec::new(),
            };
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
        self.official = Official {
            meeting: Some(local),
            transcript: Load::Loading,
            summary: Load::Loading,
            mindmap: Load::Loading,
            mindmap_graph: None,
            _tasks: Vec::new(),
        };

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
                        if let Ok(bytes) = serde_json::to_vec(&items) {
                            if let Err(err) = fs::write(path, bytes) {
                                log::warn!("could not cache server transcript local={local}: {err}");
                            }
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
                cx.background_executor().spawn(async move { client.wait_for_summary(&id, || {}) }).await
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
        self.official._tasks = vec![transcript, summary];
        self.load_manual_summary(&manual_id, cx);
    }
}
