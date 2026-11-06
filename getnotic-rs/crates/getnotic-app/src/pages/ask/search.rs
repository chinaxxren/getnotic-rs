//! Keyword results for Ask and Quick Recall: meeting hits and screen moments.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use getnotic_core::search::{DocKind, MatchMode, SearchQuery};
use getnotic_core::{Library, Meeting, ScreenMoment};
use uuid::Uuid;

/// One matching document in a meeting.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub kind: DocKind,
    pub start: Option<f64>,
    pub speaker: Option<String>,
    pub snippet: String,
}

impl Hit {
    pub fn recall_kind(&self) -> &'static str {
        match self.kind {
            DocKind::Segment => getnotic_i18n::tr("Transcript"),
            DocKind::Notes => getnotic_i18n::tr("Your notes"),
            DocKind::Title => getnotic_i18n::tr("Title"),
            DocKind::Summary => getnotic_i18n::tr("Summary"),
            DocKind::Outcome => getnotic_i18n::tr("Outcome"),
        }
    }

    pub fn moment(&self) -> Option<f64> {
        (self.kind == DocKind::Segment).then(|| self.start.unwrap_or(0.0))
    }
}

/// One meeting and its matching documents.
#[derive(Clone, Debug, PartialEq)]
pub struct MeetingGroup {
    pub meeting: Meeting,
    pub hits: Vec<Hit>,
}

/// A screen moment and how many similar captures it stands for.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenResult {
    pub moment: ScreenMoment,
    pub snippet: String,
    pub captures: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub text: String,
    /// Ask searches transcript passages only; Quick Recall keeps its broader search.
    pub transcripts_only: bool,
    pub meetings: bool,
    pub screen: bool,
    pub meeting_ids: Option<Vec<Uuid>>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    /// Maximum meeting groups and screen moments.
    pub limit: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Results {
    pub meetings: Vec<MeetingGroup>,
    pub screens: Vec<ScreenResult>,
    /// More meetings matched than `limit`.
    pub truncated: bool,
}

/// Libraries whose stale search documents were brought up to date this run.
static INDEXED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Indexes meetings whose files changed since they were last indexed, once
/// per library and run, so a fresh or imported library is searchable.
fn ensure_indexed(library: &Library) {
    let root = library.paths().root().to_path_buf();
    let Ok(mut indexed) = INDEXED.lock() else {
        return;
    };
    if indexed.contains(&root) || library.is_read_only() {
        return;
    }
    match library.reindex_stale() {
        Ok(count) if count > 0 => log::info!("search: indexed {count} meetings"),
        Ok(_) => {}
        Err(err) => log::warn!("search: reindexing failed: {err:#}"),
    }
    indexed.push(root);
}

pub fn run(library: &Library, meetings: &[Meeting], query: &Query) -> Results {
    let text = query.text.trim();
    let mut results = Results::default();
    if text.is_empty() {
        return results;
    }
    if query.meetings {
        ensure_indexed(library);
        let search = SearchQuery {
            text: text.to_string(),
            kinds: query.transcripts_only.then_some(vec![DocKind::Segment]),
            meeting_ids: query.meeting_ids.clone(),
            since: query.since,
            until: query.until,
            limit: 300,
        };
        match library.search_with_mode(&search, MatchMode::All) {
            Ok(hits) => {
                let mut order: Vec<Uuid> = Vec::new();
                let mut seen: HashSet<Uuid> = HashSet::new();
                let mut grouped: HashMap<Uuid, Vec<Hit>> = HashMap::new();
                for hit in hits {
                    if seen.insert(hit.meeting_id) {
                        order.push(hit.meeting_id);
                    }
                    grouped.entry(hit.meeting_id).or_default().push(Hit {
                        kind: hit.kind,
                        start: hit.start,
                        speaker: hit.speaker,
                        snippet: hit.snippet,
                    });
                }
                if !query.transcripts_only {
                    let needle = text.to_lowercase();
                    let title_matches = meetings.iter().filter(|meeting| {
                        query
                            .meeting_ids
                            .as_ref()
                            .is_none_or(|ids| ids.contains(&meeting.id))
                            && query.since.is_none_or(|since| meeting.started_at >= since)
                            && query.until.is_none_or(|until| meeting.started_at < until)
                            && (meeting.display_title().to_lowercase().contains(&needle)
                                || meeting.app_name.to_lowercase().contains(&needle))
                    });
                    for meeting in title_matches {
                        if seen.insert(meeting.id) {
                            order.push(meeting.id);
                        }
                        grouped.entry(meeting.id).or_default().push(Hit {
                            kind: DocKind::Title,
                            start: None,
                            speaker: None,
                            snippet: meeting.display_title(),
                        });
                    }
                    let matching_ids = library.matching_meeting_ids(text).unwrap_or_default();
                    for meeting in meetings.iter().filter(|meeting| {
                        matching_ids.contains(&meeting.id)
                            && query
                                .meeting_ids
                                .as_ref()
                                .is_none_or(|ids| ids.contains(&meeting.id))
                            && query.since.is_none_or(|since| meeting.started_at >= since)
                            && query.until.is_none_or(|until| meeting.started_at < until)
                    }) {
                        if seen.insert(meeting.id) {
                            order.push(meeting.id);
                        }
                        grouped.entry(meeting.id).or_default().push(Hit {
                            kind: DocKind::Segment,
                            start: None,
                            speaker: None,
                            snippet: text.to_string(),
                        });
                    }
                }
                for id in order {
                    let Some(meeting) = meetings.iter().find(|m| m.id == id) else {
                        continue;
                    };
                    let hits = grouped.remove(&id).unwrap_or_default();
                    let hits: Vec<_> = if query.transcripts_only {
                        hits.into_iter()
                            .filter(|hit| hit.kind == DocKind::Segment)
                            .collect()
                    } else {
                        hits
                    };
                    if hits.is_empty() {
                        continue;
                    }
                    results.meetings.push(MeetingGroup {
                        meeting: meeting.clone(),
                        hits,
                    });
                }
            }
            Err(err) => log::warn!("search failed: {err:#}"),
        }
        if query.limit > 0 && results.meetings.len() > query.limit {
            results.meetings.truncate(query.limit);
            results.truncated = true;
        }
    }
    if !query.transcripts_only && query.screen && query.meeting_ids.is_none() {
        match library.search_screen_hits(text, None, None, query.limit.max(1)) {
            Ok(hits) => {
                results.screens = hits
                    .into_iter()
                    .filter(|hit| query.since.is_none_or(|since| hit.moment.ts >= since))
                    .filter(|hit| query.until.is_none_or(|until| hit.moment.ts < until))
                    .map(|hit| ScreenResult {
                        moment: hit.moment,
                        snippet: hit.snippet,
                        captures: hit.capture_count,
                    })
                    .collect();
            }
            Err(err) => log::warn!("screen search failed: {err:#}"),
        }
    }
    results
}

