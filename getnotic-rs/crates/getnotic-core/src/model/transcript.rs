//! Structured transcript data stored in the local SQLite library.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    pub segments: Vec<Segment>,
    /// Durable per-audio-chunk processing metadata. Kept separate from
    /// display segments so retries do not rewrite user-visible text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<ChunkMetadata>,
    #[serde(default)]
    pub engine: String,
    /// Canonical speaker key (trimmed, lowercase) to the name the user gave it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub speaker_aliases: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub echo_report: Option<EchoReport>,
    /// Live translations from the selected endpoint, kept beside the
    /// segments so the original text is never rewritten.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub translations: Vec<TurnTranslation>,
    /// Unfinished local translations survive recording stop and pipeline retries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_translation: Option<LocalTranslation>,
    /// Download-specific target; empty opts out, absent preserves legacy behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_translation_target: Option<String>,
    /// A local recording's recovery must not switch to a newly configured cloud provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_asr_model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalTranslation {
    pub source_language: String,
    pub target_language: String,
    pub vocabulary: String,
    pub pending: Vec<PendingTranslation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingTranslation {
    pub id: String,
    pub start: f64,
    pub end: f64,
    pub speaker: String,
    pub text: String,
}

/// A locally saved classroom moment anchored to the original transcript text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingBookmark {
    pub id: String,
    #[serde(default)]
    pub source_ranges: Vec<MeetingBookmarkSourceRange>,
    pub transcript_text: String,
    #[serde(default)]
    pub translation_text: String,
    pub speaker: String,
    pub time_label: String,
    pub timestamp: f64,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingBookmarkSourceRange {
    pub utterance_id: String,
    pub start: usize,
    pub end: usize,
}

/// The translation of one live speaker turn starting at `start`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnTranslation {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub speaker: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub language: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkMetadata {
    pub id: String,
    pub source: AttributionSource,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_language: Option<String>,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

impl ChunkMetadata {
    pub fn succeeded(&mut self, provider: &str, model: &str, language: Option<String>) {
        self.provider = provider.to_string();
        self.model = model.to_string();
        self.detected_language = language;
        self.last_error = None;
    }

    pub fn failed(&mut self, error: impl Into<String>) {
        self.attempts = self.attempts.saturating_add(1);
        self.last_error = Some(error.into());
    }

    pub fn retryable(&self, max_attempts: u32) -> bool {
        self.last_error.is_some() && self.attempts < max_attempts
    }
}

#[cfg(test)]
mod chunk_tests {
    use super::*;

    #[test]
    fn failed_chunks_are_retryable_until_the_limit() {
        let mut chunk = ChunkMetadata {
            id: "c1".into(),
            ..Default::default()
        };
        chunk.failed("timeout");
        assert!(chunk.retryable(3));
        chunk.failed("timeout");
        chunk.failed("timeout");
        assert!(!chunk.retryable(3));
        chunk.succeeded("local", "model", Some("en".into()));
        assert_eq!(chunk.attempts, 3);
        assert!(chunk.last_error.is_none());
    }
}

#[cfg(test)]
mod markdown_tests {
    use super::*;

    #[test]
    fn automatic_microphone_attribution_does_not_identify_the_user() {
        let mut segment = Segment {
            start: 0.0,
            end: 1.0,
            speaker: "local 1".into(),
            text: "Hello".into(),
            confidence: None,
            timing_precision: None,
            attribution: Some(SpeakerAttribution::microphone_user()),
        };
        for method in [AttributionMethod::Track, AttributionMethod::Diarization] {
            segment.attribution.as_mut().unwrap().method = method;
            assert_eq!(
                Transcript::resolved_attribution(&segment).identity,
                SpeakerIdentity::Unresolved
            );
        }
        segment.attribution.as_mut().unwrap().method = AttributionMethod::Confirmation;
        assert_eq!(
            Transcript::resolved_attribution(&segment).identity,
            SpeakerIdentity::User
        );
    }

