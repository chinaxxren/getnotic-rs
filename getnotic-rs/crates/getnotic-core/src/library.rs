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
use rusqlite::{Connection, OptionalExtension as _};
use uuid::Uuid;

use crate::ids;
use crate::model::*;
use crate::paths::LibraryPaths;

pub const META_FILE: &str = "meta.json";
pub const SUMMARY_FILE: &str = "summary.md";
pub const NOTES_FILE: &str = "notes.md";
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
        self.with_db(|db| {
            for meeting in meetings {
                let id = ids::uuid_upper(&meeting.id);
                db.execute(
                    "INSERT OR REPLACE INTO deleted_meetings(meeting_id, deleted_at) VALUES (?1, ?2)",
                    rusqlite::params![id, crate::time::to_epoch(Utc::now())],
                )?;
                crate::search::delete_documents(db, &id)?;
                db.execute("DELETE FROM indexed_meetings WHERE meeting_id = ?1", [&id])?;
                db.execute("DELETE FROM embeddings WHERE meeting_id = ?1", [&id])?;
                db.execute("DELETE FROM embedded_meetings WHERE meeting_id = ?1", [&id])?;
                db.execute("DELETE FROM pipeline_jobs WHERE meeting_id = ?1", [&id])?;
                db.execute("DELETE FROM meeting_transcripts WHERE meeting_id = ?1", [&id])?;
                db.execute("DELETE FROM official_transcripts WHERE meeting_id = ?1", [&id])?;
            }
            Ok(())
        })
    }

    /// Tombstones one meeting in the indexes, then removes its folder.
    pub(crate) fn remove_meeting(&self, meeting: &Meeting) -> Result<()> {
        self.tombstone_meetings(std::slice::from_ref(meeting))?;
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

    /// Stores the structured transcript in SQLite. Markdown is generated only
    /// in memory for presentation and is never persisted as a file.
    pub fn save_transcript(&self, meeting: &Meeting, transcript: &Transcript) -> Result<()> {
        let id = crate::ids::uuid_upper(&meeting.id);
        let value = serde_json::to_string(transcript).context("encoding transcript")?;
        crate::evidence::with_meeting_mutation(self.paths().root(), &[meeting], || {
            self.with_db(|db| {
                db.execute(
                    "INSERT INTO meeting_transcripts(meeting_id, transcript_json, updated_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(meeting_id) DO UPDATE SET transcript_json = excluded.transcript_json, updated_at = excluded.updated_at",
                    rusqlite::params![id, value, crate::time::to_epoch(chrono::Utc::now())],
                )?;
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
        if path.is_dir() {
            if let Err(err) = fs::remove_dir_all(&path) {
                log::warn!("could not remove retired {dir} storage: {err}");
            }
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
}
