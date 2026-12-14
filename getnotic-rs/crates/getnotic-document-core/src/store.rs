//! SQLite-backed document library under `~/Documents/Quiet.md`; assets and
//! crash-recovery copies remain ordinary files beside the database.

use crate::docxml;
use crate::model::Document;
use crate::time::now;
use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    pub created: u64,
    pub modified: u64,
    #[serde(default)]
    pub pinned: bool,
    /// Last time the document was opened, for 最近访问.
    #[serde(default)]
    pub opened: u64,
    /// 页宽设置, remembered per document.
    #[serde(default, skip_serializing_if = "PageWidth::is_standard")]
    pub width: PageWidth,
    /// Catalogue visibility is remembered independently of document headings.
    #[serde(default = "catalogue_closed_default")]
    pub catalogue_closed: bool,
    /// 父文档: the page this one hangs under in the 我的文档库 tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Keep the original folder field readable by older libraries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_folder_ids: Vec<String>,
    /// Position among its siblings (milliseconds of the last move); 0 falls
    /// back to `created`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub order: u64,
    /// 收藏时间 (0: not starred).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub starred: u64,
    /// 阅读模式, remembered per document like the page width.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading: bool,
    /// The 文档信息 row under the title.
    #[serde(default, skip_serializing_if = "InfoRow::is_default")]
    pub info: InfoRow,
    /// 隐藏引用列表 (the "…" menu's 显示引用列表 switch off).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refs_hidden: bool,
}

fn catalogue_closed_default() -> bool {
    true
}

impl Default for Meta {
    fn default() -> Self {
        Self {
            created: 0,
            modified: 0,
            pinned: false,
            opened: 0,
            width: PageWidth::default(),
            catalogue_closed: true,
            parent: None,
            folder_id: None,
            additional_folder_ids: Vec::new(),
            order: 0,
            starred: 0,
            reading: false,
            info: InfoRow::default(),
            refs_hidden: false,
        }
    }
}

/// The 文档信息 row under the title: which items it shows (选择要展示的文档信息)
/// and whether it is hidden altogether (隐藏文档信息).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfoRow {
    pub hidden: bool,
    pub created: bool,
    pub modified: bool,
}

impl Default for InfoRow {
    fn default() -> Self {
        InfoRow {
            hidden: false,
            created: false,
            modified: true,
        }
    }
}

impl InfoRow {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Meta {
    pub fn folder_ids(&self) -> impl Iterator<Item = &str> {
        self.folder_id
            .iter()
            .chain(&self.additional_folder_ids)
            .map(String::as_str)
    }

    fn add_folder(&mut self, id: &str) {
        if self.folder_id.is_none() {
            self.folder_id = Some(id.to_owned());
        } else if !self.folder_ids().any(|existing| existing == id) {
            self.additional_folder_ids.push(id.to_owned());
        }
    }

    fn retain_folders(&mut self, keep: impl Fn(&str) -> bool) {
        self.additional_folder_ids.retain(|id| keep(id));
        if self.folder_id.as_deref().is_none_or(|id| !keep(id)) {
            self.folder_id = self.additional_folder_ids.pop();
        }
    }

    /// Sort key among siblings: oldest first, moved pages last.
    pub fn sibling_key(&self) -> u64 {
        if self.order > 0 {
            self.order
        } else {
            self.created * 1000
        }
    }
}

/// Three page widths: 默认 (820px column), 较宽 (1020px), 全宽.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PageWidth {
    #[default]
    Standard,
    Wide,
    Full,
}

impl PageWidth {
    fn is_standard(&self) -> bool {
        *self == PageWidth::Standard
    }

    /// Max width of the content column; `None` fills the page.
    pub fn max(self) -> Option<f32> {
        match self {
            PageWidth::Standard => Some(820.),
            PageWidth::Wide => Some(1020.),
            PageWidth::Full => None,
        }
    }
}

/// Window-level UI state persisted in the document library database.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_note_size: Option<[f32; 2]>,
    /// Dragged sidebar width; `None` is the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    /// 隐藏引用列表's 不再提示.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refs_hide_no_ask: bool,
    /// 主页: list instead of grid, and the sort order ("visited" …).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub home_list: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_sort: Option<String>,
    /// Main window size, remembered like the quick note window's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[f32; 2]>,
}

/// A document in the 回收站, stored transactionally with its content.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trashed {
    pub meta: Meta,
    pub deleted: u64,
    /// The page whose deletion took this one along (`None`: deleted itself).
    /// Such pages are listed, restored and purged with that page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
}

/// A row of the 回收站 page: a deleted page and how many went with it.
#[derive(Clone, Debug)]
pub struct TrashEntry {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub deleted: u64,
    /// Where it was: its parent page, `None` for the top of 我的文档库.
    pub parent: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub created: u64,
    #[serde(default)]
    pub order: u64,
}

/// The 回收站 is emptied after 30 days.
pub const TRASH_DAYS: u64 = 30;

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: String,
    pub meta: Meta,
    pub title: String,
    /// 文档图标 emoji.
    pub icon: Option<String>,
    /// Plain text body, used for search and the list snippet.
    pub body: String,
    /// Its 日期提醒, for the system notifications.
    pub reminders: Vec<crate::model::InlineReminder>,
    /// Its @文档 mentions, for the 反向引用 of the documents they point at.
    pub links: Vec<crate::model::DocLink>,
}

pub struct Store {
    db: Connection,
    loaded: std::cell::RefCell<HashMap<String, String>>,
    /// Parsed plain-text projection, kept while the stored document is unchanged.
    parsed: HashMap<String, (String, Parsed)>,
    root: PathBuf,
    index: HashMap<String, Meta>,
    trash: HashMap<String, Trashed>,
    folders: HashMap<String, Folder>,
    /// Problems found while opening the library (a damaged index recovered
    /// from its backup …), for the window to tell the user once.
    pub warnings: Vec<String>,
}

/// The parts of an `Entry` that come from the document file.
#[derive(Clone)]
struct Parsed {
    title: String,
    icon: Option<String>,
    body: String,
    reminders: Vec<crate::model::InlineReminder>,
    links: Vec<crate::model::DocLink>,
}

/// One write to the indexes: several copies of the app may share a library
/// (builds tested side by side), so this is a short mutex, not a
/// single-instance guard. Released when the write is done.
struct WriteLock(std::fs::File);