    #[test]
    fn markdown_round_trips_display_turns_and_translation() {
        let transcript = Transcript {
            segments: vec![Segment {
                start: 61.125,
                end: 62.0,
                speaker: "me".into(),
                text: "你好，世界。".into(),
                confidence: None,
                timing_precision: None,
                attribution: Some(SpeakerAttribution {
                    method: AttributionMethod::Confirmation,
                    ..SpeakerAttribution::microphone_user()
                }),
            }],
            translations: vec![TurnTranslation {
                start: 61.125,
                speaker: "me".into(),
                text: "Hello, world.".into(),
                language: "en".into(),
            }],
            ..Default::default()
        };
        let markdown = transcript.markdown();
        assert_eq!(
            markdown,
            "[00:01:01.125] **Me**: 你好，世界。\n  > Hello, world."
        );
        assert_eq!(
            Transcript::markdown_turns(&markdown),
            vec![MarkdownTurn {
                start: 61.125,
                speaker: "Me".into(),
                text: "你好，世界。".into(),
                translation: "Hello, world.".into(),
            }]
        );
    }

    #[test]
    fn markdown_parser_accepts_legacy_second_precision() {
        let turns = Transcript::markdown_turns("**[00:00:02] Me:** hello");
        assert_eq!(turns[0].start, 2.0);
        assert_eq!(turns[0].text, "hello");
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
    /// `me`/`them` (legacy), `local`/`them`, or diarized `local N`/`them N`.
    pub speaker: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_precision: Option<TimingPrecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<SpeakerAttribution>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimingPrecision {
    Coarse,
    Span,
    Token,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakerAttribution {
    pub source: AttributionSource,
    pub identity: SpeakerIdentity,
    pub method: AttributionMethod,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttributionSource {
    Microphone,
    System,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpeakerIdentity {
    User,
    Other,
    Unresolved,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AttributionMethod {
    Track,
    Diarization,
    OverlappingSpeech,
    SuspectedEcho,
    Confirmation,
    Profile,
    Legacy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EchoReport {
    pub status: EchoStatus,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "reductionDB"
    )]
    pub reduction_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_seconds: Option<f64>,
    #[serde(default)]
    pub alignment_verified: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EchoStatus {
    Disabled,
    NoReference,
    Applied,
    Uncertain,
    Failed,
}

impl Transcript {
    /// Trimmed, lowercased key used for aliases and colors.
    pub fn canonical_speaker_key(speaker: &str) -> String {
        speaker.trim().to_lowercase()
    }

    /// Default names when no alias exists (`Transcript.defaultSpeakerName`):
    /// Them, Me, Local speaker, Speaker unclear; anything else capitalized
    /// ("them 2" → "Them 2").
    pub fn default_speaker_name(speaker: &str) -> String {
        let trimmed = speaker.trim();
        if trimmed.is_empty() {
            return "Speaker".into();
        }
        match Self::canonical_speaker_key(trimmed).as_str() {
            "them" => "Them".into(),
            "me" => "Me".into(),
            "local" => "Local speaker".into(),
            "local unclear" | "them unclear" => "Speaker unclear".into(),
            _ => trimmed
                .split(' ')
                .map(|word| {
                    let lower = word.to_lowercase();
                    let mut chars = lower.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        }
    }

    /// A segment's attribution without treating its audio source as identity.
    pub fn resolved_attribution(segment: &Segment) -> SpeakerAttribution {
        let mut attribution = segment.attribution.unwrap_or_else(|| {
            let is_me = Self::canonical_speaker_key(&segment.speaker) == "me";
            SpeakerAttribution {
                source: if is_me {
                    AttributionSource::Microphone
                } else {
                    AttributionSource::Unknown
                },
                identity: if is_me {
                    SpeakerIdentity::Unresolved
                } else {
                    SpeakerIdentity::Other
                },
                method: AttributionMethod::Legacy,
            }
        });
        if attribution.source == AttributionSource::Microphone
            && attribution.identity == SpeakerIdentity::User
            && matches!(
                attribution.method,
                AttributionMethod::Track
                    | AttributionMethod::Diarization
                    | AttributionMethod::Legacy
            )
        {
            attribution.identity = SpeakerIdentity::Unresolved;
        }
        attribution
    }

    /// One identity for every segment of a speaker key, else unresolved;
    /// overlapping speech and suspected echo never decide it.
    pub fn speaker_identity(&self, key: &str) -> SpeakerIdentity {
        let mut identities = self
            .segments
            .iter()
            .filter(|s| Self::canonical_speaker_key(&s.speaker) == key)
            .map(Self::resolved_attribution)
            .filter(|a| {
                !matches!(
                    a.method,
                    AttributionMethod::OverlappingSpeech | AttributionMethod::SuspectedEcho
                )
            })
            .map(|a| a.identity);
        match identities.next() {
            Some(first) if identities.all(|i| i == first) => first,
            _ => SpeakerIdentity::Unresolved,
        }
    }

    fn name_for_key(&self, key: &str, identity: SpeakerIdentity) -> String {
        if let Some(alias) = self.speaker_aliases.get(key) {
            return alias.clone();
        }
        if identity == SpeakerIdentity::User {
            return "Me".into();
        }
        if key == "me" {
            "Local speaker".into()
        } else {
            Self::default_speaker_name(key)
        }
    }

    /// Display name for a speaker: the user's alias, "Me" for the user's own
    /// voice, else the default name (`displaySpeaker(for:)`).
    pub fn speaker_name(&self, speaker: &str) -> String {
        let key = Self::canonical_speaker_key(speaker);
        self.name_for_key(&key, self.speaker_identity(&key))
    }

    /// Every speaker key's display name, computed once (`speakerRoster`).
    pub fn speaker_roster(&self) -> std::collections::HashMap<String, String> {
        let mut identities: std::collections::HashMap<String, Option<SpeakerIdentity>> =
            std::collections::HashMap::new();
        for segment in &self.segments {
            let key = Self::canonical_speaker_key(&segment.speaker);
            let attribution = Self::resolved_attribution(segment);
            let entry = identities.entry(key).or_insert(None);
            if matches!(
                attribution.method,
                AttributionMethod::OverlappingSpeech | AttributionMethod::SuspectedEcho
            ) {
                continue;
            }
            *entry = match *entry {
                None => Some(attribution.identity),
                Some(existing) if existing == attribution.identity => Some(existing),
                Some(_) => Some(SpeakerIdentity::Unresolved),
            };
        }
        identities
            .into_iter()
            .map(|(key, identity)| {
                let name = self.name_for_key(&key, identity.unwrap_or(SpeakerIdentity::Unresolved));
                (key, name)
            })
            .collect()
    }

    /// One `transcript.md` entry, or `None` for a segment without text.
    pub fn markdown_line(
        segment: &Segment,
        roster: &std::collections::HashMap<String, String>,
    ) -> Option<String> {
        let text = Self::display_text(&segment.text);
        if text.is_empty() {
            return None;
        }
        let name = roster
            .get(&Self::canonical_speaker_key(&segment.speaker))
            .cloned()
            .unwrap_or_else(|| Self::default_speaker_name(&segment.speaker));
        Some(format!(
            "[{}] **{}**: {}",
            markdown_stamp(segment.start),
            name,
            text
        ))
    }

    /// The display turns stored in the canonical Markdown transcript.
    /// End times are intentionally omitted from Markdown; callers derive them
    /// from the next turn when they need a playback range.
    pub fn markdown_turns(markdown: &str) -> Vec<MarkdownTurn> {
        let mut turns = Vec::new();
        for block in markdown.split("\n\n") {
            let mut lines = block.lines();
            let Some(header) = lines.next().map(str::trim) else {
                continue;
            };
            let (start, speaker, text) = if let Some(close) = header.find("] **") {
                let Some(start) = parse_markdown_stamp(header.get(1..close).unwrap_or_default())
                else {
                    continue;
                };
                let rest = &header[close + 4..];
                let Some(separator) = rest.find("**: ") else {
                    continue;
                };
                (
                    start,
                    rest[..separator].trim(),
                    rest[separator + 4..].trim(),
                )
            } else if let Some(open) = header.find("**[") {
                let Some(offset) = header[open + 3..].find(']') else {
                    continue;
                };
                let close = open + 3 + offset;
                let Some(start) = parse_markdown_stamp(&header[open + 3..close]) else {
                    continue;
                };
                let rest = &header[close + 1..];
                let Some(separator) = rest.find(":** ") else {
                    continue;
                };
                (
                    start,
                    rest[..separator].trim(),
                    rest[separator + 4..].trim(),
                )
            } else {
                continue;
            };
            let translation = lines
                .next()
                .and_then(|line| line.trim().strip_prefix("> "))
                .unwrap_or_default()
                .trim();
            if text.is_empty() && translation.is_empty() {
                continue;
            }
            turns.push(MarkdownTurn {
                start,
                speaker: speaker.to_string(),
                text: text.to_string(),
                translation: translation.to_string(),
            });
        }
        turns
    }

    /// `segment-%04d-%010lld-%010lld`: index, start ms, end ms.
    pub fn segment_id(index: usize, segment: &Segment) -> String {
        format!(
            "segment-{:04}-{:010}-{:010}",
            index,
            (segment.start * 1000.0).round() as i64,
            (segment.end * 1000.0).round() as i64
        )
    }

    /// Text with Whisper-style `<|…|>` control tokens removed and whitespace collapsed.
    pub fn display_text(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("<|") {
            out.push_str(&rest[..start]);
            match rest[start..].find("|>") {
                Some(end) => rest = &rest[start + end + 2..],
                None => {
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// `transcript.md`: `[HH:MM:SS.mmm] **Name**: text`, blank-line separated.
    pub fn markdown(&self) -> String {
        let roster = self.speaker_roster();
        self.segments
            .iter()
            .filter_map(|segment| {
                let mut line = Self::markdown_line(segment, &roster)?;
                for translation in self.translations.iter().filter(|translation| {
                    (translation.start - segment.start).abs() <= 0.5
                        && Self::canonical_speaker_key(&translation.speaker)
                            == Self::canonical_speaker_key(&segment.speaker)
                        && !translation.text.trim().is_empty()
                }) {
                    line.push_str(&format!("\n  > {}", Self::display_text(&translation.text)));
                }
                Some(line)
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub fn word_count(&self) -> usize {
        self.segments
            .iter()
            .map(|s| s.text.split_whitespace().count())
            .sum()
    }

    pub fn duration(&self) -> f64 {
        self.segments.iter().map(|s| s.end).fold(0.0, f64::max)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MarkdownTurn {
    pub start: f64,
    pub speaker: String,
    pub text: String,
    pub translation: String,
}

fn parse_markdown_stamp(raw: &str) -> Option<f64> {
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours = parts[0].parse::<f64>().ok()?;
    let minutes = parts[1].parse::<f64>().ok()?;
    let seconds = parts[2].parse::<f64>().ok()?;
    (hours >= 0.0 && (0.0..60.0).contains(&minutes) && (0.0..60.0).contains(&seconds))
        .then_some(hours * 3600.0 + minutes * 60.0 + seconds)
}

fn markdown_stamp(seconds: f64) -> String {
    let milliseconds = (seconds.max(0.0) * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        milliseconds / 3_600_000,
        (milliseconds / 60_000) % 60,
        (milliseconds / 1_000) % 60,
        milliseconds % 1_000
    )
}

impl SpeakerAttribution {
    pub fn microphone_user() -> Self {
        Self {
            source: AttributionSource::Microphone,
            identity: SpeakerIdentity::User,
            method: AttributionMethod::Track,
        }
    }

    pub fn system_other() -> Self {
        Self {
            source: AttributionSource::System,
            identity: SpeakerIdentity::Other,
            method: AttributionMethod::Track,
        }
    }
}
