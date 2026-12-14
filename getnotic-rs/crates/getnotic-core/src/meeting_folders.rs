use anyhow::{Result, bail};
use rusqlite::{OptionalExtension as _, params};
use uuid::Uuid;

use crate::Library;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeetingFolder {
    pub id: String,
    pub name: String,
    pub meeting_ids: Vec<String>,
}

impl Library {
    pub fn list_meeting_folders(&self) -> Result<Vec<MeetingFolder>> {
        self.with_db(|db| {
            let mut statement = db.prepare(
                "SELECT f.id, f.name, m.meeting_id
                 FROM meeting_folders f
                 LEFT JOIN meeting_folder_members m ON m.folder_id = f.id
                 ORDER BY f.created_at DESC, f.id DESC, m.created_at DESC, m.meeting_id DESC",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?;
            let mut folders: Vec<MeetingFolder> = Vec::new();
            for row in rows {
                let (id, name, meeting_id) = row?;
                if folders.last().is_none_or(|folder| folder.id != id) {
                    folders.push(MeetingFolder {
                        id,
                        name,
                        meeting_ids: Vec::new(),
                    });
                }
                if let Some(meeting_id) = meeting_id {
                    folders
                        .last_mut()
                        .expect("folder was inserted")
                        .meeting_ids
                        .push(meeting_id);
                }
            }
            Ok(folders)
        })
    }

    pub fn create_meeting_folder(
        &self,
        name: &str,
        meeting_id: Option<Uuid>,
    ) -> Result<MeetingFolder> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let name = required_name(name)?;
        if let Some(meeting_id) = meeting_id
            && !self
                .list_meetings()?
                .iter()
                .any(|meeting| meeting.id == meeting_id)
        {
            bail!("meeting not found");
        }
        let id = Uuid::new_v4().to_string();
        self.with_db(|db| {
            let tx = db.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO meeting_folders(id, name, created_at) VALUES (?1, ?2, ?3)",
                params![id, name, crate::time::to_epoch(chrono::Utc::now())],
            )?;
            if let Some(meeting_id) = meeting_id {
                tx.execute(
                    "INSERT INTO meeting_folder_members(folder_id, meeting_id, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![
                        id,
                        meeting_id.to_string(),
                        crate::time::to_epoch(chrono::Utc::now())
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        Ok(MeetingFolder {
            id,
            name: name.into(),
            meeting_ids: meeting_id
                .map(|meeting_id| vec![meeting_id.to_string()])
                .unwrap_or_default(),
        })
    }

    pub fn rename_meeting_folder(&self, id: &str, name: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        let name = required_name(name)?;
        self.with_db(|db| {
            let changed = db.execute(
                "UPDATE meeting_folders SET name = ?1 WHERE id = ?2",
                params![name, id],
            )?;
            if changed == 0 {
                bail!("meeting folder not found");
            }
            Ok(())
        })
    }

    pub fn delete_meeting_folder(&self, id: &str) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        self.with_db(|db| {
            if db.execute("DELETE FROM meeting_folders WHERE id = ?1", [id])? == 0 {
                bail!("meeting folder not found");
            }
            Ok(())
        })
    }

    pub fn set_meeting_folder_membership(
        &self,
        folder_id: &str,
        meeting_id: Uuid,
        included: bool,
    ) -> Result<()> {
        if self.is_read_only() {
            bail!("the library is open read-only");
        }
        if included
            && !self
                .list_meetings()?
                .iter()
                .any(|meeting| meeting.id == meeting_id)
        {
            bail!("meeting not found");
        }
        let meeting_id = meeting_id.to_string();
        self.with_db(|db| {
            if db
                .query_row(
                    "SELECT 1 FROM meeting_folders WHERE id = ?1",
                    [folder_id],
                    |_| Ok(()),
                )
                .optional()?
                .is_none()
            {
                bail!("meeting folder not found");
            }
            if included {
                db.execute(
                    "INSERT OR IGNORE INTO meeting_folder_members(folder_id, meeting_id, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![folder_id, meeting_id, crate::time::to_epoch(chrono::Utc::now())],
                )?;
            } else {
                db.execute(
                    "DELETE FROM meeting_folder_members WHERE folder_id = ?1 AND meeting_id = ?2",
                    params![folder_id, meeting_id],
                )?;
            }
            Ok(())
        })
    }
}

fn required_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() {
        bail!("folder name cannot be empty");
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::{LibraryPaths, Meeting};

    #[test]
    fn folders_are_multi_membership_and_deleting_one_keeps_meetings() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        let mut meeting = library.create_meeting("Plan", "Test", Utc::now()).unwrap();
        meeting.ended_at = Some(meeting.started_at);
        library.save_meeting(&meeting).unwrap();
        let a = library
            .create_meeting_folder("A", Some(meeting.id))
            .unwrap();
        assert_eq!(a.meeting_ids, [meeting.id.to_string()]);
        let b = library.create_meeting_folder("B", None).unwrap();
        library
            .set_meeting_folder_membership(&b.id, meeting.id, true)
            .unwrap();
        let folders = library.list_meeting_folders().unwrap();
        assert_eq!(folders.len(), 2);
        assert!(
            folders
                .iter()
                .all(|folder| folder.meeting_ids == [meeting.id.to_string()])
        );

        library.delete_meeting_folder(&a.id).unwrap();
        assert_eq!(
            library
                .list_meetings()
                .unwrap()
                .into_iter()
                .map(|meeting| meeting.id)
                .collect::<Vec<_>>(),
            vec![meeting.id]
        );
        assert_eq!(
            library.list_meeting_folders().unwrap(),
            vec![MeetingFolder {
                id: b.id.clone(),
                name: "B".into(),
                meeting_ids: vec![meeting.id.to_string()],
            }]
        );

        library.delete_meeting(&meeting).unwrap();
        assert_eq!(
            library.list_meeting_folders().unwrap(),
            vec![MeetingFolder {
                id: b.id,
                name: "B".into(),
                meeting_ids: Vec::new(),
            }]
        );
    }

    #[test]
    fn folder_names_are_trimmed_and_empty_names_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path())).unwrap();
        assert!(library.create_meeting_folder("   ", None).is_err());
        assert_eq!(
            library
                .create_meeting_folder("  Work  ", None)
                .unwrap()
                .name,
            "Work"
        );
    }
}