impl Drop for WriteLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS documents (
    id TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    meta TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS trash (
    id TEXT PRIMARY KEY,
    content TEXT NOT NULL,
    meta TEXT NOT NULL,
    deleted INTEGER NOT NULL,
    root TEXT
);
CREATE TABLE IF NOT EXISTS folders (id TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS store_settings (id INTEGER PRIMARY KEY CHECK(id = 1), value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS store_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// Write `bytes` to `path` through a temporary file, so a crash leaves
/// either the old or the new contents.
fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let tmp = PathBuf::from(tmp);
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn read_meta_map(db: &Connection, table: &str) -> Result<HashMap<String, Meta>> {
    let sql = format!("SELECT id, meta FROM {table}");
    let mut statement = db.prepare(&sql)?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, value) = row?;
        Ok((id, serde_json::from_str(&value)?))
    })
    .collect()
}

fn read_trash_map(db: &Connection) -> Result<HashMap<String, Trashed>> {
    let mut statement = db.prepare("SELECT id, meta, deleted, root FROM trash")?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?.max(0) as u64,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    rows.map(|row| {
        let (id, value, deleted, root) = row?;
        Ok((
            id,
            Trashed {
                meta: serde_json::from_str(&value)?,
                deleted,
                root,
            },
        ))
    })
    .collect()
}

fn read_folder_map(db: &Connection) -> Result<HashMap<String, Folder>> {
    let mut statement = db.prepare("SELECT id, value FROM folders")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, value) = row?;
        Ok((id, serde_json::from_str(&value)?))
    })
    .collect()
}

fn read_legacy_json<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path) -> Result<T> {
    let Some(bytes) = std::fs::read(path).ok() else {
        return Ok(T::default());
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(value),
        Err(primary) => {
            let mut backup = path.as_os_str().to_owned();
            backup.push(".bak");
            let backup = PathBuf::from(backup);
            let backup_bytes = std::fs::read(&backup)
                .with_context(|| format!("{} 无法解析且没有可读备份: {primary}", path.display()))?;
            serde_json::from_slice(&backup_bytes)
                .with_context(|| format!("{} 及其备份均无法解析", path.display()))
        }
    }
}

fn migrate_legacy_library(db: &Connection, root: &std::path::Path) -> Result<usize> {
    let has_documents: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM documents LIMIT 1)",
        [],
        |row| row.get(0),
    )?;
    let has_trash: bool =
        db.query_row("SELECT EXISTS(SELECT 1 FROM trash LIMIT 1)", [], |row| {
            row.get(0)
        })?;
    let has_folders: bool =
        db.query_row("SELECT EXISTS(SELECT 1 FROM folders LIMIT 1)", [], |row| {
            row.get(0)
        })?;
    let has_settings: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM store_settings LIMIT 1)",
        [],
        |row| row.get(0),
    )?;
    if has_documents || has_trash || has_folders || has_settings {
        return Ok(0);
    }

    let docs_dir = root.join("docs");
    let legacy_files = docs_dir.is_dir()
        || root.join("index.json").is_file()
        || root.join("folders.json").is_file()
        || root.join("settings.json").is_file()
        || root.join("trash").join("index.json").is_file();
    if !legacy_files {
        return Ok(0);
    }

    let legacy_index: HashMap<String, Meta> = read_legacy_json(&root.join("index.json"))?;
    let legacy_folders: HashMap<String, Folder> = read_legacy_json(&root.join("folders.json"))?;
    let legacy_trash: HashMap<String, Trashed> = read_legacy_json(&root.join("trash/index.json"))?;
    let tx = db.unchecked_transaction()?;
    let mut migrated = 0;

    if let Ok(entries) = std::fs::read_dir(&docs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("xml") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("读取旧笔记 {} 失败", path.display()))?;
            docxml::parse(&content)
                .with_context(|| format!("解析旧笔记 {} 失败", path.display()))?;
            let metadata = legacy_index.get(id).cloned().unwrap_or_else(|| {
                let timestamp = entry
                    .metadata()
                    .ok()
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|duration| duration.as_secs())
                    .unwrap_or_else(now);
                Meta {
                    created: timestamp,
                    modified: timestamp,
                    ..Default::default()
                }
            });
            tx.execute(
                "INSERT OR IGNORE INTO documents(id, content, meta) VALUES (?1, ?2, ?3)",
                rusqlite::params![id, content, serde_json::to_string(&metadata)?],
            )?;
            migrated += 1;
        }
    }
    for (id, folder) in legacy_folders {
        tx.execute(
            "INSERT OR IGNORE INTO folders(id, value) VALUES (?1, ?2)",
            rusqlite::params![id, serde_json::to_string(&folder)?],
        )?;
    }
    if root.join("settings.json").is_file() || root.join("settings.json.bak").is_file() {
        let settings: Settings = read_legacy_json(&root.join("settings.json"))?;
        let value = serde_json::to_string(&settings)?;
        tx.execute(
            "INSERT OR IGNORE INTO store_settings(id, value) VALUES (1, ?1)",
            [value],
        )?;
    }
    let trash_dir = root.join("trash");
    if let Ok(entries) = std::fs::read_dir(&trash_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("xml") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let content = std::fs::read_to_string(&path)
                .with_context(|| format!("读取回收站笔记 {} 失败", path.display()))?;
            docxml::parse(&content)
                .with_context(|| format!("解析回收站笔记 {} 失败", path.display()))?;
            let timestamp = entry
                .metadata()
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs())
                .unwrap_or_else(now);
            let item = legacy_trash.get(id).cloned().unwrap_or(Trashed {
                meta: Meta {
                    created: timestamp,
                    modified: timestamp,
                    ..Default::default()
                },
                deleted: now(),
                root: None,
            });
            tx.execute(
            "INSERT OR IGNORE INTO trash(id, content, meta, deleted, root) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, content, serde_json::to_string(&item.meta)?, item.deleted as i64, item.root],
        )?;
            migrated += 1;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO store_meta(key, value) VALUES ('legacy_migration', 'completed')",
        [],
    )?;
    tx.commit()?;
    Ok(migrated)
}

/// Image path for an image block source (only local files are displayed).
pub fn image_path(src: &str) -> Option<PathBuf> {
    let p = PathBuf::from(src.strip_prefix("file://").unwrap_or(src));
    if p.is_absolute() {
        return Some(p);
    }
    // Relative to the library (`assets/…`); not a URI or a cloud token.
    (!src.is_empty() && !src.contains(':') && src.contains('/')).then(|| Store::root_dir().join(p))
}

