//! `meta.json`: one recorded meeting (`GetNotic/Models/Meeting.swift`).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ids::uuid_upper_serde;
use crate::time::iso_seconds;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    #[serde(with = "uuid_upper_serde")]
    pub id: Uuid,
    pub title: String,
    pub app_name: String,
    #[serde(with = "iso_seconds")]
    pub started_at: DateTime<Utc>,
    /// `None` while the recording is in progress.
    #[serde(
        default,
        with = "iso_seconds::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub ended_at: Option<DateTime<Utc>>,
    /// Path relative to the library root, e.g. `meetings/2026/10/15-customer-call`.
    pub relative_path: String,
    #[serde(default)]
    pub has_system_track: bool,

    #[serde(
        default,
        with = "uuid_upper_serde::vec",
        skip_serializing_if = "Option::is_none",
        rename = "mergedSourceMeetingIDs"
    )]
    pub merged_source_meeting_ids: Option<Vec<Uuid>>,
    #[serde(
        default,
        with = "uuid_upper_serde::option",
        skip_serializing_if = "Option::is_none",
        rename = "mergedIntoMeetingID"
    )]
    pub merged_into_meeting_id: Option<Uuid>,
    /// Original file names of an imported recording (`MeetingImportService.swift`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_file_names: Option<Vec<String>>,
    /// Longest recorded track, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_duration: Option<f64>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "getnoticMeetingId"
    )]
    pub server_meeting_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_base_url: Option<String>,
}

const GENERIC_TITLES: &[&str] = &[
    "meeting",
    "manual recording",
    "recording",
    "untitled meeting",
];

impl Meeting {
    /// A new meeting with a fresh ID, still recording until `ended_at` is set.
    pub fn new(
        title: &str,
        app_name: &str,
        started_at: DateTime<Utc>,
        relative_path: &str,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: title.to_string(),
            app_name: app_name.to_string(),
            started_at,
            ended_at: None,
            relative_path: relative_path.to_string(),
            has_system_track: false,
            merged_source_meeting_ids: None,
            merged_into_meeting_id: None,
            imported_file_names: None,
            recorded_duration: None,
            server_meeting_id: None,
            server_base_url: None,
        }
    }

    /// The GetNotic server's id for this meeting (`meta.json`
    /// `getnoticMeetingId`), set when the server transcribed it live.
    pub fn getnotic_meeting_id(&self) -> Option<String> {
        if self.server_base_url.as_deref()
            == Some(crate::config::Config::global().base_url().as_str())
        {
            self.server_meeting_id.clone()
        } else {
            None
        }
    }

    pub fn set_getnotic_meeting_id(&mut self, id: &str) {
        self.server_meeting_id = Some(id.trim().to_string());
        self.server_base_url = Some(crate::config::Config::global().base_url());
    }

    pub fn is_live(&self) -> bool {
        self.ended_at.is_none()
    }

    pub fn is_merged_source(&self) -> bool {
        self.merged_into_meeting_id.is_some()
    }

    /// Whether this meeting is the user's own work.
    pub fn is_own_work(&self) -> bool {
        !self.is_merged_source()
    }

    pub fn is_imported(&self) -> bool {
        self.imported_file_names
            .as_ref()
            .is_some_and(|names| !names.is_empty())
    }

    pub fn is_merged_meeting(&self) -> bool {
        self.merged_source_meeting_ids
            .as_ref()
            .is_some_and(|ids| !ids.is_empty())
    }

    /// Wall-clock span, or the recorded duration when known.
    pub fn duration_seconds(&self) -> f64 {
        if let Some(recorded) = self.recorded_duration {
            return recorded;
        }
        let end = self.ended_at.unwrap_or_else(Utc::now);
        (end - self.started_at).num_milliseconds().max(0) as f64 / 1000.0
    }

    /// Generic titles fall back to "<App> at <time>".
    pub fn display_title(&self) -> String {
        let trimmed = self.title.trim();
        let lower = trimmed.to_lowercase();
        let generic = trimmed.is_empty()
            || GENERIC_TITLES.contains(&lower.as_str())
            || lower.starts_with("meeting ");
        if !generic {
            return trimmed.to_string();
        }
        format!(
            "{} at {}",
            self.app_name,
            crate::time::clock_time(self.started_at)
        )
    }

    pub fn short_id(&self) -> String {
        crate::ids::short_id(&self.id)
    }
}

#[cfg(test)]
mod environment_tests {
    use super::*;

    #[test]
    fn server_id_is_only_available_to_the_original_server() {
        let mut meeting = Meeting::new("Plan", "Test", Utc::now(), "meetings/plan");
        meeting.set_getnotic_meeting_id("42");
        assert_eq!(meeting.getnotic_meeting_id().as_deref(), Some("42"));
        meeting.server_base_url = Some("https://different.example".into());
        assert_eq!(meeting.getnotic_meeting_id(), None);
        meeting.server_base_url = None;
        assert_eq!(meeting.getnotic_meeting_id(), None);
        assert_eq!(meeting.server_meeting_id.as_deref(), Some("42"));
    }
}
