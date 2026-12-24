//! The library handle shared by the app, engine and CLI.
//!
//! Files follow the macOS layout. Every method is synchronous and cheap enough
//! to call from a background task; the UI must not call them on its main
//! thread for whole-library operations (lists, search, rebuilds).

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use chrono::{DateTime, Datelike as _, Local, Utc};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension as _, params_from_iter};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids;
use crate::model::*;
use crate::paths::LibraryPaths;

pub const META_FILE: &str = "meta.json";
pub const SUMMARY_FILE: &str = "summary.md";
pub const NOTES_FILE: &str = "notes.md";
const CLASSROOM_BOOKMARKS_FILE: &str = "classroom-bookmarks.json";
const REMOVED_ACTION_FILES: &[&str] = &[
    "outcomes.json",
    "outcome-state.json",
    "outcomes.partial.json",
];
pub const MIC_TRACK: &str = "mic.wav";
pub const SYSTEM_TRACK: &str = "system.wav";

/// SQLite schema shared with the macOS app (`SearchIndex.swift`,
/// `ActivityTracker.swift`, `EmbeddingIndex.swift`, `PipelineJobStore.swift`).
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS indexed_meetings (meeting_id TEXT PRIMARY KEY, source_mtime REAL NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS docs USING fts5(
    text, meeting_id UNINDEXED, kind UNINDEXED, start UNINDEXED, speaker UNINDEXED,
    tokenize='unicode61 remove_diacritics 2');
CREATE TABLE IF NOT EXISTS search_document_rows (doc_rowid INTEGER PRIMARY KEY, meeting_id TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_search_document_rows_meeting_id ON search_document_rows(meeting_id);
CREATE TABLE IF NOT EXISTS search_index_migrations (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS deleted_meetings (meeting_id TEXT PRIMARY KEY, deleted_at REAL NOT NULL);

CREATE TABLE IF NOT EXISTS embeddings (meeting_id TEXT NOT NULL, start REAL NOT NULL, text TEXT NOT NULL, vec BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS embedded_meetings (meeting_id TEXT PRIMARY KEY, source_mtime REAL NOT NULL, model_id TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS idx_embeddings_meeting_id ON embeddings(meeting_id);

CREATE TABLE IF NOT EXISTS pipeline_jobs (meeting_id TEXT PRIMARY KEY, transcribe INTEGER NOT NULL,
    transcription_completed INTEGER NOT NULL DEFAULT 0, summarize INTEGER NOT NULL,
    summary_follows_setting INTEGER NOT NULL DEFAULT 1, attempts INTEGER NOT NULL DEFAULT 0,
    enqueued_at REAL NOT NULL, last_error TEXT);
CREATE TABLE IF NOT EXISTS meeting_transcripts (
    meeting_id TEXT PRIMARY KEY,
    transcript_json TEXT NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS official_transcripts (
    meeting_id TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS knowledge_sources (
    id TEXT PRIMARY KEY,
    source_type TEXT NOT NULL,
    source_id TEXT NOT NULL,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS knowledge_embeddings (
    source_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    model_id TEXT NOT NULL,
    text TEXT NOT NULL,
    vec BLOB NOT NULL,
    PRIMARY KEY (source_id, ordinal)
);
CREATE TABLE IF NOT EXISTS knowledge_graph_edges (
    source_id TEXT NOT NULL,
    target_id TEXT NOT NULL,
    PRIMARY KEY (source_id, target_id)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_graph_edges_target ON knowledge_graph_edges(target_id);
CREATE VIRTUAL TABLE IF NOT EXISTS knowledge_fts USING fts5(
    title, content, source_type UNINDEXED, source_id UNINDEXED,
    tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS wiki_pages (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at REAL NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS wiki_sources (
    page_id TEXT NOT NULL,
    source_type TEXT NOT NULL,
    source_id TEXT NOT NULL,
    excerpt TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (page_id, source_type, source_id),
    FOREIGN KEY (page_id) REFERENCES wiki_pages(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS ask_sessions (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    created_at REAL NOT NULL,
    updated_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS ask_messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    citations TEXT NOT NULL DEFAULT '[]',
    created_at REAL NOT NULL,
    FOREIGN KEY (session_id) REFERENCES ask_sessions(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_ask_messages_session ON ask_messages(session_id, created_at);
CREATE TABLE IF NOT EXISTS ask_session_sources (
    session_id TEXT PRIMARY KEY REFERENCES ask_sessions(id) ON DELETE CASCADE,
    source_type TEXT NOT NULL,
    source_id TEXT NOT NULL,
    UNIQUE(source_type, source_id)
);
CREATE TABLE IF NOT EXISTS ask_message_sources (
    message_id TEXT PRIMARY KEY REFERENCES ask_messages(id) ON DELETE CASCADE,
    source_type TEXT NOT NULL,
    source_id TEXT NOT NULL,
    external_id TEXT NOT NULL,
    UNIQUE(source_type, source_id, external_id)
);
CREATE TABLE IF NOT EXISTS meeting_folders (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at REAL NOT NULL
);
CREATE TABLE IF NOT EXISTS meeting_folder_members (
    folder_id TEXT NOT NULL REFERENCES meeting_folders(id) ON DELETE CASCADE,
    meeting_id TEXT NOT NULL,
    created_at REAL NOT NULL,
    PRIMARY KEY(folder_id, meeting_id)
);
"#;

/// A cheap-to-clone handle on one library root.
#[derive(Clone)]
pub struct Library {
    inner: Arc<Inner>,
}

struct Inner {
    paths: LibraryPaths,
    db: Mutex<Connection>,
    read_only: bool,
}

/// The two audio tracks of a meeting, if present on disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeetingAudio {
    pub mic: Option<PathBuf>,
    pub system: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct KnowledgeHit {
    pub source_type: String,
    pub source_id: String,
    pub title: String,
    pub snippet: String,
    pub content: String,
    pub rank: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AskSession {
    pub id: Uuid,
    pub title: String,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AskMessage {
    pub id: Uuid,
    pub session_id: Uuid,
    pub role: String,
    pub content: String,
    pub citations: Vec<KnowledgeCitation>,
    pub created_at: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnowledgeCitation {
    pub source_type: String,
    pub source_id: String,
    pub title: String,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WikiPage {
    pub id: Uuid,
    pub title: String,
    pub content: String,
    pub updated_at: f64,
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff
    )
}

/// Result of resolving a CLI/MCP meeting reference.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum MeetingLookup {
    Found(Meeting),
    NotFound,
    Ambiguous(Vec<String>),
}

impl Library {
    /// Opens (creating if needed) the library and its SQLite schema.
    pub fn open(paths: LibraryPaths) -> Result<Self> {
        fs::create_dir_all(paths.root())
            .with_context(|| format!("creating {}", paths.root().display()))?;
        fs::create_dir_all(paths.meetings_dir())?;
        migrate_removed_storage(&paths);
        let db = Connection::open(paths.database()).context("opening getnoticv3.sqlite")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        db.execute_batch(SCHEMA).context("creating schema")?;
        migrate_removed_feature_data(&db, &paths);
        // Older pipeline_jobs tables predate last_error.
        let _ = db.execute("ALTER TABLE pipeline_jobs ADD COLUMN last_error TEXT", []);
        crate::search::migrate(&db).context("migrating the search index")?;
        Ok(Self {
            inner: Arc::new(Inner {
                paths,
                db: Mutex::new(db),
                read_only: false,
            }),
        })
    }

    /// Opens an existing library for reading only (CLI, MCP). Missing database
    /// files are tolerated: file-based reads still work.
    pub fn open_read_only(paths: LibraryPaths) -> Result<Self> {
        let db = if paths.database().is_file() {
            Connection::open_with_flags(
                paths.database(),
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?
        } else {
            Connection::open_in_memory()?
        };
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self {
            inner: Arc::new(Inner {
                paths,
                db: Mutex::new(db),
                read_only: true,
            }),
        })
    }

    pub fn paths(&self) -> &LibraryPaths {
        &self.inner.paths
    }

    /// Replaces the searchable projection for one source. Source content stays
    /// authoritative in its existing library; these rows are rebuildable.
    pub fn index_knowledge_source(
        &self,
        source_type: &str,
        source_id: &str,
        title: &str,
        content: &str,
    ) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let key = format!("{source_type}:{source_id}");
        let now = crate::time::to_epoch(Utc::now());
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM knowledge_embeddings WHERE source_id = ?1 AND NOT EXISTS
                 (SELECT 1 FROM knowledge_sources WHERE id = ?1 AND title = ?2 AND content = ?3)",
                rusqlite::params![key, title, content],
            )?;
            tx.execute("DELETE FROM knowledge_fts WHERE source_type = ?1 AND source_id = ?2", rusqlite::params![source_type, source_id])?;
            tx.execute("INSERT INTO knowledge_sources(id, source_type, source_id, title, content, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(id) DO UPDATE SET title=excluded.title, content=excluded.content, updated_at=excluded.updated_at", rusqlite::params![key, source_type, source_id, title, content, now])?;
            if !title.trim().is_empty() || !content.trim().is_empty() {
                tx.execute("INSERT INTO knowledge_fts(title, content, source_type, source_id) VALUES (?1, ?2, ?3, ?4)", rusqlite::params![title, content, source_type, source_id])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Replaces the rebuildable local note projection and its graph in one transaction.
    pub fn replace_knowledge_index(
        &self,
        sources: &[(String, String, String, String)],
        edges: &[(String, String)],
    ) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let now = crate::time::to_epoch(Utc::now());
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            for (kind, id, title, content) in sources {
                anyhow::ensure!(matches!(kind.as_str(), "note" | "audio"), "unsupported knowledge source");
                let key = format!("{kind}:{id}");
                tx.execute(
                    "DELETE FROM knowledge_embeddings WHERE source_id = ?1 AND NOT EXISTS
                     (SELECT 1 FROM knowledge_sources WHERE id = ?1 AND title = ?2 AND content = ?3)",
                    rusqlite::params![key, title, content],
                )?;
            }
            tx.execute("DELETE FROM knowledge_fts", [])?;
            tx.execute("DELETE FROM knowledge_sources", [])?;
            tx.execute("DELETE FROM knowledge_graph_edges", [])?;
            {
                let mut source_statement = tx.prepare(
                    "INSERT INTO knowledge_sources(id, source_type, source_id, title, content, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                let mut fts_statement = tx.prepare(
                    "INSERT INTO knowledge_fts(title, content, source_type, source_id) VALUES (?1, ?2, ?3, ?4)",
                )?;
                for (source_type, source_id, title, content) in sources {
                    let key = format!("{source_type}:{source_id}");
                    source_statement.execute(rusqlite::params![
                        key,
                        source_type,
                        source_id,
                        title,
                        content,
                        now
                    ])?;
                    if !title.trim().is_empty() || !content.trim().is_empty() {
                        fts_statement.execute(rusqlite::params![
                            title,
                            content,
                            source_type,
                            source_id
                        ])?;
                    }
                }
            }
            {
                let mut edge_statement = tx.prepare(
                    "INSERT OR IGNORE INTO knowledge_graph_edges(source_id, target_id) VALUES (?1, ?2)",
                )?;
                for (source, target) in edges {
                    edge_statement.execute([source, target])?;
                }
            }
            tx.execute("DELETE FROM knowledge_embeddings WHERE source_id NOT IN (SELECT id FROM knowledge_sources)", [])?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn remove_knowledge_source(&self, source_type: &str, source_id: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM knowledge_fts WHERE source_type = ?1 AND source_id = ?2",
                rusqlite::params![source_type, source_id],
            )?;
            tx.execute(
                "DELETE FROM knowledge_sources WHERE source_type = ?1 AND source_id = ?2",
                rusqlite::params![source_type, source_id],
            )?;
            let key = format!("{source_type}:{source_id}");
            tx.execute(
                "DELETE FROM knowledge_embeddings WHERE source_id = ?1",
                [&key],
            )?;
            tx.execute(
                "DELETE FROM knowledge_graph_edges WHERE source_id = ?1 OR target_id = ?1",
                [&key],
            )?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn remove_missing_knowledge_sources(
        &self,
        source_type: &str,
        live_ids: &[String],
    ) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            let mut statement =
                tx.prepare("SELECT source_id FROM knowledge_sources WHERE source_type = ?1")?;
            let stale = statement
                .query_map([source_type], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .filter(|id| !live_ids.contains(id))
                .collect::<Vec<_>>();
            drop(statement);
            for id in stale {
                tx.execute(
                    "DELETE FROM knowledge_fts WHERE source_type = ?1 AND source_id = ?2",
                    rusqlite::params![source_type, id],
                )?;
                tx.execute(
                    "DELETE FROM knowledge_sources WHERE source_type = ?1 AND source_id = ?2",
                    rusqlite::params![source_type, id],
                )?;
                let key = format!("{source_type}:{id}");
                tx.execute(
                    "DELETE FROM knowledge_embeddings WHERE source_id = ?1",
                    [&key],
                )?;
                tx.execute(
                    "DELETE FROM knowledge_graph_edges WHERE source_id = ?1 OR target_id = ?1",
                    [&key],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn search_knowledge(&self, query: &str, limit: usize) -> Result<Vec<KnowledgeHit>> {
        self.search_knowledge_from_sources(query, limit, None)
    }

    /// Searches the FTS index, optionally restricted to a set of source types.
    pub fn search_knowledge_from_sources(
        &self,
        query: &str,
        limit: usize,
        source_types: Option<&[&str]>,
    ) -> Result<Vec<KnowledgeHit>> {
        if query.trim().is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        if source_types.is_some_and(<[&str]>::is_empty) {
            return Ok(Vec::new());
        }
        let source_filter = source_types
            .map(|types| {
                format!(
                    " AND s.source_type IN ({})",
                    (3..3 + types.len())
                        .map(|index| format!("?{index}"))
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .unwrap_or_default();
        let sql_limit = limit as i64;
        for mode in [crate::search::MatchMode::All, crate::search::MatchMode::Any] {
            let Some(expression) = crate::search::fts_query(query, mode) else {
                continue;
            };
            let hits = self.with_db(|db| {
                let sql = format!("SELECT f.source_type, f.source_id, s.title, snippet(knowledge_fts, 1, '«', '»', '…', 16), s.content, bm25(knowledge_fts) FROM knowledge_fts AS f JOIN knowledge_sources AS s ON s.source_type=f.source_type AND s.source_id=f.source_id WHERE knowledge_fts MATCH ?1{source_filter} ORDER BY bm25(knowledge_fts) LIMIT ?2");
                let mut statement = db.prepare(&sql)?;
                let mut params: Vec<&dyn rusqlite::ToSql> = vec![&expression, &sql_limit];
                if let Some(types) = source_types {
                    params.extend(
                        types
                            .iter()
                            .map(|source_type| source_type as &dyn rusqlite::ToSql),
                    );
                }
                let rows = statement.query_map(params_from_iter(params), |row| Ok(KnowledgeHit {
                    source_type: row.get(0)?, source_id: row.get(1)?, title: row.get(2)?, snippet: row.get(3)?, content: row.get(4)?, rank: row.get(5)?,
                }))?;
                Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            if !hits.is_empty() {
                return Ok(hits);
            }
        }
        self.search_knowledge_cjk_fallback(query, limit, source_types)
    }

    fn search_knowledge_cjk_fallback(
        &self,
        query: &str,
        limit: usize,
        source_types: Option<&[&str]>,
    ) -> Result<Vec<KnowledgeHit>> {
        let chars = query
            .chars()
            .filter(|character| is_cjk(*character))
            .collect::<Vec<_>>();
        if chars.len() < 2 || source_types.is_some_and(<[&str]>::is_empty) {
            return Ok(Vec::new());
        }
        let max_len = chars.len().min(4);
        let mut terms = Vec::new();
        for length in (2..=max_len).rev() {
            for start in 0..=chars.len() - length {
                terms.push(chars[start..start + length].iter().collect::<String>());
            }
        }
        let source_filter = source_types
            .map(|types| {
                format!(
                    " WHERE source_type IN ({})",
                    (1..=types.len())
                        .map(|index| format!("?{index}"))
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .unwrap_or_default();
        let rows = self.with_db(|db| {
            let mut statement = db.prepare(&format!(
                "SELECT source_type, source_id, title, content FROM knowledge_sources{source_filter}"
            ))?;
            let params: Vec<&dyn rusqlite::ToSql> = source_types
                .into_iter()
                .flatten()
                .map(|source_type| source_type as &dyn rusqlite::ToSql)
                .collect();
            let rows = statement.query_map(params_from_iter(params), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut matches = rows
            .into_iter()
            .filter_map(|(source_type, source_id, title, content)| {
                let haystack = format!("{title}\n{content}");
                let best = terms
                    .iter()
                    .filter(|term| haystack.contains(term.as_str()))
                    .max_by_key(|term| term.chars().count())?;
                Some((
                    best.chars().count(),
                    KnowledgeHit {
                        source_type,
                        source_id,
                        title,
                        snippet: content.chars().take(320).collect(),
                        content,
                        rank: -(best.chars().count() as f64),
                    },
                ))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| left.1.title.cmp(&right.1.title))
        });
        Ok(matches
            .into_iter()
            .take(limit)
            .map(|(_, hit)| hit)
            .collect())
    }

    /// Loads indexed note nodes referenced by the stored Wiki graph.
    pub fn knowledge_sources_by_graph_ids(
        &self,
        graph_ids: &[String],
    ) -> Result<Vec<KnowledgeHit>> {
        if graph_ids.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = (1..=graph_ids.len())
            .map(|index| format!("?{index}"))
            .collect::<Vec<_>>()
            .join(",");
        self.with_db(|db| {
            let mut statement = db.prepare(&format!(
                "SELECT source_type, source_id, title, content FROM knowledge_sources WHERE id IN ({placeholders}) AND source_type IN ('note', 'audio') ORDER BY id"
            ))?;
            let params: Vec<&dyn rusqlite::ToSql> = graph_ids
                .iter()
                .map(|graph_id| graph_id as &dyn rusqlite::ToSql)
                .collect();
            let rows = statement.query_map(params_from_iter(params), |row| {
                let content: String = row.get(3)?;
                Ok(KnowledgeHit {
                    source_type: row.get(0)?,
                    source_id: row.get(1)?,
                    title: row.get(2)?,
                    snippet: content.chars().take(320).collect(),
                    content,
                    rank: 0.0,
                })
            })?;
            let mut hits = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            let positions = graph_ids.iter().enumerate().map(|(i, id)| (id.as_str(), i))
                .collect::<std::collections::HashMap<_, _>>();
            hits.sort_by_key(|hit| positions[format!("{}:{}", hit.source_type, hit.source_id).as_str()]);
            Ok(hits)
        })
    }

    /// Replaces the rebuildable one-hop links for the Wiki graph.
    pub fn replace_knowledge_graph_edges(&self, edges: &[(String, String)]) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute("DELETE FROM knowledge_graph_edges", [])?;
            {
                let mut statement = tx.prepare(
                    "INSERT OR IGNORE INTO knowledge_graph_edges(source_id, target_id) VALUES (?1, ?2)",
                )?;
                for (source, target) in edges {
                    statement.execute([source, target])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Returns neighbors of the supplied voice-note and text-note nodes.
    pub fn knowledge_graph_neighbors(
        &self,
        source_ids: &[String],
        limit: usize,
    ) -> Result<Vec<String>> {
        if source_ids.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let seeds = serde_json::to_string(source_ids)?;
        self.with_db(|db| {
            let mut statement = db.prepare(
                "WITH seeds AS (SELECT value AS id, CAST(key AS INTEGER) AS rank FROM json_each(?1)),
                 neighbors AS (
                     SELECT edge.target_id AS id, seeds.id AS seed, seeds.rank
                     FROM knowledge_graph_edges edge JOIN seeds ON edge.source_id = seeds.id
                     UNION
                     SELECT edge.source_id AS id, seeds.id AS seed, seeds.rank
                     FROM knowledge_graph_edges edge JOIN seeds ON edge.target_id = seeds.id
                 )
                 SELECT neighbors.id FROM neighbors
                 JOIN knowledge_sources source ON source.id = neighbors.id
                 WHERE neighbors.id NOT IN (SELECT id FROM seeds) AND source.source_type IN ('note', 'audio')
                 GROUP BY neighbors.id
                 ORDER BY COUNT(*) DESC, SUM(1.0 / (rank + 1)) DESC, neighbors.id
                 LIMIT ?2",
            )?;
            let rows = statement.query_map(rusqlite::params![seeds, limit as i64], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub fn create_ask_session(&self, title: &str) -> Result<AskSession> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let id = Uuid::new_v4();
        let now = crate::time::to_epoch(Utc::now());
        let title = if title.trim().is_empty() {
            "New conversation"
        } else {
            title.trim()
        };
        self.with_db(|db| {
            db.execute("INSERT INTO ask_sessions(id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)", rusqlite::params![id.to_string(), title, now])?;
            Ok(AskSession { id, title: title.to_string(), created_at: now, updated_at: now })
        })
    }

    pub fn list_ask_sessions(&self, limit: usize) -> Result<Vec<AskSession>> {
        self.with_db(|db| {
            let mut statement = db.prepare("SELECT id, title, created_at, updated_at FROM ask_sessions ORDER BY updated_at DESC LIMIT ?1")?;
            let rows = statement.query_map([limit as i64], |row| {
                let id: String = row.get(0)?;
                Ok((id, row.get::<_, String>(1)?, row.get::<_, f64>(2)?, row.get::<_, f64>(3)?))
            })?;
            rows.map(|row| {
                let (id, title, created_at, updated_at) = row?;
                Ok(AskSession { id: Uuid::parse_str(&id).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?, title, created_at, updated_at })
            }).collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
    }

    pub fn ask_session_for_source(
        &self,
        source_type: &str,
        source_id: &str,
    ) -> Result<Option<AskSession>> {
        self.with_db(|db| {
            Ok(db
                .query_row(
                    "SELECT s.id, s.title, s.created_at, s.updated_at FROM ask_sessions s \
                 JOIN ask_session_sources source ON source.session_id = s.id \
                 WHERE source.source_type = ?1 AND source.source_id = ?2",
                    rusqlite::params![source_type, source_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, f64>(2)?,
                            row.get::<_, f64>(3)?,
                        ))
                    },
                )
                .optional()?
                .map(|(id, title, created_at, updated_at)| {
                    Uuid::parse_str(&id)
                        .map(|id| AskSession {
                            id,
                            title,
                            created_at,
                            updated_at,
                        })
                        .map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                0,
                                rusqlite::types::Type::Text,
                                Box::new(error),
                            )
                        })
                })
                .transpose()?)
        })
    }

    pub fn get_or_create_ask_session_for_source(
        &self,
        source_type: &str,
        source_id: &str,
        title: &str,
    ) -> Result<AskSession> {
        if let Some(session) = self.ask_session_for_source(source_type, source_id)? {
            return Ok(session);
        }
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let session = self.create_ask_session(title)?;
        self.with_db(|db| {
            db.execute(
                "INSERT INTO ask_session_sources(session_id, source_type, source_id) VALUES (?1, ?2, ?3)",
                rusqlite::params![session.id.to_string(), source_type, source_id],
            )?;
            Ok(())
        })?;
        Ok(session)
    }

    pub fn ask_session_source(&self, session_id: Uuid) -> Result<Option<(String, String)>> {
        self.with_db(|db| {
            Ok(db
                .query_row(
                    "SELECT source_type, source_id FROM ask_session_sources WHERE session_id = ?1",
                    [session_id.to_string()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?)
        })
    }

    pub fn ask_messages(&self, session_id: Uuid) -> Result<Vec<AskMessage>> {
        self.with_db(|db| {
            let mut statement = db.prepare("SELECT id, role, content, citations, created_at FROM ask_messages WHERE session_id = ?1 ORDER BY created_at, rowid")?;
            let rows = statement.query_map([session_id.to_string()], |row| {
                let id: String = row.get(0)?;
                let citations: String = row.get(3)?;
                Ok((id, row.get::<_, String>(1)?, row.get::<_, String>(2)?, citations, row.get::<_, f64>(4)?))
            })?;
            rows.map(|row| {
                let (id, role, content, citations, created_at) = row?;
                let parse_id = |id: String, column| Uuid::parse_str(&id).map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(e)));
                Ok(AskMessage { id: parse_id(id, 0)?, session_id, role, content, citations: serde_json::from_str(&citations).unwrap_or_default(), created_at })
            }).collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
    }

    pub fn add_ask_message(
        &self,
        session_id: Uuid,
        role: &str,
        content: &str,
        citations: &[KnowledgeCitation],
    ) -> Result<AskMessage> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let id = Uuid::new_v4();
        let now = crate::time::to_epoch(Utc::now());
        let citations_json = serde_json::to_string(citations)?;
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute("INSERT INTO ask_messages(id, session_id, role, content, citations, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", rusqlite::params![id.to_string(), session_id.to_string(), role, content, citations_json, now])?;
            tx.execute("UPDATE ask_sessions SET updated_at = ?2, title = CASE WHEN title = 'New conversation' AND ?3 = 'user' THEN substr(?4, 1, 80) ELSE title END WHERE id = ?1", rusqlite::params![session_id.to_string(), now, role, content])?;
            tx.commit()?;
            Ok(AskMessage { id, session_id, role: role.to_string(), content: content.to_string(), citations: citations.to_vec(), created_at: now })
        })
    }

    pub fn upsert_external_ask_message(
        &self,
        session_id: Uuid,
        (source_type, source_id): (&str, &str),
        external_id: &str,
        role: &str,
        content: &str,
        created_at: f64,
    ) -> Result<AskMessage> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        anyhow::ensure!(
            matches!(role, "user" | "assistant"),
            "unsupported Ask AI message role"
        );
        let citations = Vec::new();
        let id = Uuid::new_v4();
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            let existing: Option<String> = tx.query_row(
                "SELECT message_id FROM ask_message_sources WHERE source_type = ?1 AND source_id = ?2 AND external_id = ?3",
                rusqlite::params![source_type, source_id, external_id],
                |row| row.get(0),
            ).optional()?;
            let id = if let Some(existing) = existing {
                tx.execute(
                    "UPDATE ask_messages SET role = ?2, content = ?3, created_at = ?4 WHERE id = ?1",
                    rusqlite::params![existing, role, content, created_at],
                )?;
                Uuid::parse_str(&existing).map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error)))?
            } else if let Some((pending_id, pending_at)) = tx.query_row(
                "SELECT message.id, message.created_at FROM ask_messages message \
                 LEFT JOIN ask_message_sources source ON source.message_id = message.id \
                 WHERE message.session_id = ?1 AND message.role = ?2 AND message.content = ?3 \
                   AND source.message_id IS NULL ORDER BY ABS(message.created_at - ?4), message.rowid LIMIT 1",
                rusqlite::params![session_id.to_string(), role, content, created_at],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?)),
            ).optional()? {
                tx.execute(
                    "UPDATE ask_messages SET created_at = ?2 WHERE id = ?1",
                    rusqlite::params![pending_id, pending_at.min(created_at)],
                )?;
                tx.execute(
                    "INSERT INTO ask_message_sources(message_id, source_type, source_id, external_id) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![pending_id, source_type, source_id, external_id],
                )?;
                Uuid::parse_str(&pending_id).map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error)))?
            } else {
                tx.execute(
                    "INSERT INTO ask_messages(id, session_id, role, content, citations, created_at) VALUES (?1, ?2, ?3, ?4, '[]', ?5)",
                    rusqlite::params![id.to_string(), session_id.to_string(), role, content, created_at],
                )?;
                tx.execute(
                    "INSERT INTO ask_message_sources(message_id, source_type, source_id, external_id) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![id.to_string(), source_type, source_id, external_id],
                )?;
                id
            };
            tx.execute(
                "UPDATE ask_sessions SET updated_at = MAX(updated_at, ?2) WHERE id = ?1",
                rusqlite::params![session_id.to_string(), created_at],
            )?;
            tx.commit()?;
            Ok(AskMessage { id, session_id, role: role.to_string(), content: content.to_string(), citations, created_at })
        })
    }

    pub fn delete_ask_session(&self, id: Uuid) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        self.with_db(|db| {
            db.execute("DELETE FROM ask_sessions WHERE id = ?1", [id.to_string()])?;
            Ok(())
        })
    }

    pub fn rename_ask_session(&self, id: Uuid, title: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let title = title.trim();
        anyhow::ensure!(!title.is_empty(), "conversation name cannot be empty");
        anyhow::ensure!(
            title.chars().count() <= 120,
            "conversation name is too long"
        );
        self.with_db(|db| {
            let changed = db.execute(
                "UPDATE ask_sessions SET title = ?2 WHERE id = ?1",
                rusqlite::params![id.to_string(), title],
            )?;
            anyhow::ensure!(changed == 1, "conversation not found");
            Ok(())
        })
    }

    pub fn upsert_wiki_page(
        &self,
        id: Option<Uuid>,
        title: &str,
        content: &str,
        citations: &[KnowledgeCitation],
    ) -> Result<WikiPage> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let id = id.unwrap_or_else(Uuid::new_v4);
        let now = crate::time::to_epoch(Utc::now());
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            let created: f64 = tx.query_row("SELECT created_at FROM wiki_pages WHERE id = ?1", [id.to_string()], |r| r.get(0)).unwrap_or(now);
            tx.execute("INSERT INTO wiki_pages(id, title, content, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET title=excluded.title, content=excluded.content, updated_at=excluded.updated_at", rusqlite::params![id.to_string(), title, content, created, now])?;
            tx.execute("DELETE FROM wiki_sources WHERE page_id = ?1", [id.to_string()])?;
            for citation in citations {
                tx.execute("INSERT OR IGNORE INTO wiki_sources(page_id, source_type, source_id, excerpt) VALUES (?1, ?2, ?3, ?4)", rusqlite::params![id.to_string(), citation.source_type, citation.source_id, citation.excerpt])?;
            }
            tx.execute("DELETE FROM knowledge_fts WHERE source_type = 'wiki' AND source_id = ?1", [id.to_string()])?;
            tx.execute("INSERT INTO knowledge_sources(id, source_type, source_id, title, content, updated_at) VALUES (?1, 'wiki', ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET source_id=excluded.source_id, title=excluded.title, content=excluded.content, updated_at=excluded.updated_at", rusqlite::params![format!("wiki:{id}"), id.to_string(), title, content, now])?;
            tx.execute("INSERT INTO knowledge_fts(title, content, source_type, source_id) VALUES (?1, ?2, 'wiki', ?3)", rusqlite::params![title, content, id.to_string()])?;
            tx.commit()?;
            Ok(WikiPage { id, title: title.to_string(), content: content.to_string(), updated_at: now })
        })
    }

    pub fn list_wiki_pages(&self, limit: usize) -> Result<Vec<WikiPage>> {
        self.with_db(|db| {
            let mut statement = db.prepare("SELECT id, title, content, updated_at FROM wiki_pages ORDER BY updated_at DESC LIMIT ?1")?;
            let rows = statement.query_map([limit as i64], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, f64>(3)?)))?;
            rows.map(|row| { let (id, title, content, updated_at) = row?; Ok(WikiPage { id: Uuid::parse_str(&id).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?, title, content, updated_at }) }).collect::<rusqlite::Result<Vec<_>>>().map_err(Into::into)
        })
    }

    pub fn wiki_page_for_source(
        &self,
        source_type: &str,
        source_id: &str,
    ) -> Result<Option<WikiPage>> {
        self.with_db(|db| {
            Ok(db.query_row(
                "SELECT p.id, p.title, p.content, p.updated_at FROM wiki_pages p JOIN wiki_sources s ON s.page_id = p.id WHERE s.source_type = ?1 AND s.source_id = ?2 LIMIT 1",
                rusqlite::params![source_type, source_id],
                |row| {
                    let id: String = row.get(0)?;
                    Ok((id, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, f64>(3)?))
                },
            ).optional()?.map(|(id, title, content, updated_at)| {
                Uuid::parse_str(&id)
                    .map(|id| WikiPage { id, title, content, updated_at })
                    .map_err(|error| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(error)))
            }).transpose()?)
        })
    }

    pub fn is_read_only(&self) -> bool {
        self.inner.read_only
    }

    /// Runs `f` with the shared SQLite connection.
    pub fn with_db<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let db = self.inner.db.lock();
        f(&db)
    }

    // ---------------------------------------------------------------- meetings

    /// Every visible meeting (merged sources hidden), newest first.
    ///
    /// Merge markers are resolved as on macOS (`StorageManager.loadAllMeetings`):
    /// a merged meeting's source list covers a source marker an interrupted
    /// merge never wrote, and a source whose merged meeting is gone is shown
    /// again. A writable library saves those repairs.
    pub fn list_meetings(&self) -> Result<Vec<Meeting>> {
        let mut meetings = self.list_all_meetings()?;
        let resolved = resolve_merge_relationships(&meetings);
        for (meeting, parent) in meetings.iter_mut().zip(resolved) {
            if meeting.merged_into_meeting_id == parent {
                continue;
            }
            if self.is_read_only() {
                meeting.merged_into_meeting_id = parent;
                continue;
            }
            let repaired = if parent.is_none() {
                self.restore_merged_source(meeting)
            } else {
                let mut updated = meeting.clone();
                updated.merged_into_meeting_id = parent;
                self.save_meeting(&updated).map(|()| updated)
            };
            match repaired {
                Ok(updated) => *meeting = updated,
                // Keep the old marker: it is the journal a later load retries.
                Err(err) => log::warn!("meeting merge recovery failed: {err:#}"),
            }
        }
        meetings.retain(|m| !m.is_merged_source());
        meetings.sort_by_key(|m| std::cmp::Reverse(m.started_at));
        Ok(meetings)
    }

    /// Makes a merge source visible again once its merged meeting is gone
    /// (`StorageManager.restoreMergedSource`): the merged meeting is
    /// tombstoned, the source's tombstone removed so it is indexed again, and
    /// the marker cleared last.
    pub fn restore_merged_source(&self, source: &Meeting) -> Result<Meeting> {
        let Some(merged) = source.merged_into_meeting_id else {
            return Ok(source.clone());
        };
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute(
                "INSERT OR IGNORE INTO deleted_meetings(meeting_id, deleted_at) VALUES (?1, ?2)",
                rusqlite::params![ids::uuid_upper(&merged), crate::time::to_epoch(Utc::now())],
            )?;
            tx.execute(
                "DELETE FROM deleted_meetings WHERE meeting_id = ?1",
                [ids::uuid_upper(&source.id)],
            )?;
            tx.commit()?;
            Ok(())
        })?;
        let mut restored = source.clone();
        restored.merged_into_meeting_id = None;
        self.save_meeting(&restored)?;
        Ok(restored)
    }

    /// The user's own meetings, newest first.
    pub fn list_own_meetings(&self) -> Result<Vec<Meeting>> {
        let mut meetings = self.list_meetings()?;
        meetings.retain(Meeting::is_own_work);
        Ok(meetings)
    }

    pub fn meeting(&self, id: Uuid) -> Result<Option<Meeting>> {
        Ok(self.list_all_meetings()?.into_iter().find(|m| m.id == id))
    }

    /// Including merged sources, unsorted.
    pub fn list_all_meetings(&self) -> Result<Vec<Meeting>> {
        let mut out = Vec::new();
        for meta in meeting_meta_files(&self.paths().meetings_dir()) {
            if let Ok(Some(mut meeting)) = read_json::<Meeting>(&meta) {
                if let Some(folder) = meta.parent()
                    && let Ok(relative) = folder.strip_prefix(self.paths().root())
                {
                    meeting.relative_path = relative.to_string_lossy().replace('\\', "/");
                }
                out.push(meeting);
            }
        }
        Ok(out)
    }

    /// `latest`, a full UUID, or a unique short-id prefix.
    pub fn find_meeting(&self, reference: &str) -> Result<MeetingLookup> {
        let reference = reference.trim().to_lowercase();
        let meetings = self.list_meetings()?;
        if reference == "latest" {
            return Ok(meetings
                .into_iter()
                .next()
                .map(MeetingLookup::Found)
                .unwrap_or(MeetingLookup::NotFound));
        }
        if let Ok(id) = Uuid::parse_str(&reference) {
            return Ok(meetings
                .into_iter()
                .find(|m| m.id == id)
                .map(MeetingLookup::Found)
                .unwrap_or(MeetingLookup::NotFound));
        }
        let matches: Vec<Meeting> = meetings
            .into_iter()
            .filter(|m| {
                m.id.simple()
                    .to_string()
                    .starts_with(&reference.replace('-', ""))
            })
            .collect();
        Ok(match matches.len() {
            0 => MeetingLookup::NotFound,
            1 => MeetingLookup::Found(matches.into_iter().next().unwrap()),
            _ => MeetingLookup::Ambiguous(matches.iter().map(|m| m.short_id()).collect()),
        })
    }

    /// Creates `meetings/YYYY/MM/DD-<slug>[-N]/meta.json` for a new recording.
    pub fn create_meeting(
        &self,
        title: &str,
        app_name: &str,
        started_at: DateTime<Utc>,
    ) -> Result<Meeting> {
        let relative = self.reserve_meeting_folder(title, started_at)?;
        let meeting = Meeting::new(title, app_name, started_at, &relative);
        self.save_meeting(&meeting)?;
        Ok(meeting)
    }

    /// Creates an empty `meetings/YYYY/MM/DD-<slug>[-N]` folder and returns
    /// its relative path. A library scan ignores it until `meta.json` is
    /// written, so imports and merges write that last.
    pub fn reserve_meeting_folder(&self, title: &str, started_at: DateTime<Utc>) -> Result<String> {
        let local = started_at.with_timezone(&Local);
        let base = format!(
            "meetings/{:04}/{:02}/{:02}-{}",
            local.year(),
            local.month(),
            local.day(),
            ids::slugify(title)
        );
        let mut relative = base.clone();
        let mut n = 2;
        loop {
            let dir = self.paths().meeting_dir(&relative);
            let made = match dir.parent() {
                Some(parent) => fs::create_dir_all(parent).and_then(|()| fs::create_dir(&dir)),
                None => fs::create_dir(&dir),
            };
            match made {
                Ok(()) => return Ok(relative),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    relative = format!("{base}-{n}");
                    n += 1;
                }
                Err(err) => {
                    return Err(err).with_context(|| format!("creating {relative}"));
                }
            }
        }
    }

    pub fn save_meeting(&self, meeting: &Meeting) -> Result<()> {
        write_json(&self.meeting_dir(meeting).join(META_FILE), meeting)
    }

    pub fn meeting_dir(&self, meeting: &Meeting) -> PathBuf {
        self.paths().meeting_dir(&meeting.relative_path)
    }

    pub fn audio(&self, meeting: &Meeting) -> MeetingAudio {
        let dir = self.meeting_dir(meeting);
        let pick = |names: &[&str]| names.iter().map(|n| dir.join(n)).find(|p| p.is_file());
        MeetingAudio {
            mic: pick(&[MIC_TRACK, "mic.flac", "mic.m4a"]),
            system: pick(&[SYSTEM_TRACK, "system.flac", "system.m4a"]),
        }
    }

    /// Deletes a meeting and, for a merged meeting, the sources folded into it
    /// (`StorageManager.deletionOrder`): sources go first, so an interrupted
    /// delete leaves the survivors folded and a retry skips what is gone.
    /// Overnight memory built from them is withdrawn first.
    pub fn delete_meeting(&self, meeting: &Meeting) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let order = self.deletion_order(meeting)?;
        let affected: Vec<&Meeting> = order.iter().collect();
        crate::evidence::with_meeting_mutation(self.paths().root(), &affected, || {
            for meeting in &order {
                self.remove_meeting(meeting)?;
            }
            Ok(())
        })
    }

    /// Descendants before their merged meeting. A source that doesn't point
    /// back at its merged meeting, or a cycle, means the markers are corrupt.
    fn deletion_order(&self, meeting: &Meeting) -> Result<Vec<Meeting>> {
        let all: std::collections::HashMap<Uuid, Meeting> = self
            .list_all_meetings()?
            .into_iter()
            .map(|m| (m.id, m))
            .collect();
        fn visit(
            current: &Meeting,
            all: &std::collections::HashMap<Uuid, Meeting>,
            visiting: &mut std::collections::HashSet<Uuid>,
            ordered: &mut Vec<Meeting>,
        ) -> Result<()> {
            if ordered.iter().any(|m| m.id == current.id) {
                return Ok(());
            }
            if !visiting.insert(current.id) {
                bail!("merged meetings refer to each other in a loop");
            }
            for id in current.merged_source_meeting_ids.iter().flatten() {
                let Some(source) = all.get(id) else { continue };
                if source.merged_into_meeting_id != Some(current.id) {
                    bail!("a merged meeting's source belongs to another meeting");
                }
                visit(source, all, visiting, ordered)?;
            }
            visiting.remove(&current.id);
            ordered.push(current.clone());
            Ok(())
        }
        let mut ordered = Vec::new();
        let start = all.get(&meeting.id).unwrap_or(meeting);
        visit(start, &all, &mut Default::default(), &mut ordered)?;
        Ok(ordered)
    }

    /// Takes meetings out of search, meaning search and the processing queue,
    /// with a tombstone, as deleting or folding them into a merge does.
    pub fn tombstone_meetings(&self, meetings: &[Meeting]) -> Result<()> {
        self.withdraw_meetings(meetings, false)
    }

    fn withdraw_meetings(&self, meetings: &[Meeting], delete_transcripts: bool) -> Result<()> {
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            for meeting in meetings {
                let id = ids::uuid_upper(&meeting.id);
                tx.execute(
                    "INSERT OR REPLACE INTO deleted_meetings(meeting_id, deleted_at) VALUES (?1, ?2)",
                    rusqlite::params![id, crate::time::to_epoch(Utc::now())],
                )?;
                crate::search::delete_documents(&tx, &id)?;
                tx.execute("DELETE FROM indexed_meetings WHERE meeting_id = ?1", [&id])?;
                tx.execute("DELETE FROM embeddings WHERE meeting_id = ?1", [&id])?;
                tx.execute("DELETE FROM embedded_meetings WHERE meeting_id = ?1", [&id])?;
                tx.execute("DELETE FROM pipeline_jobs WHERE meeting_id = ?1", [&id])?;
                if delete_transcripts {
                    tx.execute("DELETE FROM meeting_transcripts WHERE meeting_id = ?1", [&id])?;
                    tx.execute("DELETE FROM official_transcripts WHERE meeting_id = ?1", [&id])?;
                }
                let source_id = meeting.id.to_string();
                tx.execute(
                    "DELETE FROM meeting_folder_members WHERE meeting_id = ?1 COLLATE NOCASE",
                    [&source_id],
                )?;
                let key = format!("audio:{source_id}");
                tx.execute("DELETE FROM knowledge_fts WHERE source_type = 'audio' AND source_id = ?1 COLLATE NOCASE", [&source_id])?;
                tx.execute("DELETE FROM knowledge_sources WHERE source_type = 'audio' AND source_id = ?1 COLLATE NOCASE", [&source_id])?;
                tx.execute("DELETE FROM knowledge_embeddings WHERE source_id = ?1 COLLATE NOCASE", [&key])?;
                tx.execute("DELETE FROM knowledge_graph_edges WHERE source_id = ?1 COLLATE NOCASE OR target_id = ?1 COLLATE NOCASE", [&key])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Tombstones one meeting in the indexes, then removes its folder.
    pub(crate) fn remove_meeting(&self, meeting: &Meeting) -> Result<()> {
        self.withdraw_meetings(std::slice::from_ref(meeting), true)?;
        let dir = self.meeting_dir(meeting);
        if dir.starts_with(self.paths().meetings_dir()) && dir.is_dir() {
            fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        }
        Ok(())
    }

    // ------------------------------------------------------------- artifacts

    pub fn transcript(&self, meeting: &Meeting) -> Result<Option<Transcript>> {
        let id = crate::ids::uuid_upper(&meeting.id);
        self.with_db(|db| {
            let raw = db
                .query_row(
                    "SELECT transcript_json FROM meeting_transcripts WHERE meeting_id = ?1",
                    [&id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            raw.map(|value| {
                serde_json::from_str(&value)
                    .with_context(|| format!("decoding transcript for {}", meeting.id))
            })
            .transpose()
        })
    }

    pub(crate) fn transcript_updated_at(&self, meeting: &Meeting) -> f64 {
        let id = crate::ids::uuid_upper(&meeting.id);
        self.with_db(|db| {
            Ok(db
                .query_row(
                    "SELECT updated_at FROM meeting_transcripts WHERE meeting_id = ?1",
                    [&id],
                    |row| row.get::<_, f64>(0),
                )
                .optional()?
                .unwrap_or(0.0))
        })
        .unwrap_or(0.0)
    }

    pub fn official_transcript(&self, meeting: &Meeting) -> Result<Option<String>> {
        let id = crate::ids::uuid_upper(&meeting.id);
        self.with_db(|db| {
            Ok(db
                .query_row(
                    "SELECT content FROM official_transcripts WHERE meeting_id = ?1",
                    [&id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?)
        })
    }

    pub fn save_official_transcript(&self, meeting: &Meeting, content: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let id = crate::ids::uuid_upper(&meeting.id);
        self.with_db(|db| {
            db.execute(
                "INSERT INTO official_transcripts(meeting_id, content, updated_at) VALUES (?1, ?2, ?3) \
                 ON CONFLICT(meeting_id) DO UPDATE SET content = excluded.content, updated_at = excluded.updated_at",
                rusqlite::params![id, content, crate::time::to_epoch(chrono::Utc::now())],
            )?;
            Ok(())
        })
    }

    pub fn classroom_bookmarks(&self, meeting: &Meeting) -> Result<Vec<MeetingBookmark>> {
        Ok(
            read_json(&self.meeting_dir(meeting).join(CLASSROOM_BOOKMARKS_FILE))?
                .unwrap_or_default(),
        )
    }

    pub fn save_classroom_bookmark(
        &self,
        meeting: &Meeting,
        bookmark: &MeetingBookmark,
    ) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let mut bookmarks = self.classroom_bookmarks(meeting)?;
        bookmarks.retain(|item| item.id != bookmark.id);
        bookmarks.push(bookmark.clone());
        bookmarks.sort_by(|a, b| a.timestamp.total_cmp(&b.timestamp));
        write_json(
            &self.meeting_dir(meeting).join(CLASSROOM_BOOKMARKS_FILE),
            &bookmarks,
        )
    }

    pub fn delete_classroom_bookmark(&self, meeting: &Meeting, id: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let mut bookmarks = self.classroom_bookmarks(meeting)?;
        bookmarks.retain(|item| item.id != id);
        let path = self.meeting_dir(meeting).join(CLASSROOM_BOOKMARKS_FILE);
        if bookmarks.is_empty() {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            Ok(())
        } else {
            write_json(&path, &bookmarks)
        }
    }

    /// Stores the structured transcript in SQLite. Markdown is generated only
    /// in memory for presentation and is never persisted as a file.
    pub fn save_transcript(&self, meeting: &Meeting, transcript: &Transcript) -> Result<()> {
        self.write_transcript(meeting, transcript, false)
    }

    /// Background checkpoints cannot recreate a transcript removed by meeting deletion.
    pub fn checkpoint_transcript(&self, meeting: &Meeting, transcript: &Transcript) -> Result<()> {
        self.write_transcript(meeting, transcript, true)
    }

    fn write_transcript(
        &self,
        meeting: &Meeting,
        transcript: &Transcript,
        existing_only: bool,
    ) -> Result<()> {
        let id = crate::ids::uuid_upper(&meeting.id);
        let value = serde_json::to_string(transcript).context("encoding transcript")?;
        crate::evidence::with_meeting_mutation(self.paths().root(), &[meeting], || {
            self.with_db(|db| {
                let sql = if existing_only {
                    "UPDATE meeting_transcripts SET transcript_json = ?2, updated_at = ?3 WHERE meeting_id = ?1"
                } else {
                    "INSERT INTO meeting_transcripts(meeting_id, transcript_json, updated_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(meeting_id) DO UPDATE SET transcript_json = excluded.transcript_json, updated_at = excluded.updated_at"
                };
                let changed = db.execute(sql,
                    rusqlite::params![id, value, crate::time::to_epoch(chrono::Utc::now())],
                )?;
                anyhow::ensure!(changed != 0, "The transcript was removed; checkpoint cancelled");
                db.execute(
                    "UPDATE indexed_meetings SET source_mtime = 0 WHERE meeting_id = ?1",
                    [&id],
                )?;
                Ok(())
            })
        })
    }

    pub fn summary(&self, meeting: &Meeting) -> Result<Option<String>> {
        read_text(&self.meeting_dir(meeting).join(SUMMARY_FILE))
    }

    pub fn save_summary(&self, meeting: &Meeting, markdown: &str) -> Result<()> {
        write_atomic(
            &self.meeting_dir(meeting).join(SUMMARY_FILE),
            markdown.as_bytes(),
        )?;
        Ok(())
    }

    /// The user's own notes; empty when there are none.
    pub fn notes(&self, meeting: &Meeting) -> Result<String> {
        Ok(read_text(&self.meeting_dir(meeting).join(NOTES_FILE))?.unwrap_or_default())
    }

    /// Saves notes, deleting the file when they are blank.
    pub fn save_notes(&self, meeting: &Meeting, notes: &str) -> Result<()> {
        let path = self.meeting_dir(meeting).join(NOTES_FILE);
        if notes.trim().is_empty() {
            match fs::remove_file(&path) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
                _ => return Ok(()),
            }
        }
        write_atomic(&path, notes.as_bytes())?;
        Ok(())
    }

    /// Extracted outcomes in display order (`MeetingOutcomes.load`).
    ///
    /// macOS treats outcomes whose `transcriptRevision` no longer matches the
    /// transcript's SHA-256 (over Swift's exact JSON bytes) as stale. This
    /// port cannot reproduce those bytes, so it treats outcomes as current.
    pub fn outcomes(&self, meeting: &Meeting) -> Result<Option<MeetingOutcomes>> {
        let _ = meeting;
        Ok(None)
    }

    pub fn save_outcomes(&self, meeting: &Meeting, outcomes: &MeetingOutcomes) -> Result<()> {
        let _ = (meeting, outcomes);
        Ok(())
    }

    pub fn outcome_state(&self, meeting: &Meeting) -> Result<OutcomeState> {
        let _ = meeting;
        Ok(OutcomeState::default())
    }

    /// Status and corrections are evidence too (`OutcomeIndex.mutateEvidence`).
    pub fn save_outcome_state(&self, meeting: &Meeting, state: &OutcomeState) -> Result<()> {
        let _ = (meeting, state);
        Ok(())
    }

    /// Marks one extracted action open, done or deferred.
    pub fn set_action_status(
        &self,
        meeting: &Meeting,
        action_id: &str,
        status: ActionStatus,
    ) -> Result<()> {
        let mut state = self.outcome_state(meeting)?;
        let entry = state
            .actions
            .entry(action_id.to_string())
            .or_insert_with(|| ActionState::new(status));
        entry.status = status;
        entry.updated_at = Utc::now();
        entry.user_edited = true;
        self.save_outcome_state(meeting, &state)
    }

    // --------------------------------------------------------------- digest

    pub fn journal_path(&self, day: chrono::NaiveDate) -> PathBuf {
        self.paths()
            .journal_dir()
            .join(format!("{}.md", day.format("%Y-%m-%d")))
    }

    pub fn journal_markdown(&self, day: chrono::NaiveDate) -> Result<Option<String>> {
        read_text(&self.journal_path(day))
    }

    pub fn digest_meta(&self, day: chrono::NaiveDate) -> Result<Option<DigestMeta>> {
        read_json(
            &self
                .paths()
                .journal_dir()
                .join(format!("{}.meta.json", day.format("%Y-%m-%d"))),
        )
    }

    /// Writes the journal and its sidecar (journal first, as on macOS). An
    /// empty `journal_digest` and a missing `journal_modified_at` are filled
    /// in from the written journal.
    pub fn save_digest(
        &self,
        day: chrono::NaiveDate,
        markdown: &str,
        meta: &DigestMeta,
    ) -> Result<()> {
        let journal = self.journal_path(day);
        write_atomic(&journal, markdown.as_bytes())?;
        let mut meta = meta.clone();
        if meta.journal_digest.is_empty() {
            meta.journal_digest = sha256_hex(markdown.as_bytes());
        }
        if meta.journal_modified_at.is_none() {
            meta.journal_modified_at = fs::metadata(&journal)
                .and_then(|m| m.modified())
                .ok()
                .map(DateTime::<Utc>::from);
        }
        write_json(
            &self
                .paths()
                .journal_dir()
                .join(format!("{}.meta.json", day.format("%Y-%m-%d"))),
            &meta,
        )
    }
}

// ------------------------------------------------------------------ helpers

/// SHA-256 hex, as `ContentFingerprint.digest`.
/// Present while generated notes predate the transcript (`MeetingAttributionArtifacts`).
pub const REFRESH_MARKER: &str = "attribution-refresh-needed.json";

/// `Meeting.resolvingMergeRelationships`: the merged meeting each meeting is
/// folded into, in the same order. A source marker holds only while its
/// merged meeting still lists it; otherwise whichever merged meeting lists it
/// (the last by uppercase ID, as on macOS) wins, or none.
pub fn resolve_merge_relationships(meetings: &[Meeting]) -> Vec<Option<Uuid>> {
    use std::collections::{HashMap, HashSet};
    let mut by_id: Vec<&Meeting> = meetings.iter().collect();
    by_id.sort_by_key(|m| ids::uuid_upper(&m.id));
    let mut parents: HashMap<Uuid, Uuid> = HashMap::new();
    let mut sources: HashMap<Uuid, HashSet<Uuid>> = HashMap::new();
    for parent in by_id {
        let listed = parent.merged_source_meeting_ids.iter().flatten();
        sources.insert(parent.id, listed.clone().copied().collect());
        for source in listed.filter(|id| **id != parent.id) {
            parents.insert(*source, parent.id);
        }
    }
    meetings
        .iter()
        .map(|meeting| match meeting.merged_into_meeting_id {
            Some(parent)
                if parent != meeting.id
                    && sources
                        .get(&parent)
                        .is_some_and(|s| s.contains(&meeting.id)) =>
            {
                Some(parent)
            }
            _ => parents.get(&meeting.id).copied(),
        })
        .collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// `meetings/YYYY/MM/<folder>/meta.json` paths.
fn meeting_meta_files(meetings_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(years) = fs::read_dir(meetings_dir) else {
        return out;
    };
    for year in years.flatten().filter(|e| e.path().is_dir()) {
        let Ok(months) = fs::read_dir(year.path()) else {
            continue;
        };
        for month in months.flatten().filter(|e| e.path().is_dir()) {
            let Ok(folders) = fs::read_dir(month.path()) else {
                continue;
            };
            for folder in folders.flatten().filter(|e| e.path().is_dir()) {
                let meta = folder.path().join(META_FILE);
                if meta.is_file() {
                    out.push(meta);
                }
            }
        }
    }
    out
}

/// Removes storage owned by features removed from the current app and rewrites
/// old meeting metadata so deleted calendar/participant fields do not persist.
fn migrate_removed_storage(paths: &LibraryPaths) {
    for dir in ["people", "projects", "calendar"] {
        let path = paths.root().join(dir);
        if path.is_dir()
            && let Err(err) = fs::remove_dir_all(&path)
        {
            log::warn!("could not remove retired {dir} storage: {err}");
        }
    }
    for meta in meeting_meta_files(&paths.meetings_dir()) {
        let Ok(Some(meeting)) = read_json::<Meeting>(&meta) else {
            continue;
        };
        if let Err(err) = write_json(&meta, &meeting) {
            log::warn!(
                "could not rewrite retired meeting metadata {}: {err}",
                meta.display()
            );
        }
        if let Some(dir) = meta.parent() {
            for file in ["follow-up-draft.json", "speaker-suggestions.json"] {
                let path = dir.join(file);
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Deletes persisted screen/activity/action data from older installations.
fn migrate_removed_feature_data(db: &Connection, paths: &LibraryPaths) {
    for table in [
        "screen_embeddings",
        "ocr_metadata",
        "ocr_fts",
        "screen_bookmarks",
        "screenshots",
        "activity_blocks",
        "coding_agent_bursts",
    ] {
        if let Err(err) = db.execute_batch(&format!("DROP TABLE IF EXISTS {table};")) {
            log::warn!("could not remove retired {table} table: {err}");
        }
    }
    let activity = paths.root().join("activity");
    if activity.is_dir()
        && let Err(err) = fs::remove_dir_all(&activity)
    {
        log::warn!("could not remove retired screen captures: {err}");
    }
    for meta in meeting_meta_files(&paths.meetings_dir()) {
        if let Some(dir) = meta.parent() {
            for file in REMOVED_ACTION_FILES {
                let path = dir.join(file);
                if let Err(err) = fs::remove_file(path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    log::warn!("could not remove retired meeting action data: {err}");
                }
            }
        }
    }
}

pub fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("decoding {}", path.display())),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("reading {}", path.display())),
    }
}

/// Pretty-printed with sorted keys, like the macOS encoder.
pub fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    let value = serde_json::to_value(value)?;
    let bytes = serde_json::to_vec_pretty(&sort_keys(value))?;
    write_atomic(path, &bytes)?;
    Ok(())
}

fn sort_keys(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let sorted: std::collections::BTreeMap<String, serde_json::Value> =
                map.into_iter().map(|(k, v)| (k, sort_keys(v))).collect();
            serde_json::Value::Object(sorted.into_iter().collect())
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sort_keys).collect())
        }
        other => other,
    }
}

/// Write to a sibling temp file, flush, then rename over the target.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{file_name}.{}.tmp", Uuid::new_v4().simple()));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_classroom_bookmarks_round_trip_and_delete_with_the_meeting() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let meeting = Meeting::new(
            "Local lesson",
            "GetNotic",
            chrono::Utc::now(),
            "meetings/2026/12/local-lesson",
        );
        library.save_meeting(&meeting).unwrap();
        let bookmark = MeetingBookmark {
            id: Uuid::new_v4().to_string(),
            source_ranges: vec![MeetingBookmarkSourceRange {
                utterance_id: "local:1:teacher".into(),
                start: 0,
                end: 8,
            }],
            transcript_text: "Key idea".into(),
            translation_text: "重点".into(),
            speaker: "Teacher".into(),
            time_label: "00:12".into(),
            timestamp: 12.0,
            created_at: 1,
        };
        library
            .save_classroom_bookmark(&meeting, &bookmark)
            .unwrap();
        assert_eq!(
            library.classroom_bookmarks(&meeting).unwrap(),
            [bookmark.clone()]
        );
        library
            .delete_classroom_bookmark(&meeting, &bookmark.id)
            .unwrap();
        assert!(library.classroom_bookmarks(&meeting).unwrap().is_empty());
    }

    fn fixture_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../GetNoticTests/Fixtures/upgrade/0.10.9/library")
    }

    #[test]
    fn opening_library_removes_retired_screen_activity_and_action_data() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("activity/2026-11-06/shots")).unwrap();
        fs::write(root.join("activity/2026-11-06/shots/frame.jpg.enc"), b"old").unwrap();
        let meeting_dir = root.join("meetings/2026/11/meeting");
        fs::create_dir_all(&meeting_dir).unwrap();
        fs::write(meeting_dir.join(META_FILE), b"{}\n").unwrap();
        for file in REMOVED_ACTION_FILES {
            fs::write(meeting_dir.join(file), b"old").unwrap();
        }
        let db = Connection::open(root.join("getnoticv3.sqlite")).unwrap();
        db.execute_batch(
            "CREATE TABLE activity_blocks(id INTEGER);
             CREATE TABLE screenshots(id INTEGER);
             CREATE TABLE screen_bookmarks(id INTEGER);
             CREATE TABLE coding_agent_bursts(id INTEGER);
             CREATE VIRTUAL TABLE ocr_fts USING fts5(text);
             CREATE TABLE ocr_metadata(id INTEGER);
             CREATE TABLE screen_embeddings(id INTEGER);",
        )
        .unwrap();
        drop(db);

        let library = Library::open(LibraryPaths::new(root)).unwrap();
        library
            .with_db(|db| {
                for table in [
                    "activity_blocks",
                    "screenshots",
                    "screen_bookmarks",
                    "coding_agent_bursts",
                    "ocr_fts",
                    "ocr_metadata",
                    "screen_embeddings",
                ] {
                    let exists: bool = db.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = ?1)",
                        [table],
                        |row| row.get(0),
                    )?;
                    assert!(!exists, "retired table {table} remains");
                }
                Ok(())
            })
            .unwrap();
        assert!(!root.join("activity").exists());
        assert!(
            REMOVED_ACTION_FILES
                .iter()
                .all(|file| !meeting_dir.join(file).exists())
        );
    }

    #[test]
    fn reads_the_macos_upgrade_fixture() {
        let root = fixture_root();
        if !root.is_dir() {
            eprintln!("fixture missing at {}", root.display());
            return;
        }
        let library = Library::open_read_only(LibraryPaths::new(root)).unwrap();
        let meetings = library.list_meetings().unwrap();
        assert!(meetings.len() >= 10, "found {} meetings", meetings.len());
        let northwind = meetings
            .iter()
            .find(|m| m.title == "Customer call - Northwind")
            .unwrap();
        let transcript = library.transcript(northwind).unwrap().unwrap();
        assert_eq!(transcript.segments.len(), 3);
        let outcomes = library.outcomes(northwind).unwrap().unwrap();
        assert_eq!(outcomes.action_items.len(), 2);
        assert!(
            library
                .summary(northwind)
                .unwrap()
                .unwrap()
                .contains("## TL;DR")
        );
    }

    #[test]
    fn removed_meeting_metadata_is_dropped_on_save() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let folder = dir.path().join("meetings/2026/10/17-pricing-review");
        fs::create_dir_all(&folder).unwrap();
        let written = serde_json::json!({
            "appName": "Imported file",
            "calendarAgenda": "Pricing for Q1",
            "calendarEventID": "ABC#1792224000",
            "calendarParticipantIdentities": [{"emailAddress": "ana@example.com", "id": "p1", "name": "Ana"}],
            "calendarProvider": "eventkit",
            "calendarTitle": "Pricing review",
            "captureIntent": {"appBundleID": "us.zoom.xos", "systemAudioRequested": true},
            "endedAt": "2026-10-17T05:01:56Z",
            "hasSystemTrack": true,
            "id": "22222222-2222-4222-8222-222222222222",
            "importedFileNames": ["Pricing review.m4a"],
            "meetingURL": "https://zoom.us/j/123",
            "mergedSourceMeetingIDs": ["33333333-3333-4333-8333-333333333333"],
            "participantNameHints": ["Ana"],
            "recordedDuration": 900.5,
            "relativePath": "meetings/2026/10/17-pricing-review",
            "scheduledEndAt": "2026-10-17T05:30:00Z",
            "scheduledStartAt": "2026-10-17T04:30:00Z",
            "startedAt": "2026-10-17T04:36:56Z",
            "title": "Pricing review",
            "getnoticMeetingId": "remote-123"
        });
        fs::write(folder.join(META_FILE), written.to_string()).unwrap();

        let meeting = library.list_all_meetings().unwrap().pop().unwrap();
        assert!(meeting.is_imported());
        library.save_meeting(&meeting).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&fs::read(folder.join(META_FILE)).unwrap()).unwrap();
        for removed in [
            "calendarAgenda",
            "calendarEventID",
            "calendarParticipantIdentities",
            "calendarProvider",
            "calendarTitle",
            "captureIntent",
            "meetingURL",
            "participantNameHints",
            "scheduledEndAt",
            "scheduledStartAt",
        ] {
            assert!(saved.get(removed).is_none(), "{removed} was retained");
        }
        assert_eq!(saved["getnoticMeetingId"], "remote-123");
        assert_eq!(saved["title"], "Pricing review");
    }

    fn library_with_merge(dir: &Path) -> (Library, Meeting, Meeting, Meeting) {
        let library = Library::open(LibraryPaths::new(dir)).unwrap();
        let started = crate::time::now_seconds();
        let mut first = library.create_meeting("Part one", "Zoom", started).unwrap();
        let mut second = library.create_meeting("Part two", "Zoom", started).unwrap();
        let mut merged = library
            .create_meeting("Whole call", "Merged meetings", started)
            .unwrap();
        merged.merged_source_meeting_ids = Some(vec![first.id, second.id]);
        for source in [&mut first, &mut second] {
            source.merged_into_meeting_id = Some(merged.id);
            library.save_meeting(source).unwrap();
        }
        library.save_meeting(&merged).unwrap();
        library
            .with_db(|db| {
                for id in [first.id, second.id] {
                    db.execute(
                        "INSERT INTO deleted_meetings(meeting_id, deleted_at) VALUES (?1, 0)",
                        [ids::uuid_upper(&id)],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        (library, first, second, merged)
    }

    fn tombstoned(library: &Library) -> Vec<String> {
        library
            .with_db(|db| {
                let mut statement =
                    db.prepare("SELECT meeting_id FROM deleted_meetings ORDER BY meeting_id")?;
                let rows = statement.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .unwrap()
    }

    #[test]
    fn merge_sources_come_back_when_their_merged_meeting_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let (library, first, second, merged) = library_with_merge(dir.path());
        let visible: Vec<Uuid> = library
            .list_meetings()
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect();
        assert_eq!(visible, [merged.id]);

        // macOS Undo, or a crash part-way through it, removes the merged meeting first.
        fs::remove_dir_all(library.meeting_dir(&merged)).unwrap();
        let mut visible: Vec<Uuid> = library
            .list_meetings()
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect();
        visible.sort();
        let mut expected = vec![first.id, second.id];
        expected.sort();
        assert_eq!(visible, expected);
        let on_disk: Meeting = read_json(&library.meeting_dir(&first).join(META_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(on_disk.merged_into_meeting_id, None);
        assert_eq!(tombstoned(&library), [ids::uuid_upper(&merged.id)]);
    }

    #[test]
    fn a_source_the_merge_never_marked_is_still_folded() {
        let dir = tempfile::tempdir().unwrap();
        let (library, first, _, merged) = library_with_merge(dir.path());
        let mut unmarked = first.clone();
        unmarked.merged_into_meeting_id = None;
        library.save_meeting(&unmarked).unwrap();

        let read_only = Library::open_read_only(LibraryPaths::new(dir.path())).unwrap();
        assert_eq!(read_only.list_meetings().unwrap().len(), 1);
        let untouched: Meeting = read_json(&library.meeting_dir(&first).join(META_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(
            untouched.merged_into_meeting_id, None,
            "read-only libraries never write"
        );

        assert_eq!(library.list_meetings().unwrap().len(), 1);
        let repaired: Meeting = read_json(&library.meeting_dir(&first).join(META_FILE))
            .unwrap()
            .unwrap();
        assert_eq!(repaired.merged_into_meeting_id, Some(merged.id));
    }

    #[test]
    fn deleting_a_merged_meeting_deletes_its_sources_and_withdraws_memory() {
        let dir = tempfile::tempdir().unwrap();
        let (library, first, second, merged) = library_with_merge(dir.path());
        library.delete_meeting(&merged).unwrap();
        assert!(library.list_all_meetings().unwrap().is_empty());
        let mut expected: Vec<String> = [first.id, second.id, merged.id]
            .iter()
            .map(ids::uuid_upper)
            .collect();
        expected.sort();
        assert_eq!(tombstoned(&library), expected);
        let state = crate::evidence::read_state(dir.path()).unwrap();
        assert_eq!(state.revision, 1);
        let meetings: Vec<String> = state.invalidated_meetings.unwrap().into_keys().collect();
        assert_eq!(meetings, expected);
    }

    #[test]
    fn a_source_pointing_at_another_merge_stops_the_delete() {
        let dir = tempfile::tempdir().unwrap();
        let (library, mut first, _, merged) = library_with_merge(dir.path());
        first.merged_into_meeting_id = Some(Uuid::new_v4());
        library.save_meeting(&first).unwrap();
        assert!(library.delete_meeting(&merged).is_err());
        assert_eq!(library.list_all_meetings().unwrap().len(), 3);
    }

    #[test]
    fn transcript_is_kept_but_structured_action_writes_are_noops() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let meeting = library
            .create_meeting("Design review", "Zoom", crate::time::now_seconds())
            .unwrap();
        library
            .save_transcript(&meeting, &Transcript::default())
            .unwrap();
        assert!(library.outcomes(&meeting).unwrap().is_none());
        assert!(library.outcome_state(&meeting).unwrap().actions.is_empty());
        assert!(library.transcript(&meeting).unwrap().is_some());
    }

    #[test]
    fn delayed_checkpoint_cannot_restore_a_deleted_meeting_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let meeting = library
            .create_meeting("test", "test", crate::time::now_seconds())
            .unwrap();
        let transcript = Transcript::default();
        library.save_transcript(&meeting, &transcript).unwrap();
        library
            .checkpoint_transcript(&meeting, &transcript)
            .unwrap();
        library.delete_meeting(&meeting).unwrap();
        assert!(
            library
                .checkpoint_transcript(&meeting, &transcript)
                .is_err()
        );
        let count: i64 = library
            .with_db(|db| {
                Ok(
                    db.query_row("SELECT count(*) FROM meeting_transcripts", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn renamed_title_survives_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let mut meeting = library
            .create_meeting("Design review", "Zoom", crate::time::now_seconds())
            .unwrap();
        meeting.title = "季度复盘".into();
        library.save_meeting(&meeting).unwrap();
        let reloaded = library.list_meetings().unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].id, meeting.id);
        assert_eq!(reloaded[0].title, "季度复盘");
    }

    #[test]
    fn create_save_and_delete_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let started = crate::time::now_seconds();
        let meeting = library
            .create_meeting("Design review", "Zoom", started)
            .unwrap();
        let second = library
            .create_meeting("Design review", "Zoom", started)
            .unwrap();
        assert!(second.relative_path.ends_with("-2"));
        library
            .save_notes(&meeting, "Remember the caching layer")
            .unwrap();
        assert_eq!(
            library.notes(&meeting).unwrap(),
            "Remember the caching layer"
        );
        library.save_notes(&meeting, "   ").unwrap();
        assert_eq!(library.notes(&meeting).unwrap(), "");
        let meta = fs::read_to_string(library.meeting_dir(&meeting).join(META_FILE)).unwrap();
        assert!(meta.contains(&ids::uuid_upper(&meeting.id)));
        assert_eq!(library.list_meetings().unwrap().len(), 2);
        library.delete_meeting(&meeting).unwrap();
        assert_eq!(library.list_meetings().unwrap().len(), 1);
        assert!(
            matches!(library.find_meeting("latest").unwrap(), MeetingLookup::Found(m) if m.id == second.id)
        );
    }

    #[test]
    fn knowledge_search_and_ask_history_persist_in_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path());
        let library = Library::open(paths.clone()).unwrap();
        library
            .index_knowledge_source("note", "n-1", "Wedding plans", "嫁妆预算和婚礼安排")
            .unwrap();
        library
            .index_knowledge_source("audio", "a-1", "Budget meeting", "婚礼预算讨论")
            .unwrap();
        library
            .index_knowledge_source(
                "audio",
                "a-2",
                "Team meeting",
                "徐娇娇在会议中负责跟进项目进度。",
            )
            .unwrap();
        library
            .index_knowledge_source("summary", "a-1", "Budget meeting", "婚礼预算总结")
            .unwrap();
        let hits = library.search_knowledge("嫁妆", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source_id, "n-1");
        let wiki_hits = library
            .search_knowledge_from_sources("婚礼预算", 5, Some(&["note", "audio"]))
            .unwrap();
        assert_eq!(wiki_hits.len(), 1);
        assert_eq!(wiki_hits[0].source_type, "audio");
        let cjk_hits = library
            .search_knowledge_from_sources("徐娇娇做了什么？", 5, Some(&["audio"]))
            .unwrap();
        assert_eq!(cjk_hits[0].source_id, "a-2");
        assert!(
            library
                .search_knowledge_from_sources("婚礼预算", 5, Some(&[]))
                .unwrap()
                .is_empty()
        );
        library
            .replace_knowledge_graph_edges(&[
                ("note:n-1".into(), "audio:a-1".into()),
                ("note:n-1".into(), "note:n-2".into()),
                ("note:n-1".into(), "audio:a-2".into()),
            ])
            .unwrap();
        assert_eq!(
            library
                .knowledge_graph_neighbors(&["note:n-1".into()], 1)
                .unwrap(),
            vec!["audio:a-1"]
        );
        assert_eq!(
            library
                .knowledge_sources_by_graph_ids(&["audio:a-1".into()])
                .unwrap()[0]
                .source_type,
            "audio"
        );

        let session = library.create_ask_session("").unwrap();
        let citation = KnowledgeCitation {
            source_type: "note".into(),
            source_id: "n-1".into(),
            title: "Wedding plans".into(),
            excerpt: "嫁妆预算".into(),
        };
        library
            .add_ask_message(session.id, "user", "嫁妆预算是多少？", &[])
            .unwrap();
        library
            .add_ask_message(
                session.id,
                "assistant",
                "见来源。",
                std::slice::from_ref(&citation),
            )
            .unwrap();

        let reopened = Library::open(paths).unwrap();
        assert_eq!(
            reopened.list_ask_sessions(10).unwrap()[0].title,
            "嫁妆预算是多少？"
        );
        let messages = reopened.ask_messages(session.id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].citations, vec![citation.clone()]);

        reopened.rename_ask_session(session.id, "婚礼预算").unwrap();
        assert_eq!(reopened.list_ask_sessions(10).unwrap()[0].title, "婚礼预算");
        reopened.delete_ask_session(session.id).unwrap();
        assert!(reopened.list_ask_sessions(10).unwrap().is_empty());

        let wiki = reopened
            .upsert_wiki_page(
                None,
                "嫁妆预算",
                "# 嫁妆预算\n\n回答内容",
                std::slice::from_ref(&citation),
            )
            .unwrap();
        assert_eq!(
            reopened
                .wiki_page_for_source("note", "n-1")
                .unwrap()
                .unwrap()
                .id,
            wiki.id
        );
        assert!(
            reopened
                .search_knowledge("嫁妆", 5)
                .unwrap()
                .iter()
                .any(|hit| hit.source_type == "wiki")
        );
    }
}