/// Export only files belonging to this library, including after symlink resolution.
pub fn export_path(src: &str) -> Option<PathBuf> {
    export_path_in(&Store::root_dir(), src)
}

pub fn export_path_in(root: &std::path::Path, src: &str) -> Option<PathBuf> {
    let root = root.canonicalize().ok()?;
    let raw = std::path::Path::new(src.strip_prefix("file://").unwrap_or(src));
    let path = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    }
    .canonicalize()
    .ok()?;
    (path.starts_with(root) && path.is_file()).then_some(path)
}

pub const EXPORT_FILE_LIMIT: u64 = 256 * 1024 * 1024;

/// Bound the actual read as well as metadata: files can grow after inspection.
pub fn read_bounded(path: &std::path::Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    anyhow::ensure!(file.metadata()?.len() <= limit, "文件超过导出大小限制");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "文件超过导出大小限制");
    Ok(bytes)
}

impl Store {
    /// `QUIET_MD_HOME`, else a folder of
    /// its own in the user's Documents, where they can see and back it up.
    pub fn root_dir() -> PathBuf {
        std::env::var_os("QUIET_MD_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::document_dir()
                    .or_else(|| dirs::home_dir().map(|h| h.join("Documents")))
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("Quiet.md")
            })
    }

    /// Where pasted / inserted images are copied to.
    pub fn assets_dir() -> PathBuf {
        let d = Self::root_dir().join("assets");
        let _ = std::fs::create_dir_all(&d);
        d
    }

    pub fn open() -> Result<Self> {
        Self::open_at(Self::root_dir())
    }

    /// Read-only search projection for the GetNotic SQLite knowledge index.
    pub fn search_entries(&self) -> Result<Vec<Entry>> {
        let mut statement = self
            .db
            .prepare("SELECT id, content FROM documents ORDER BY rowid")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, xml) = row?;
            let doc = docxml::parse(&xml)?;
            Ok(Entry {
                meta: self.index.get(&id).cloned().unwrap_or_default(),
                id,
                title: doc.title.text.clone(),
                icon: doc.icon.clone(),
                body: doc.plain_text(),
                reminders: doc.reminders(),
                links: doc.doc_links(),
            })
        })
        .collect()
    }

    pub fn open_at(root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&root)?;
        let lock_file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(".lock"))?;
        lock_file.lock()?;
        let db = Connection::open(root.join("library.sqlite3"))?;
        db.execute_batch(SCHEMA)?;
        let migrated = migrate_legacy_library(&db, &root)?;
        let index = read_meta_map(&db, "documents")?;
        let trash = read_trash_map(&db)?;
        let folders = read_folder_map(&db)?;
        lock_file.unlock()?;
        let mut store = Store {
            db,
            root,
            index,
            trash,
            folders,
            warnings: if migrated > 0 {
                vec![format!(
                    "已从旧文档库导入 {migrated} 项数据；原始 XML/JSON 文件已保留"
                )]
            } else {
                vec![]
            },
            loaded: Default::default(),
            parsed: HashMap::new(),
        };
        if let Ok(entries) = std::fs::read_dir(store.recovery_dir()) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|x| x != "xml") {
                    continue;
                }
                let restored = (|| -> Result<()> {
                    let mut doc = docxml::parse(&std::fs::read_to_string(&path)?)?;
                    doc.title = crate::model::RichText::plain(format!(
                        "{} (recovered copy)",
                        doc.title.text
                    ));
                    store.create_from(&doc)?;
                    std::fs::remove_file(&path)?;
                    Ok(())
                })();
                store.warnings.push(match restored {
                    Ok(()) => "已恢复上次退出时未保存的文档副本".into(),
                    Err(e) => format!("恢复副本仍保留在 {}：{e}", path.display()),
                });
            }
        }
        Ok(store)
    }

    fn recovery_dir(&self) -> PathBuf {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.root.hash(&mut hash);
        dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("quiet-md/recovery")
            .join(format!("{:016x}", hash.finish()))
    }

    pub fn recover_later(&self, doc: &Document) -> Result<()> {
        let dir = self.recovery_dir();
        std::fs::create_dir_all(&dir)?;
        write_atomic(
            &dir.join(format!("{}.xml", uuid::Uuid::new_v4())),
            docxml::serialize(doc).as_bytes(),
        )
    }

    /// Take the library's write lock and adopt what other copies wrote since
    /// this one last looked. Every change is written through, so memory holds
    /// nothing the disk does not. A lock failure must never allow an unguarded write.
    fn begin_write(&mut self) -> Result<WriteLock> {
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))?;
        f.lock()?;
        self.index = read_meta_map(&self.db, "documents")?;
        self.trash = read_trash_map(&self.db)?;
        self.folders = read_folder_map(&self.db)?;
        Ok(WriteLock(f))
    }

    fn save_index(&self) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for (id, meta) in &self.index {
            tx.execute(
                "UPDATE documents SET meta = ?2 WHERE id = ?1",
                rusqlite::params![id, serde_json::to_string(meta)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn commit_folder(
        &mut self,
        id: &str,
        folder: Option<&Folder>,
        updates: HashMap<String, Meta>,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        if let Some(folder) = folder {
            tx.execute(
                "INSERT INTO folders(id, value) VALUES (?1, ?2) ON CONFLICT(id) DO UPDATE SET value=excluded.value",
                rusqlite::params![id, serde_json::to_string(folder)?],
            )?;
        } else {
            tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        }
        for (doc_id, meta) in &updates {
            tx.execute(
                "UPDATE documents SET meta = ?2 WHERE id = ?1",
                rusqlite::params![doc_id, serde_json::to_string(meta)?],
            )?;
        }
        tx.commit()?;
        self.index.extend(updates);
        if let Some(folder) = folder {
            self.folders.insert(id.to_owned(), folder.clone());
        } else {
            self.folders.remove(id);
        }
        Ok(())
    }

    pub fn list_folders(&self) -> Vec<Folder> {
        let mut folders: Vec<_> = self.folders.values().cloned().collect();
        folders.sort_by_key(|folder| (folder.order, folder.created, folder.name.to_lowercase()));
        folders
    }

    pub fn create_folder(&mut self, name: &str) -> Result<Folder> {
        self.save_folder(None, name, &[], &[])
    }

    pub fn rename_folder(&mut self, id: &str, name: &str) -> Result<()> {
        self.save_folder(Some(id), name, &[], &[]).map(|_| ())
    }

    pub fn save_folder(
        &mut self,
        id: Option<&str>,
        name: &str,
        add: &[String],
        remove: &[String],
    ) -> Result<Folder> {
        let name = name.trim();
        anyhow::ensure!(!name.is_empty(), "文件夹名称不能为空");
        anyhow::ensure!(name.chars().count() <= 80, "文件夹名称过长");
        let _lock = self.begin_write()?;
        let folder = if let Some(id) = id {
            let mut folder = self.folders.get(id).context("文件夹不存在")?.clone();
            folder.name = name.to_string();
            folder
        } else {
            let created = now();
            Folder {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.to_string(),
                created,
                order: created,
            }
        };
        let mut updates = HashMap::new();
        for doc_id in add {
            let mut meta = self.index.get(doc_id).context("文档不存在")?.clone();
            meta.add_folder(&folder.id);
            updates.insert(doc_id.clone(), meta);
        }
        for doc_id in remove {
            let mut meta = self.index.get(doc_id).context("文档不存在")?.clone();
            meta.retain_folders(|id| id != folder.id);
            updates.insert(doc_id.clone(), meta);
        }
        self.commit_folder(&folder.id, Some(&folder), updates)?;
        Ok(folder)
    }

    pub fn change_folders(&mut self, id: &str, add: Option<&str>, remove: &[String]) -> Result<()> {
        let _lock = self.begin_write()?;
        let mut meta = self.index.get(id).context("文档不存在")?.clone();
        meta.retain_folders(|folder| !remove.iter().any(|r| r == folder));
        if let Some(folder) = add {
            anyhow::ensure!(self.folders.contains_key(folder), "文件夹不存在");
            meta.add_folder(folder);
        }
        self.db.execute(
            "UPDATE documents SET meta = ?2 WHERE id = ?1",
            rusqlite::params![id, serde_json::to_string(&meta)?],
        )?;
        self.index.insert(id.to_owned(), meta);
        Ok(())
    }

    pub fn delete_folder(&mut self, id: &str) -> Result<()> {
        let _lock = self.begin_write()?;
        anyhow::ensure!(self.folders.contains_key(id), "文件夹不存在");
        let mut updates = HashMap::new();
        for (doc_id, meta) in &self.index {
            if meta.folder_ids().any(|folder| folder == id) {
                let mut meta = meta.clone();
                meta.retain_folders(|folder| folder != id);
                updates.insert(doc_id.clone(), meta);
            }
        }
        self.commit_folder(id, None, updates)
    }

    pub fn set_folder(&mut self, id: &str, folder_id: Option<&str>) -> Result<Meta> {
        let _lock = self.begin_write()?;
        if let Some(folder_id) = folder_id {
            anyhow::ensure!(self.folders.contains_key(folder_id), "文件夹不存在");
        }
        let meta = self
            .index
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("文档不存在"))?;
        meta.folder_id = folder_id.map(str::to_string);
        meta.additional_folder_ids.clear();
        meta.order = now();
        let meta = meta.clone();
        self.save_index()?;
        Ok(meta)
    }

    /// All active documents in the SQLite library.
    pub fn list(&mut self) -> Vec<Entry> {
        let _lock = match self.begin_write() {
            Ok(lock) => Some(lock),
            Err(e) => {
                self.warnings.push(format!("无法锁定文档库：{e}"));
                None
            }
        };
        let mut out = vec![];
        let Ok(mut statement) = self
            .db
            .prepare("SELECT id, content FROM documents ORDER BY rowid")
        else {
            self.warnings.push("无法读取 SQLite 笔记库".into());
            return out;
        };
        let Ok(rows) = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }) else {
            self.warnings.push("无法读取 SQLite 笔记记录".into());
            return out;
        };
        let mut dirty = false;
        for row in rows {
            let Ok((id, xml)) = row else {
                self.warnings.push("SQLite 笔记记录读取不完整".into());
                continue;
            };
            let parsed = match self.parsed.get(&id).filter(|cached| cached.0 == xml) {
                Some(cached) => cached.1.clone(),
                None => {
                    let doc = docxml::parse(&xml).unwrap_or_default();
                    let parsed = Parsed {
                        title: doc.title.text.clone(),
                        icon: doc.icon.clone(),
                        body: doc.plain_text(),
                        reminders: doc.reminders(),
                        links: doc.doc_links(),
                    };
                    self.parsed.insert(id.clone(), (xml, parsed.clone()));
                    parsed
                }
            };
            let meta = self.index.entry(id.clone()).or_insert_with(|| {
                dirty = true;
                let m = now();
                Meta {
                    created: m,
                    modified: m,
                    ..Default::default()
                }
            });
            let Parsed {
                title,
                icon,
                body,
                reminders,
                links,
            } = parsed;
            out.push(Entry {
                id,
                meta: meta.clone(),
                title,
                icon,
                body,
                reminders,
                links,
            });
        }
        let seen: std::collections::HashSet<&str> = out.iter().map(|e| e.id.as_str()).collect();
        self.loaded
            .borrow_mut()
            .retain(|id, _| seen.contains(id.as_str()));
        self.parsed.retain(|id, _| seen.contains(id.as_str()));
        if dirty && _lock.is_some() {
            let _ = self.save_index();
        }
        out
    }

    pub fn load(&self, id: &str) -> Result<Document> {
        let xml: String =
            self.db
                .query_row("SELECT content FROM documents WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
        docxml::parse(&xml)
    }

    /// Only opening an editor establishes a new save baseline; previews must
    /// not hide external changes from an already open editor.
    pub fn load_for_edit(&self, id: &str, shared: bool) -> Result<Document> {
        let xml: String =
            self.db
                .query_row("SELECT content FROM documents WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
        let doc = docxml::parse(&xml)?;
        if !shared {
            self.loaded.borrow_mut().insert(id.to_string(), xml);
        }
        Ok(doc)
    }

    pub fn save(&mut self, id: &str, doc: &Document) -> Result<Meta> {
        let _lock = self.begin_write()?;
        self.save_now(id, doc, None)
    }

    pub fn save_draft(&mut self, id: &str, doc: &Document, mut meta: Meta) -> Result<Meta> {
        let _lock = self.begin_write()?;
        meta.retain_folders(|id| self.folders.contains_key(id));
        self.save_now(id, doc, Some(meta))
    }

    /// `save` for callers that already hold the write lock.
    fn save_now(&mut self, id: &str, doc: &Document, initial_meta: Option<Meta>) -> Result<Meta> {
        // Keep an empty document representable after a save/reload cycle.
        let mut normalized = doc.clone();
        if normalized.blocks.is_empty() {
            normalized.blocks.push(crate::model::Block::text(""));
        }
        let xml = docxml::serialize(&normalized);
        if let Some(previous) = self.loaded.borrow().get(id) {
            let disk: String =
                self.db
                    .query_row("SELECT content FROM documents WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
            anyhow::ensure!(
                &disk == previous || disk == xml,
                "文档已被另一个实例修改，未覆盖磁盘内容。请另存副本或重新载入磁盘版本"
            );
        }
        let meta = self.index.entry(id.to_string()).or_insert_with(|| {
            initial_meta.unwrap_or_else(|| Meta {
                created: now(),
                ..Default::default()
            })
        });
        meta.modified = now();
        self.db.execute(
            "INSERT INTO documents(id, content, meta) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET content=excluded.content, meta=excluded.meta",
            rusqlite::params![id, xml, serde_json::to_string(meta)?],
        )?;
        self.loaded.borrow_mut().insert(id.to_string(), xml);
        self.parsed.remove(id);
        let m = meta.clone();
        self.save_index()?;
        Ok(m)
    }

    pub fn create(&mut self) -> Result<(String, Document)> {
        let doc = Document::default();
        let id = self.create_from(&doc)?;
        Ok((id, doc))
    }

    /// Save `doc` as a new document (创建副本, import).
    pub fn create_from(&mut self, doc: &Document) -> Result<String> {
        let id = uuid::Uuid::new_v4().to_string();
        let _lock = self.begin_write()?;
        self.save_now(&id, doc, None)?;
        Ok(id)
    }

    /// Size of the stored document content, plus referenced local assets.
    pub fn size_of(&self, id: &str, doc: &Document) -> u64 {
        let mut n: u64 = self
            .db
            .query_row(
                "SELECT length(content) FROM documents WHERE id = ?1",
                [id],
                |row| row.get::<_, i64>(0).map(|value| value.max(0) as u64),
            )
            .unwrap_or(0);
        for src in doc.asset_sources() {
            if let Some(p) = image_path(&src) {
                n += std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            }
        }
        n
    }

    /// Move a document to the 回收站; `root` is the page whose deletion
    /// takes it along (`None`: deleted itself).
    pub fn delete(&mut self, id: &str, root: Option<&str>) -> Result<()> {
        let _lock = self.begin_write()?;
        let content: String =
            self.db
                .query_row("SELECT content FROM documents WHERE id = ?1", [id], |row| {
                    row.get(0)
                })?;
        let meta = self.index.get(id).cloned().unwrap_or_default();
        let deleted = now();
        let tx = self.db.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO trash(id, content, meta, deleted, root) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                id,
                content,
                serde_json::to_string(&meta)?,
                deleted as i64,
                root
            ],
        )?;
        tx.execute("DELETE FROM documents WHERE id = ?1", [id])?;
        tx.commit()?;
        self.trash.insert(
            id.to_string(),
            Trashed {
                meta,
                deleted,
                root: root.map(str::to_string),
            },
        );
        self.index.remove(id);
        self.loaded.borrow_mut().remove(id);
        self.parsed.remove(id);
        Ok(())
    }

    /// `id` and the pages deleted along with it.
    fn trash_group(&self, id: &str) -> Vec<String> {
        let mut out = vec![id.to_string()];
        out.extend(
            self.trash
                .iter()
                .filter(|(k, t)| t.root.as_deref() == Some(id) && k.as_str() != id)
                .map(|(k, _)| k.clone()),
        );
        out
    }

    /// The 回收站, newest first: one row per deleted page (its child pages
    /// ride along). Pages past 30 days are removed for good.
    pub fn list_trash(&mut self) -> Vec<TrashEntry> {
        let _lock = match self.begin_write() {
            Ok(lock) => Some(lock),
            Err(e) => {
                self.warnings.push(format!("无法锁定文档库：{e}"));
                None
            }
        };
        let cutoff = now().saturating_sub(TRASH_DAYS * 86_400);
        let expired: Vec<String> = self
            .trash
            .iter()
            .filter(|(_, t)| t.deleted <= cutoff)
            .map(|(k, _)| k.clone())
            .collect();
        for id in expired.into_iter().filter(|_| _lock.is_some()) {
            if let Err(error) = self.db.execute("DELETE FROM trash WHERE id = ?1", [&id]) {
                self.warnings
                    .push(format!("无法清理过期回收站文档 {id}：{error}"));
            } else {
                self.trash.remove(&id);
            }
        }
        let mut out: Vec<TrashEntry> = self
            .trash
            .iter()
            .filter(|(_, t)| t.root.as_ref().is_none_or(|r| !self.trash.contains_key(r)))
            .map(|(id, t)| {
                let content: String = self
                    .db
                    .query_row("SELECT content FROM trash WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })
                    .unwrap_or_default();
                let doc = docxml::parse(&content).unwrap_or_default();
                TrashEntry {
                    id: id.clone(),
                    title: doc.title.text.clone(),
                    icon: doc.icon.clone(),
                    deleted: t.deleted,
                    parent: t.meta.parent.clone(),
                }
            })
            .collect();
        out.sort_by(|a, b| b.deleted.cmp(&a.deleted).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// 恢复: put a deleted page (and the pages that went with it) back. True
    /// when its parent page is gone, so it landed at the top of 我的文档库.
    pub fn restore(&mut self, id: &str) -> Result<bool> {
        let _lock = self.begin_write()?;
        let group = self.trash_group(id);
        let mut index = self.index.clone();
        let parent = self.trash.get(id).and_then(|t| t.meta.parent.clone());
        let moved = parent.is_some_and(|p| !self.index_has(&p));
        let tx = self.db.unchecked_transaction()?;
        for k in &group {
            let Some(t) = self.trash.get(k) else { continue };
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM documents WHERE id = ?1)",
                [k],
                |row| row.get(0),
            )?;
            anyhow::ensure!(!exists, "文档库已存在同名文档，未覆盖：{k}");
            let mut meta = t.meta.clone();
            meta.retain_folders(|folder| self.folders.contains_key(folder));
            if k == id && moved {
                meta.parent = None;
            }
            let content: String =
                tx.query_row("SELECT content FROM trash WHERE id = ?1", [k], |row| {
                    row.get(0)
                })?;
            tx.execute(
                "INSERT INTO documents(id, content, meta) VALUES (?1, ?2, ?3)",
                rusqlite::params![k, content, serde_json::to_string(&meta)?],
            )?;
            tx.execute("DELETE FROM trash WHERE id = ?1", [k])?;
            index.insert(k.clone(), meta);
        }
        tx.commit()?;
        self.index = index;
        for k in &group {
            self.trash.remove(k);
        }
        Ok(moved)
    }

    fn index_has(&self, id: &str) -> bool {
        self.index.contains_key(id)
            && self
                .db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM documents WHERE id = ?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap_or(false)
    }

    /// 彻底删除 a page from the 回收站, with the pages that went with it.
    pub fn purge(&mut self, id: &str) -> Result<()> {
        let _lock = self.begin_write()?;
        let tx = self.db.unchecked_transaction()?;
        for k in self.trash_group(id) {
            tx.execute("DELETE FROM trash WHERE id = ?1", [&k])?;
            self.trash.remove(&k);
        }
        tx.commit()?;
        Ok(())
    }

    /// Permanently delete every document in the trash, including grouped children.
    pub fn empty_trash(&mut self) -> Result<()> {
        let _lock = self.begin_write()?;
        self.db.execute("DELETE FROM trash", [])?;
        self.trash.clear();
        Ok(())
    }

    /// Import an external DocxXML document under a fresh id.
    pub fn import(&mut self, path: &std::path::Path) -> Result<String> {
        let xml = std::fs::read_to_string(path)?;
        self.create_from(&docxml::parse(&xml)?)
    }

    pub fn set_width(&mut self, id: &str, width: PageWidth) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.width = width;
        }
        self.save_index()
    }

    pub fn update_meta(&mut self, id: &str, f: impl FnOnce(&mut Meta)) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            f(m);
        }
        self.save_index()
    }

    pub fn set_catalogue(&mut self, id: &str, pinned: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.catalogue_closed = !pinned;
        }
        self.save_index()
    }

    pub fn settings(&self) -> Settings {
        self.db
            .query_row("SELECT value FROM store_settings WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .ok()
            .and_then(|value| serde_json::from_str(&value).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, s: &Settings) -> Result<()> {
        self.db.execute(
            "INSERT INTO store_settings(id, value) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET value=excluded.value",
            [serde_json::to_string(s)?],
        )?;
        Ok(())
    }

    /// 重命名 a document that isn't open: rewrite its title on disk.
    pub fn rename(&mut self, id: &str, title: &str) -> Result<Meta> {
        let _lock = self.begin_write()?;
        let mut doc = self.load(id)?;
        doc.title = crate::model::RichText::plain(title);
        self.save_now(id, &doc, None)
    }

    /// Note that `id` was just opened.
    pub fn touch(&mut self, id: &str) -> Option<Meta> {
        let _lock = self.begin_write().ok()?;
        let m = self.index.get_mut(id)?;
        m.opened = now();
        let m = m.clone();
        let _ = self.save_index();
        Some(m)
    }

    /// 移动到: hang `id` under `parent` (`None` = top level of 我的文档库), as its last child.
    pub fn set_parent(&mut self, id: &str, parent: Option<&str>) -> Result<Meta> {
        let _lock = self.begin_write()?;
        let m = self
            .index
            .get_mut(id)
            .ok_or_else(|| anyhow::anyhow!("文档不存在"))?;
        m.parent = parent.map(str::to_string);
        m.order = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let m = m.clone();
        self.save_index()?;
        Ok(m)
    }

    /// 收藏 / 取消收藏; returns the new 收藏时间 (0: not starred).
    pub fn set_starred(&mut self, id: &str, on: bool) -> Result<u64> {
        let _lock = self.begin_write()?;
        let t = if on { now() } else { 0 };
        if let Some(m) = self.index.get_mut(id) {
            m.starred = t;
        }
        self.save_index()?;
        Ok(t)
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<()> {
        let _lock = self.begin_write()?;
        if let Some(m) = self.index.get_mut(id) {
            m.pinned = pinned;
        }
        self.save_index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library in a fresh temporary folder, removed on drop.
    struct Lib(PathBuf);

    impl Lib {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("fdl-test-{name}-{}", uuid::Uuid::new_v4()));
            Lib(d)
        }
        fn open(&self) -> Store {
            Store::open_at(self.0.clone()).unwrap()
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn doc(title: &str) -> Document {
        Document {
            title: crate::model::RichText::plain(title),
            ..Default::default()
        }
    }

    #[test]
    fn knowledge_projection_reads_edits_and_trash_and_propagates_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(dir.path().to_path_buf()).unwrap();
        let (id, mut doc) = store.create().unwrap();
        doc.title = crate::model::RichText::plain("Changed title");
        store.save(&id, &doc).unwrap();
        assert_eq!(store.search_entries().unwrap()[0].title, "Changed title");
        store.delete(&id, None).unwrap();
        assert!(store.search_entries().unwrap().is_empty());
        store.restore(&id).unwrap();
        assert_eq!(store.search_entries().unwrap().len(), 1);
        store
            .db
            .execute(
                "UPDATE documents SET content = '<document><p>broken</document>' WHERE id = ?1",
                [&id],
            )
            .unwrap();
        assert!(store.search_entries().is_err());
    }

    #[test]
    fn failed_lock_never_writes() {
        let lib = Lib::new("lock-failure");
        let mut s = lib.open();
        let id = s.create_from(&doc("original")).unwrap();
        std::fs::remove_file(lib.0.join(".lock")).unwrap();
        std::fs::create_dir(lib.0.join(".lock")).unwrap();
        assert!(s.save(&id, &doc("lost")).is_err());
        assert_eq!(s.load(&id).unwrap().title.text, "original");
        assert!(s.create_from(&doc("new")).is_err());
        assert!(s.delete(&id, None).is_err());
        assert_eq!(s.list().len(), 1);
    }

    #[test]
    fn recovery_preserves_both_versions_and_is_consumed_once() {
        let lib = Lib::new("recovery");
        let mut s = lib.open();
        let id = s.create_from(&doc("disk")).unwrap();
        s.recover_later(&doc("unsaved")).unwrap();
        let recovery = s.recovery_dir();
        drop(s);
        let mut s = lib.open();
        assert_eq!(s.load(&id).unwrap().title.text, "disk");
        assert!(
            s.list()
                .iter()
                .any(|e| e.title == "unsaved (recovered copy)")
        );
        assert_eq!(s.list().len(), 2);
        drop(s);
        assert_eq!(lib.open().list().len(), 2);
        std::fs::remove_dir_all(recovery).unwrap();
    }

    #[test]
    fn atomic_write_cleans_failed_temporary_files() {
        let lib = Lib::new("atomic-failure");
        std::fs::create_dir_all(lib.0.join("target")).unwrap();
        assert!(write_atomic(&lib.0.join("target"), b"new").is_err());
        assert_eq!(std::fs::read_dir(&lib.0).unwrap().count(), 1);
    }

    #[test]
    fn exports_stay_in_library_and_reads_are_bounded() {
        let lib = Lib::new("export");
        let outside = Lib::new("outside");
        std::fs::create_dir_all(lib.0.join("assets")).unwrap();
        std::fs::create_dir_all(&outside.0).unwrap();
        std::fs::write(lib.0.join("assets/good"), b"1234").unwrap();
        std::fs::write(outside.0.join("secret"), b"secret").unwrap();
        assert!(export_path_in(&lib.0, "assets/good").is_some());
        assert!(export_path_in(&lib.0, &outside.0.join("secret").to_string_lossy()).is_none());
        let traversal = format!(
            "../{}/secret",
            outside.0.file_name().unwrap().to_string_lossy()
        );
        assert!(export_path_in(&lib.0, &traversal).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside.0, lib.0.join("assets/link")).unwrap();
            assert!(export_path_in(&lib.0, "assets/link/secret").is_none());
        }
        assert!(read_bounded(&lib.0.join("assets/good"), 3).is_err());
        assert_eq!(
            read_bounded(&lib.0.join("assets/good"), 4).unwrap(),
            b"1234"
        );
    }

    #[test]
    fn save_list_and_reopen() {
        let lib = Lib::new("basic");
        let mut s = lib.open();
        assert!(s.warnings.is_empty());
        let id = s.create_from(&doc("一")).unwrap();
        s.set_pinned(&id, true).unwrap();
        let mut s = lib.open();
        let list = s.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].title, "一");
        assert!(list[0].meta.pinned);
        assert!(lib.0.join("library.sqlite3").is_file());
        assert!(!lib.0.join("docs").exists());
    }

    #[test]
    fn list_reads_external_database_changes_and_keeps_unchanged_cache() {
        let lib = Lib::new("listcache");
        let mut s = lib.open();
        let a = s.create_from(&doc("一")).unwrap();
        let b = s.create_from(&doc("二")).unwrap();
        assert_eq!(s.list().len(), 2);
        let mut other = lib.open();
        other.save(&b, &doc("二改")).unwrap();
        s.parsed.get_mut(&a).unwrap().1.title = "缓存".into();
        let titles = |s: &mut Store| {
            let mut t: Vec<_> = s.list().into_iter().map(|e| e.title).collect();
            t.sort();
            t
        };
        assert_eq!(titles(&mut s), ["二改", "缓存"]);
        // Saving or deleting through the store is visible on the next read.
        s.save(&a, &doc("一改")).unwrap();
        assert_eq!(titles(&mut s), ["一改", "二改"]);
        s.delete(&b, None).unwrap();
        assert_eq!(titles(&mut s), ["一改"]);
        assert_eq!(s.parsed.len(), 1);
    }

    #[test]
    fn notes_and_metadata_have_no_sidecar_json_files() {
        let lib = Lib::new("sqlite-only");
        let mut store = lib.open();
        let id = store.create_from(&doc("SQLite note")).unwrap();
        store.set_pinned(&id, true).unwrap();
        store.save_settings(&Settings::default()).unwrap();
        let mut reopened = lib.open();
        assert_eq!(reopened.load(&id).unwrap().title.text, "SQLite note");
        assert!(reopened.list().first().unwrap().meta.pinned);
        assert!(!lib.0.join("docs").exists());
        assert!(!lib.0.join("index.json").exists());
        assert!(!lib.0.join("settings.json").exists());
    }

    #[test]
    fn migrates_legacy_xml_and_json_into_sqlite_once() {
        let lib = Lib::new("legacy-migration");
        std::fs::create_dir_all(lib.0.join("docs")).unwrap();
        std::fs::create_dir_all(lib.0.join("trash")).unwrap();
        let id = "legacy-note";
        std::fs::write(
            lib.0.join("docs").join(format!("{id}.xml")),
            docxml::serialize(&doc("旧笔记")),
        )
        .unwrap();
        let mut meta = HashMap::new();
        meta.insert(
            id.to_string(),
            Meta {
                pinned: true,
                ..Default::default()
            },
        );
        std::fs::write(lib.0.join("index.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let folder = Folder {
            id: "folder-1".into(),
            name: "旧文件夹".into(),
            created: 1,
            order: 1,
        };
        let mut folders = HashMap::new();
        folders.insert(folder.id.clone(), folder);
        std::fs::write(
            lib.0.join("folders.json"),
            serde_json::to_vec(&folders).unwrap(),
        )
        .unwrap();
        std::fs::write(
            lib.0.join("settings.json"),
            serde_json::to_vec(&Settings::default()).unwrap(),
        )
        .unwrap();

        let mut store = lib.open();
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.load(id).unwrap().title.text, "旧笔记");
        assert!(store.list()[0].meta.pinned);
        assert_eq!(store.list_folders()[0].name, "旧文件夹");
        assert!(
            store
                .warnings
                .iter()
                .any(|warning| warning.contains("导入"))
        );
        drop(store);

        let reopened = lib.open();
        assert!(reopened.warnings.is_empty());
        assert!(lib.0.join("docs").join(format!("{id}.xml")).is_file());
        assert!(lib.0.join("index.json").is_file());
    }

    #[test]
    fn trash_round_trip() {
        let lib = Lib::new("trash");
        let mut s = lib.open();
        let a = s.create_from(&doc("父")).unwrap();
        let b = s.create_from(&doc("子")).unwrap();
        s.set_parent(&b, Some(&a)).unwrap();
        s.delete(&b, Some(&a)).unwrap();
        s.delete(&a, None).unwrap();
        assert!(s.list().is_empty());
        let t = s.list_trash();
        assert_eq!(t.len(), 1, "the child rides along with its parent");
        assert_eq!(t[0].title, "父");
        let mut s = lib.open();
        assert!(!s.restore(&a).unwrap());
        let list = s.list();
        assert_eq!(list.len(), 2);
        assert_eq!(
            list.iter()
                .find(|e| e.id == b)
                .unwrap()
                .meta
                .parent
                .as_deref(),
            Some(a.as_str())
        );
        assert!(s.list_trash().is_empty());
    }

    #[test]
    fn empty_trash_removes_all_deleted_documents_and_keeps_active_notes() {
        let lib = Lib::new("empty-trash");
        let mut store = lib.open();
        let active = store.create_from(&doc("Active")).unwrap();
        let root = store.create_from(&doc("Deleted parent")).unwrap();
        let child = store.create_from(&doc("Deleted child")).unwrap();
        store.set_parent(&child, Some(&root)).unwrap();
        store.delete(&child, Some(&root)).unwrap();
        store.delete(&root, None).unwrap();
        let mut other = lib.open();
        let separate = other.create_from(&doc("Also deleted")).unwrap();
        other.delete(&separate, None).unwrap();

        store.empty_trash().unwrap();
        store.empty_trash().unwrap();
        assert!(store.trash.is_empty());
        drop(store);
        let mut reopened = lib.open();
        assert!(
            reopened.trash.is_empty(),
            "grouped children must also be removed"
        );
        assert_eq!(reopened.list().len(), 1);
        assert_eq!(reopened.load(&active).unwrap().title.text, "Active");
    }

    #[test]
    fn folders_move_notes_and_unfile_on_delete() {
        let lib = Lib::new("folders");
        let mut store = lib.open();
        let id = store.create_from(&doc("笔记")).unwrap();
        let folder = store.create_folder("项目").unwrap();
        store.set_folder(&id, Some(&folder.id)).unwrap();
        assert_eq!(store.list_folders()[0].name, "项目");
        assert_eq!(
            store.list()[0].meta.folder_id.as_deref(),
            Some(folder.id.as_str())
        );
        store.delete_folder(&folder.id).unwrap();
        assert!(store.list_folders().is_empty());
        assert!(store.list()[0].meta.folder_id.is_none());
    }

    #[test]
    fn folder_edits_keep_existing_memberships_across_reopen_and_trash() {
        let lib = Lib::new("multiple-folders");
        let mut store = lib.open();
        let a = store.create_from(&doc("First")).unwrap();
        let b = store.create_from(&doc("Second")).unwrap();
        let work = store.create_folder("Work").unwrap();
        store.set_folder(&a, Some(&work.id)).unwrap();
        let shared = store
            .save_folder(None, "Shared", &[a.clone(), b.clone()], &[])
            .unwrap();
        let mut store = lib.open();
        assert_eq!(
            store.index[&a].folder_ids().collect::<Vec<_>>(),
            [work.id.as_str(), shared.id.as_str()]
        );
        assert!(
            store
                .save_folder(
                    Some(&shared.id),
                    "Wrong",
                    &["missing".into()],
                    std::slice::from_ref(&a)
                )
                .is_err()
        );
        assert_eq!(lib.open().folders[&shared.id].name, "Shared");
        store
            .save_folder(Some(&shared.id), "Team", &[], std::slice::from_ref(&b))
            .unwrap();
        assert_eq!(store.index[&b].folder_ids().count(), 0);
        store.change_folders(&b, Some(&shared.id), &[]).unwrap();
        store
            .change_folders(&b, Some(&work.id), std::slice::from_ref(&shared.id))
            .unwrap();
        store.delete(&a, None).unwrap();
        store.delete_folder(&work.id).unwrap();
        store.restore(&a).unwrap();
        let store = lib.open();
        assert_eq!(store.index[&a].folder_id.as_ref(), Some(&shared.id));
        assert_eq!(store.index[&b].folder_ids().count(), 0);
        assert_eq!(store.load(&a).unwrap().title.text, "First");
    }

    #[test]
    fn empty_document_round_trips() {
        let lib = Lib::new("empty-document");
        let mut store = lib.open();
        let id = store.create_from(&Document::default()).unwrap();
        let loaded = store.load(&id).unwrap();
        assert_eq!(loaded.blocks.len(), 1);
        assert!(loaded.plain_text().is_empty());
    }

    /// Two copies of the app on one library: neither writes back a stale
    /// index over what the other just changed.
    #[test]
    fn two_instances_keep_each_others_entries() {
        let lib = Lib::new("two");
        let mut a = lib.open();
        let mut b = lib.open();
        let one = a.create_from(&doc("一")).unwrap();
        let two = b.create_from(&doc("二")).unwrap();
        a.set_pinned(&one, true).unwrap();
        b.set_starred(&two, true).unwrap();
        let mut c = lib.open();
        let list = c.list();
        assert_eq!(list.len(), 2);
        assert!(
            list.iter().find(|e| e.id == one).unwrap().meta.pinned,
            "b kept a's entry"
        );
        assert!(
            list.iter().find(|e| e.id == two).unwrap().meta.starred > 0,
            "a kept b's entry"
        );
    }

    #[test]
    fn an_instance_does_not_undo_another_ones_delete() {
        let lib = Lib::new("two-del");
        let mut a = lib.open();
        let mut b = lib.open();
        let id = a.create_from(&doc("一")).unwrap();
        let two = a.create_from(&doc("二")).unwrap();
        a.delete(&id, None).unwrap();
        // `b` still has `id` in memory and changes it: it must not come back.
        b.set_pinned(&id, true).unwrap();
        let mut c = lib.open();
        assert_eq!(
            c.list().iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            vec![two.as_str()]
        );
        assert_eq!(c.list_trash().len(), 1);
    }

    #[test]
    fn legacy_document_paths_do_not_affect_sqlite_saves() {
        let lib = Lib::new("savefail");
        let mut s = lib.open();
        let id = s.create_from(&doc("旧")).unwrap();
        std::fs::create_dir_all(lib.0.join("docs")).unwrap();
        std::fs::create_dir(lib.0.join("docs").join(format!("{id}.xml.tmp"))).unwrap();
        s.save(&id, &doc("新")).unwrap();
        assert_eq!(s.load(&id).unwrap().title.text, "新");
    }
}
