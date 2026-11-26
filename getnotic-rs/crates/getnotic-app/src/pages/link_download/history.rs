use super::{DownloadTask, Failure, Queue, Status, download};
use chrono::{DateTime, Utc};
use getnotic_core::Library;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs::File, io::BufReader, path::PathBuf};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
enum Outcome {
    Interrupted,
    NeedsBrowser,
    Failed(Option<Failure>),
    Cancelled,
    Completed,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    url: String,
    #[serde(default)]
    translation_target: Option<String>,
    outcome: Outcome,
    note_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staged_audio: Option<Uuid>,
    #[serde(default)]
    web: bool,
    #[serde(default)]
    document: Option<String>,
    video: Option<PathBuf>,
    video_saved: bool,
    title: Option<String>,
    updated_at: DateTime<Utc>,
}

pub(super) struct History(PathBuf);

impl History {
    pub(super) fn new(library: &Library) -> Self {
        Self(library.paths().root().join("link-download-history.json"))
    }

    pub(super) fn load(&self, library: &Library) -> anyhow::Result<Queue> {
        let file = match File::open(&self.0) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Queue::default()),
            Err(err) => return Err(err.into()),
        };
        let entries: Vec<Entry> = serde_json::from_reader(BufReader::new(file))?;
        let notes: HashMap<_, _> = if entries.iter().any(|entry| entry.note_id.is_some()) {
            library
                .list_all_meetings()?
                .into_iter()
                .map(|note| (note.id, note))
                .collect()
        } else {
            HashMap::new()
        };
        let mut queue = Queue::default();
        for entry in entries {
            let url = download::validate_url(&entry.url)?;
            let status = match entry.outcome {
                Outcome::Interrupted => Status::Interrupted,
                Outcome::NeedsBrowser => Status::NeedsBrowser,
                Outcome::Failed(kind) => {
                    Status::Failed(kind, kind.unwrap_or(Failure::Download).to_string())
                }
                Outcome::Cancelled => Status::Cancelled,
                Outcome::Completed => Status::Completed,
            };
            queue.tasks.push(DownloadTask {
                id: queue.next_id,
                url,
                translation_target: entry.translation_target,
                status,
                saved: entry.note_id.and_then(|id| notes.get(&id).cloned()),
                staged_audio: entry
                    .staged_audio
                    .filter(|id| download::staged_audio_path(library.paths(), *id).is_file()),
                web: entry.web,
                document: entry.document,
                allow_browser_fallback: false,
                cookie: None,
                video: entry.video,
                video_saved: entry.video_saved,
                title: entry.title,
                updated_at: entry.updated_at,
            });
            queue.next_id += 1;
        }
        Ok(queue)
    }

    pub(super) fn save(&self, queue: &Queue) -> anyhow::Result<()> {
        let entries: Vec<_> = queue
            .tasks
            .iter()
            .map(|task| Entry {
                url: if task.web {
                    super::web::safe_source(url::Url::parse(&task.url).expect("validated URL"))
                        .to_string()
                } else {
                    task.url.clone()
                },
                translation_target: task.translation_target.clone(),
                outcome: match task.status {
                    Status::Queued | Status::Working(..) | Status::Interrupted => {
                        Outcome::Interrupted
                    }
                    Status::Failed(kind, _) => Outcome::Failed(kind),
                    Status::NeedsBrowser => Outcome::NeedsBrowser,
                    Status::Cancelled => Outcome::Cancelled,
                    Status::Completed => Outcome::Completed,
                },
                note_id: task.saved.as_ref().map(|note| note.id),
                staged_audio: task.staged_audio,
                web: task.web,
                document: task.document.clone(),
                video: task.video.clone(),
                video_saved: task.video_saved,
                title: task
                    .title
                    .clone()
                    .or_else(|| task.saved.as_ref().map(|note| note.title.clone())),
                updated_at: task.updated_at,
            })
            .collect();
        // URLs can contain access tokens. Persist a private temporary file atomically.
        let mut file = tempfile::NamedTempFile::new_in(self.0.parent().unwrap())?;
        serde_json::to_writer(file.as_file_mut(), &entries)?;
        file.as_file().sync_all()?;
        file.persist(&self.0)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use getnotic_core::{LibraryPaths, Meeting};

    #[test]
    fn staged_audio_survives_history_reload_without_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let history = History::new(&library);
        let id = Uuid::new_v4();
        let audio = download::staged_audio_path(library.paths(), id);
        std::fs::create_dir_all(audio.parent().unwrap()).unwrap();
        std::fs::write(&audio, b"fixture").unwrap();
        let mut queue = Queue::default();
        queue.add("https://a.test/media", "zh", false);
        queue.tasks[0].status = Status::Working("Transcribing".into(), None);
        queue.tasks[0].staged_audio = Some(id);
        history.save(&queue).unwrap();

        let mut restored = history.load(&library).unwrap();
        assert!(matches!(restored.tasks[0].status, Status::Interrupted));
        assert!(restored.tasks[0].saved.is_none());
        assert_eq!(restored.tasks[0].staged_audio, Some(id));
        assert!(library.list_all_meetings().unwrap().is_empty());
        restored.retry(0);
        assert_eq!(restored.next(), Some(0));
        std::fs::remove_file(audio).unwrap();
        assert!(
            history.load(&library).unwrap().tasks[0]
                .staged_audio
                .is_none()
        );
    }

    #[test]
    fn web_history_omits_query_and_waiting_tasks_do_not_block_media() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let history = History::new(&library);
        let mut queue = Queue::default();
        queue.add_links("https://example.test/page?secret=value", None, true);
        queue.add("https://example.test/page?secret=value", "zh", false);
        assert_eq!(queue.tasks.len(), 2);
        queue.tasks[0].status = Status::NeedsBrowser;
        assert_eq!(queue.next(), Some(1));
        assert!(queue.tasks[0].translation_target.is_none());
        queue.tasks[1].url = "https://example.test/media".into();
        history.save(&queue).unwrap();
        assert!(
            !std::fs::read_to_string(&history.0)
                .unwrap()
                .contains("secret=value")
        );
        let restored = history.load(&library).unwrap();
        assert!(restored.tasks[0].web && !restored.tasks[0].allow_browser_fallback);
        assert!(matches!(restored.tasks[0].status, Status::NeedsBrowser));
        assert!(!restored.tasks[1].web);
    }

    #[test]
    fn history_restores_results_and_interrupted_work_without_browser_access() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let history = History::new(&library);
        assert!(history.load(&library).unwrap().tasks.is_empty());
        let mut queue = Queue::default();
        queue.add("https://a.test\nhttps://b.test", "ja", true);
        queue.add("https://c.test", "", false);
        let now = Utc::now();
        let folder = library.reserve_meeting_folder("Fixture", now).unwrap();
        let note = Meeting::new("Fixture", download::APP_NAME, now, &folder);
        library.save_meeting(&note).unwrap();
        let video = dir.path().join("video.mp4");
        std::fs::write(&video, b"fixture").unwrap();
        let completed = queue.task_mut(0).unwrap();
        completed.status = Status::Completed;
        completed.saved = Some(note.clone());
        completed.cookie = Some("fixture-browser-profile".into());
        completed.video = Some(video.clone());
        completed.video_saved = true;
        queue.task_mut(1).unwrap().status = Status::Failed(
            Some(Failure::BrowserAccessDenied),
            "fixture-raw-error".into(),
        );
        queue.task_mut(2).unwrap().status = Status::Working("Transcribing".into(), None);
        queue.task_mut(2).unwrap().saved = Some(note.clone());

        history.save(&queue).unwrap();
        let bytes = std::fs::read_to_string(&history.0).unwrap();
        for secret in ["fixture-browser-profile", "fixture-raw-error"] {
            assert!(!bytes.contains(secret));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                std::fs::metadata(&history.0).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        let mut restored = history.load(&library).unwrap();
        assert!(
            restored
                .tasks
                .iter()
                .all(|task| !task.allow_browser_fallback)
        );
        assert!(restored.next().is_none());
        assert!(matches!(restored.tasks[0].status, Status::Completed));
        assert!(restored.tasks[0].cookie.is_none());
        assert_eq!(restored.tasks[0].saved.as_ref().unwrap().id, note.id);
        assert_eq!(restored.tasks[0].video.as_ref(), Some(&video));
        assert_eq!(restored.tasks[0].updated_at, queue.tasks[0].updated_at);
        assert_eq!(restored.tasks[0].translation_target.as_deref(), Some("ja"));
        assert!(matches!(
            restored.tasks[1].status,
            Status::Failed(Some(Failure::BrowserAccessDenied), _)
        ));
        assert!(matches!(restored.tasks[2].status, Status::Interrupted));
        assert_eq!(restored.tasks[2].translation_target.as_deref(), Some(""));
        assert_eq!(restored.tasks[2].saved.as_ref().unwrap().id, note.id);
        restored.retry(2);
        assert_eq!(restored.next(), Some(2));

        restored.tasks.retain(|task| !task.status.finished());
        history.save(&restored).unwrap();
        assert_eq!(history.load(&library).unwrap().tasks.len(), 2);
        assert!(library.meeting(note.id).unwrap().is_some());
        assert!(video.is_file());
    }
}
