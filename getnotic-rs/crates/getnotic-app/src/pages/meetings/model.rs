//! What the meeting workspace shows, loaded off the main thread: the meeting
//! files plus everything derived from them for display (speaker names and
//! colors and transcript rows).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Local, Utc};
use getnotic_core::{Library, Meeting, Transcript};

/// A meeting's files and their display projection.
pub struct MeetingDoc {
    pub meeting: Meeting,
    pub folder: PathBuf,
    pub transcript: Option<Transcript>,
    pub summary: Option<String>,
    pub notes: String,
    pub has_audio: bool,
    /// Waveform overview, when the audio could be read.
    pub peaks: Option<Arc<[f32]>>,
    pub rows: Vec<TranscriptRow>,
}

impl MeetingDoc {
    pub fn has_transcript(&self) -> bool {
        self.transcript
            .as_ref()
            .is_some_and(|t| !t.segments.is_empty())
    }

    /// Row index whose segment contains `seconds` (or the nearest before it).
    pub fn row_at(&self, seconds: f64) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| seconds >= row.start && seconds < row.end.max(row.start + 0.5))
            .or_else(|| self.rows.iter().rposition(|row| row.start <= seconds))
    }
}

#[derive(Clone, Debug)]
pub struct TranscriptRow {
    pub start: f64,
    pub end: f64,
}

/// `SpeakerDisplayName.label`: "Me" (as the user) reads "You", "Them" reads
/// "Other speaker" and "Them 2" reads "Speaker 2".
pub fn display_label(name: &str, is_user: bool) -> String {
    let trimmed = name.trim();
    let lower = trimmed.to_lowercase();
    if lower == "me" {
        return if is_user {
            getnotic_i18n::tr("You").into()
        } else {
            trimmed.to_string()
        };
    }
    if lower == "them" {
        return getnotic_i18n::tr("Other speaker").into();
    }
    // Remote transcripts without diarization label every segment "unknown";
    // EchoMind shows them as "Speaker 1", and numbered speakers as "Speaker N".
    if lower == "unknown" {
        return getnotic_i18n::format("Speaker {n}", &[("n", "1".to_string())]);
    }
    if !lower.is_empty() && lower.chars().all(|c| c.is_ascii_digit()) {
        return getnotic_i18n::format("Speaker {n}", &[("n", lower.clone())]);
    }
    // The server labels speakers "Speaker 1", "S1" or "说话人1".
    if let Some(n) = ["speaker", "说话人", "s"]
        .iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        return getnotic_i18n::format("Speaker {n}", &[("n", n.to_string())]);
    }
    if let Some(n) = lower
        .strip_prefix("them ")
        .filter(|n| n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty())
    {
        return getnotic_i18n::format("Speaker {n}", &[("n", n.to_string())]);
    }
    trimmed.to_string()
}

/// Reads and projects one meeting. Runs on a background thread.
pub fn load(library: &Library, meeting: Meeting) -> MeetingDoc {
    let folder = library.meeting_dir(&meeting);
    let transcript = library.transcript(&meeting).unwrap_or_else(|err| {
        log::warn!("transcript for {}: {err:#}", meeting.id);
        None
    });
    let summary = library.summary(&meeting).ok().flatten();
    let notes = library.notes(&meeting).unwrap_or_default();
    // The WAV tracks this app records, or the `.m4a` a macOS library keeps:
    // the player and the waveform read both.
    let audio = library.audio(&meeting);
    let mic = audio.mic.clone();
    let system = audio.system.clone();
    let has_audio = mic.is_some() || system.is_some();
    let tracks: Vec<&Path> = [mic.as_deref(), system.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let peaks = (!tracks.is_empty())
        .then(|| getnotic_audio::waveform_peaks(&tracks, 720))
        .and_then(|result| {
            result
                .map_err(|err| log::warn!("waveform for {}: {err:#}", meeting.id))
                .ok()
        })
        .map(Arc::from);

    let rows = transcript.as_ref().map(transcript_rows).unwrap_or_default();
    MeetingDoc {
        meeting,
        folder,
        transcript,
        summary,
        notes,
        has_audio,
        peaks,
        rows,
    }
}

fn transcript_rows(transcript: &Transcript) -> Vec<TranscriptRow> {
    let mut rows: Vec<TranscriptRow> = Vec::with_capacity(transcript.segments.len());
    for segment in &transcript.segments {
        let text = Transcript::display_text(&segment.text);
        if text.is_empty() {
            continue;
        }
        rows.push(TranscriptRow {
            start: segment.start,
            end: segment.end,
        });
    }
    rows
}

/// "Oct 8, 2026 at 11:57 AM".
pub fn date_label(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local)
        .format_localized(
            getnotic_i18n::date_pattern("%b %-d, %Y at %-I:%M %p"),
            getnotic_i18n::date_locale(),
        )
        .to_string()
}

/// Duration chip text: "2 min", "1 hr 5 min" (minutes floored, as on macOS).
pub fn duration_label(meeting: &Meeting) -> String {
    let minutes = (meeting.duration_seconds() / 60.).floor() as u64;
    if minutes >= 60 {
        getnotic_i18n::format(
            "{0} hr {1} min",
            &[
                ("0", format!("{}", minutes / 60)),
                ("1", format!("{}", minutes % 60)),
            ],
        )
    } else {
        getnotic_i18n::format("{minutes} min", &[("minutes", format!("{}", minutes))])
    }
}

/// List row metadata: "Zoom · 10:57 AM · 2 min"; merged meetings omit the app.
pub fn row_detail(meeting: &Meeting, live: bool) -> String {
    let time = if live {
        getnotic_i18n::tr("in progress").to_string()
    } else {
        getnotic_core::time::clock_time(meeting.started_at)
    };
    let duration = if live {
        getnotic_i18n::format(
            "{0} min",
            &[(
                "0",
                format!(
                    "{}",
                    ((Utc::now() - meeting.started_at).num_seconds().max(60) / 60)
                ),
            )],
        )
    } else {
        duration_label(meeting)
    };
    if meeting.is_merged_meeting() {
        getnotic_i18n::format(
            "{time} · {duration}",
            &[
                ("time", time.to_string()),
                ("duration", duration.to_string()),
            ],
        )
    } else {
        let source = meeting.app_name.to_string();
        getnotic_i18n::format(
            "{0} · {time} · {duration}",
            &[
                ("0", source),
                ("time", time.to_string()),
                ("duration", duration.to_string()),
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_labels_match_the_mac() {
        assert_eq!(display_label("Me", true), getnotic_i18n::tr("You"));
        assert_eq!(
            display_label("Them", false),
            getnotic_i18n::tr("Other speaker")
        );
        assert_eq!(
            display_label("Them 2", false),
            getnotic_i18n::format("Speaker {n}", &[("n", "2".into())])
        );
        assert_eq!(display_label("Maya", false), "Maya");
    }
}