/// `SpeakerDisplayName.label`: "Them" reads as "Other speaker", "Them 2" as "Speaker 2".
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_the_demo_library() {
        let dir =
            std::env::temp_dir().join(format!("getnotic-ui-b-search-{}", Uuid::new_v4().simple()));
        let paths = getnotic_core::LibraryPaths::new(&dir);
        getnotic_core::demo::seed(&paths, Utc::now()).unwrap();
        let library = Library::open(paths).unwrap();
        let chinese_title = library
            .create_meeting(
                "会议阶段评审与下一步计划",
                "Zoom",
                getnotic_core::time::now_seconds(),
            )
            .unwrap();
        library
            .save_transcript(
                &chinese_title,
                &getnotic_core::Transcript {
                    segments: vec![getnotic_core::Segment {
                        start: 0.0,
                        end: 1.0,
                        speaker: "them".into(),
                        text: "嫁妆".into(),
                        confidence: None,
                        timing_precision: None,
                        attribution: None,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        library.reindex_meeting(&chinese_title).unwrap();
        let meetings = library.list_meetings().unwrap();
        let query = Query {
            text: "captions".into(),
            transcripts_only: true,
            meetings: true,
            screen: true,
            limit: 50,
            ..Default::default()
        };
        let results = run(&library, &meetings, &query);
        let partial_match = run(
            &library,
            &meetings,
            &Query {
                text: "captions absenttoken".into(),
                meetings: true,
                limit: 50,
                ..Default::default()
            },
        );
        let title_substring = run(
            &library,
            &meetings,
            &Query {
                text: "阶段评审".into(),
                transcripts_only: true,
                meetings: true,
                limit: 50,
                ..Default::default()
            },
        );
        let content_match = run(
            &library,
            &meetings,
            &Query {
                text: "嫁妆".into(),
                transcripts_only: true,
                meetings: true,
                limit: 50,
                ..Default::default()
            },
        );
        let list_search_match = library.matching_meeting_ids("嫁妆").unwrap();
        // Windows can't delete the database while the library holds it open.
        drop(library);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!results.meetings.is_empty(), "meeting hits for captions");
        assert!(results.meetings[0].hits[0].snippet.contains('«'));
        assert!(partial_match.meetings.is_empty(), "all terms must match");
        assert!(title_substring.meetings.is_empty());
        assert!(list_search_match.contains(&chinese_title.id));
        assert_eq!(content_match.meetings.len(), 1);
        assert_eq!(content_match.meetings[0].meeting.id, chinese_title.id);
        assert!(
            content_match.meetings[0]
                .hits
                .iter()
                .all(|hit| hit.kind == DocKind::Segment)
        );
        assert!(
            title_substring.meetings.is_empty(),
            "transcript search ignores titles"
        );
    }
}
