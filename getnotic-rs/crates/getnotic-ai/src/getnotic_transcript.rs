//! A meeting's transcript and translations from the GetNotic server, as the
//! web client loads them (`meeting-detail/useMeetingTranscript.ts`,
//! `transcript-utils.ts`): `GET /api/meetings/{id}/download`, then one item
//! per speaker turn with its translation paired by utterance id, timestamp,
//! or the nearest original of the same speaker within five seconds.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Translations further than this from every original stand alone.
const MAX_PAIR_DISTANCE_MS: i64 = 5_000;
/// A turn closes at a sentence end once it is this long (`transcript-utils.ts`).
const DENSE_GROUP_MIN: usize = 50;
const GROUP_MIN: usize = 250;

/// One stored server message.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct TranscriptMessage {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub temp: Option<String>,
    /// Milliseconds since the epoch (seconds in older rows).
    #[serde(default)]
    pub timestamp: Option<f64>,
    #[serde(default)]
    pub utterance_id: Option<String>,
    #[serde(default)]
    pub speaker: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub translation_status: Option<String>,
}

/// One speaker turn as the meeting page shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TranscriptItem {
    pub speaker: String,
    /// Seconds from the first message.
    pub start: f64,
    /// Original server timestamp in seconds, used by the bookmark API.
    #[serde(default)]
    pub timestamp: f64,
    pub text: String,
    pub translation: String,
    #[serde(default)]
    pub source_ranges: Vec<TranscriptSourceRange>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptSourceRange {
    pub utterance_id: String,
    pub start: usize,
    pub end: usize,
}

/// Why the transcript could not be loaded, worded as the web client words it.
#[derive(Debug, thiserror::Error)]
pub enum TranscriptError {
    #[error("这场会议的转录已在手机端删除")]
    Deleted,
    #[error("转录完成后会自动同步")]
    NotReady,
    #[error("登录已过期，请重新登录")]
    Unauthorized,
    #[error("加载转录失败（HTTP {0}）")]
    Http(u16),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Downloads and pairs the transcript of server meeting `meeting_id`.
pub fn fetch(
    base_url: &str,
    token: &str,
    meeting_id: &str,
) -> Result<Vec<TranscriptItem>, TranscriptError> {
    let id = meeting_id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(anyhow::anyhow!("invalid GetNotic meeting id").into());
    }
    let url = format!(
        "{}/api/meetings/{id}/download",
        base_url.trim_end_matches('/')
    );
    let response = crate::network::default_agent()
        .get(&url)
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|err| match err {
            ureq::Error::StatusCode(404) => TranscriptError::Deleted,
            ureq::Error::StatusCode(503) => TranscriptError::NotReady,
            ureq::Error::StatusCode(401) => TranscriptError::Unauthorized,
            ureq::Error::StatusCode(code) => TranscriptError::Http(code),
            other => TranscriptError::Other(
                anyhow::Error::new(other).context("downloading the GetNotic transcript"),
            ),
        })?;
    let body = response
        .into_body()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .context("reading the GetNotic transcript")?;
    Ok(build_items(&parse_payload(&body)))
}

/// The stable local representation used by the official meeting detail page.
/// Each turn is one original line followed by an optional translation quote.
pub fn to_markdown(items: &[TranscriptItem]) -> String {
    items
        .iter()
        .filter(|item| !item.text.trim().is_empty() || !item.translation.trim().is_empty())
        .map(|item| {
            let speaker = item.speaker.trim().replace(['\n', '\r'], " ");
            let text = item.text.trim().replace(['\n', '\r'], " ");
            let translation = item.translation.trim().replace(['\n', '\r'], " ");
            let mut line = format!(
                "[{}] **{}**: {}",
                markdown_stamp(item.start),
                if speaker.is_empty() {
                    "Speaker"
                } else {
                    &speaker
                },
                text
            );
            if !item.source_ranges.is_empty() {
                line.push_str("\n  <!-- source-ranges: ");
                line.push_str(&serde_json::to_string(&item.source_ranges).unwrap_or_default());
                line.push_str(" -->");
                line.push_str(&format!("\n  <!-- timestamp: {} -->", item.timestamp));
            }
            if !translation.is_empty() {
                line.push_str(&format!("\n  > {translation}"));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n\n")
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

/// Reads the deterministic Markdown written by [`to_markdown`].
pub fn from_markdown(markdown: &str) -> Vec<TranscriptItem> {
    let mut items = Vec::new();
    for block in markdown.split("\n\n") {
        let mut lines = block.lines();
        let Some(header) = lines.next().map(str::trim) else {
            continue;
        };
        let Some(close) = header.find("] **") else {
            continue;
        };
        let Some(start) = header.get(1..close).and_then(parse_markdown_stamp) else {
            continue;
        };
        let rest = &header[close + 4..];
        let Some(separator) = rest.find("**: ") else {
            continue;
        };
        let speaker = rest[..separator].trim().to_string();
        let text = rest[separator + 4..].trim().to_string();
        let mut source_ranges = Vec::new();
        let mut timestamp = start;
        let mut translation = String::new();
        for line in lines {
            let line = line.trim();
            if let Some(raw) = line
                .strip_prefix("<!-- source-ranges: ")
                .and_then(|s| s.strip_suffix(" -->"))
            {
                source_ranges = serde_json::from_str(raw).unwrap_or_default();
            } else if let Some(raw) = line
                .strip_prefix("<!-- timestamp: ")
                .and_then(|s| s.strip_suffix(" -->"))
            {
                timestamp = raw.parse().unwrap_or(start);
            } else if let Some(text) = line.strip_prefix("> ") {
                translation = text.trim().to_string();
            }
        }
        items.push(TranscriptItem {
            speaker,
            start,
            timestamp,
            text,
            translation,
            source_ranges,
        });
    }
    items
}

/// An array, `{transcription: […]}`, `{messages: […]}`, or one JSON per line.
pub fn parse_payload(body: &str) -> Vec<TranscriptMessage> {
    let body = body.trim();
    if body.is_empty() {
        return Vec::new();
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        let list = match &value {
            serde_json::Value::Array(_) => Some(value.clone()),
            serde_json::Value::Object(map) => map
                .get("transcription")
                .or_else(|| map.get("messages"))
                .filter(|v| v.is_array())
                .cloned(),
            _ => None,
        };
        if let Some(list) = list {
            return serde_json::from_value(list).unwrap_or_default();
        }
    }
    body.lines()
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect()
}

fn message_text(message: &TranscriptMessage) -> String {
    let text = message.text.as_deref().unwrap_or_default().trim();
    if text.is_empty() {
        message
            .temp
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_string()
    } else {
        text.to_string()
    }
}

/// Milliseconds; values below 10^12 are seconds.
fn timestamp_ms(message: &TranscriptMessage) -> Option<i64> {
    let value = message.timestamp.filter(|t| t.is_finite())?;
    Some(if value > 1e12 {
        value as i64
    } else {
        (value * 1000.0) as i64
    })
}

fn is_translation(message: &TranscriptMessage) -> bool {
    message
        .translation_status
        .as_deref()
        .unwrap_or("original")
        .trim()
        .eq_ignore_ascii_case("translation")
}

struct Original {
    item: TranscriptItem,
    // UTF-16 positions in the grouped text, including any inter-utterance spaces.
    source_starts: Vec<usize>,
    timestamp: Option<i64>,
    utterance: Option<String>,
    language: String,
    translation_language: String,
}

/// `buildTranscriptViewItems` without the YouTube subtitle path.
pub fn build_items(messages: &[TranscriptMessage]) -> Vec<TranscriptItem> {
    let base = messages.iter().find_map(timestamp_ms);
    let start_of = |ts: Option<i64>| match (ts, base) {
        (Some(ts), Some(base)) => ((ts - base).max(0) / 1000) as f64,
        _ => 0.0,
    };
    let mut originals: Vec<Original> = Vec::new();
    let mut translations = Vec::new();
    let mut utterance_offsets = std::collections::HashMap::<String, usize>::new();
    for message in messages {
        let text = message_text(message);
        if text.is_empty() {
            continue;
        }
        if is_translation(message) {
            translations.push(message);
            continue;
        }
        let ts = timestamp_ms(message);
        let language = message.language.clone().unwrap_or_default();
        let text = if message
            .utterance_id
            .as_deref()
            .is_some_and(|id| !id.is_empty())
        {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            text
        };
        let source_ranges = message
            .utterance_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .map(|id| {
                let start = *utterance_offsets.get(id).unwrap_or(&0);
                let end = start + text.encode_utf16().count();
                let language_key = language.to_lowercase().replace('_', "-");
                let language_key = language_key.split('-').next().unwrap_or_default();
                let gap = usize::from(!matches!(language_key, "ja" | "th" | "zh"));
                utterance_offsets.insert(id.to_string(), end + gap);
                vec![TranscriptSourceRange {
                    utterance_id: id.to_string(),
                    start,
                    end,
                }]
            })
            .unwrap_or_default();
        originals.push(Original {
            source_starts: vec![0; source_ranges.len()],
            item: TranscriptItem {
                speaker: speaker_of(message),
                start: start_of(ts),
                timestamp: message
                    .timestamp
                    .filter(|value| value.is_finite())
                    .unwrap_or_default(),
                text,
                translation: String::new(),
                source_ranges,
            },
            timestamp: ts,
            utterance: message.utterance_id.clone().filter(|u| !u.is_empty()),
            language: message.language.clone().unwrap_or_default(),
            translation_language: String::new(),
        });
    }

    let mut translation_only = Vec::<Original>::new();
    for message in translations {
        let speaker = message
            .speaker
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let text = strip_speaker_label(&message_text(message), speaker);
        if text.is_empty() {
            continue;
        }
        let ts = timestamp_ms(message);
        let target = match message.utterance_id.as_deref().filter(|u| !u.is_empty()) {
            Some(id) => originals
                .iter()
                .position(|o| o.utterance.as_deref() == Some(id)),
            None => {
                let same_speaker = |o: &Original| speaker.is_none_or(|s| o.item.speaker == s);
                originals
                    .iter()
                    .position(|o| {
                        same_speaker(o) && o.timestamp == ts && o.item.translation.is_empty()
                    })
                    .or_else(|| {
                        nearest(&originals, ts, |o| {
                            same_speaker(o) && o.item.translation.is_empty()
                        })
                    })
                    .or_else(|| nearest(&originals, ts, same_speaker))
            }
        };
        match target {
            Some(ix) => {
                let original = &mut originals[ix];
                let language = message.language.clone().unwrap_or_default();
                original.item.translation = join(&original.item.translation, &text, &language);
                original.translation_language = language;
            }
            None => translation_only.push(Original {
                source_starts: Vec::new(),
                item: TranscriptItem {
                    speaker: speaker.map(str::to_string).unwrap_or_else(default_speaker),
                    start: start_of(ts),
                    timestamp: message
                        .timestamp
                        .filter(|value| value.is_finite())
                        .unwrap_or_default(),
                    text: String::new(),
                    translation: text,
                    source_ranges: Vec::new(),
                },
                timestamp: ts,
                utterance: None,
                language: String::new(),
                translation_language: message.language.clone().unwrap_or_default(),
            }),
        }
    }

    // Consecutive messages of one speaker form a turn until it is long
    // enough and both texts end a sentence.
    let mut grouped = Vec::new();
    let mut pending: Option<Original> = None;
    for current in originals {
        match pending.as_mut() {
            Some(p) if p.item.speaker == current.item.speaker => {
                p.item.text = join(&p.item.text, &current.item.text, &p.language);
                if !current.item.source_ranges.is_empty() {
                    let prefix = p.item.text.len() - current.item.text.len();
                    p.source_starts
                        .push(p.item.text[..prefix].encode_utf16().count());
                }
                p.item.translation = join(
                    &p.item.translation,
                    &current.item.translation,
                    &p.translation_language,
                );
                p.item.source_ranges.extend(current.item.source_ranges);
                if p.translation_language.is_empty() {
                    p.translation_language = current.translation_language;
                }
            }
            _ => {
                if let Some(done) = pending.take() {
                    grouped.push(done);
                }
                pending = Some(current);
            }
        }
        let close = pending.as_ref().is_some_and(|p| {
            let has_translation = !p.item.translation.is_empty();
            sentence_end(&p.item.text)
                && (!has_translation || sentence_end(&p.item.translation))
                && p.item.text.chars().count() >= group_min(&p.language, &p.item.text)
                && (!has_translation
                    || p.item.translation.chars().count()
                        >= group_min(&p.translation_language, &p.item.translation))
        });
        if close {
            grouped.extend(pending.take());
        }
    }
    grouped.extend(pending);
    grouped.extend(translation_only);
    let items = grouped.into_iter().flat_map(split_long_item).collect();
    items
}

fn nearest(
    originals: &[Original],
    ts: Option<i64>,
    keep: impl Fn(&Original) -> bool,
) -> Option<usize> {
    let ts = ts?;
    originals
        .iter()
        .enumerate()
        .filter(|(_, o)| keep(o))
        .filter_map(|(ix, o)| Some((ix, (o.timestamp? - ts).abs())))
        .filter(|(_, distance)| *distance <= MAX_PAIR_DISTANCE_MS)
        .min_by_key(|(_, distance)| *distance)
        .map(|(ix, _)| ix)
}

fn speaker_of(message: &TranscriptMessage) -> String {
    message
        .speaker
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_speaker)
}

fn default_speaker() -> String {
    "unknown".into()
}

/// Drops a leading "Speaker 1:" the server sometimes repeats in translations.
fn strip_speaker_label(text: &str, speaker: Option<&str>) -> String {
    let mut text = text.trim();
    if let Some(speaker) = speaker {
        for sep in [":", "：", " -", " —"] {
            if let Some(rest) = text.strip_prefix(&format!("{speaker}{sep}")) {
                text = rest.trim_start();
                break;
            }
        }
    }
    text.to_string()
}

/// `isHighDensityLanguage` (`shared/sentence-segmentation.ts`). Without a
/// usable language the text decides: CJK characters group as dense.
pub fn is_high_density(language: &str, text: &str) -> bool {
    const DENSE: [&str; 18] = [
        "ar", "bn", "fa", "gu", "he", "hi", "ja", "ko", "ml", "mr", "pa", "ta", "te", "th", "tl",
        "ur", "vi", "zh",
    ];
    let lang = language.trim().to_lowercase().replace('_', "-");
    let lang = lang.split('-').next().unwrap_or_default();
    if lang.is_empty() || matches!(lang, "unknown" | "null" | "multi") {
        return text.chars().any(|c| c as u32 >= 0x2E80);
    }
    DENSE.contains(&lang)
}

fn dense(language: &str, text: &str) -> bool {
    is_high_density(language, text)
}

/// Characters a turn needs before it may close at a sentence end:
/// 50 for dense scripts, 250 otherwise (`getMinTranscriptionLength`).
pub fn group_min(language: &str, text: &str) -> usize {
    if dense(language, text) {
        DENSE_GROUP_MIN
    } else {
        GROUP_MIN
    }
}

/// Splits an unusually long stored turn at natural punctuation so the detail
/// view doesn't render a whole recording chunk as one paragraph. The original
/// and translation may have different clause boundaries, so split both sides
/// independently and pair the resulting rows by order.
fn split_long_item(original: Original) -> Vec<TranscriptItem> {
    let text = soft_chunks(&original.item.text, &original.language);
    let translation = soft_chunks(&original.item.translation, &original.translation_language);
    let count = text.len().max(translation.len());
    if count <= 1 {
        return vec![original.item];
    }
    let mut rest = original.item.text.as_str();
    let mut offset = 0;
    (0..count)
        .map(|index| {
            let chunk = text.get(index).cloned().unwrap_or_default();
            let start = offset;
            let end = start + chunk.encode_utf16().count();
            let after = &rest[chunk.len()..];
            rest = after.trim_start();
            offset = end + after[..after.len() - rest.len()].encode_utf16().count();
            let source_ranges = original
                .item
                .source_ranges
                .iter()
                .zip(&original.source_starts)
                .filter_map(|(range, &pos)| {
                    let from = start.max(pos);
                    let to = end.min(pos + (range.end - range.start));
                    (from < to).then(|| TranscriptSourceRange {
                        utterance_id: range.utterance_id.clone(),
                        start: range.start + (from - pos),
                        end: range.start + (to - pos),
                    })
                })
                .collect();
            TranscriptItem {
                speaker: original.item.speaker.clone(),
                start: original.item.start,
                timestamp: original.item.timestamp,
                text: chunk,
                translation: translation.get(index).cloned().unwrap_or_default(),
                source_ranges,
            }
        })
        .collect()
}

fn soft_chunks(text: &str, language: &str) -> Vec<String> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let max = if dense(language, text) { 80 } else { 180 };
    let min = max / 2;
    let mut chunks = Vec::new();
    let mut rest = text;
    while rest.chars().count() > max {
        let chars: Vec<(usize, char)> = rest.char_indices().collect();
        let boundary = chars
            .iter()
            .enumerate()
            .filter(|(count, (index, ch))| *count + 1 >= min && soft_boundary(rest, *index, *ch))
            .find(|(count, _)| *count + 1 <= max)
            .or_else(|| {
                chars.iter().enumerate().find(|(count, (index, ch))| {
                    *count + 1 > max && soft_boundary(rest, *index, *ch)
                })
            });
        let Some((_, (index, ch))) = boundary else {
            break;
        };
        let end = index + ch.len_utf8();
        let chunk = rest[..end].trim();
        if chunk.is_empty() {
            break;
        }
        chunks.push(chunk.to_string());
        rest = rest[end..].trim_start();
    }
    if chunks.is_empty() {
        vec![text.to_string()]
    } else {
        if !rest.is_empty() {
            chunks.push(rest.to_string());
        }
        chunks
    }
}

fn soft_boundary(text: &str, index: usize, ch: char) -> bool {
    if ch == '.' {
        let after = &text[index + ch.len_utf8()..];
        return !is_abbreviation(&text[..index])
            && after.chars().next().is_none_or(char::is_whitespace);
    }
    matches!(
        ch,
        '，' | ',' | '；' | ';' | '、' | '。' | '！' | '？' | '!' | '?'
    )
}

fn is_abbreviation(before: &str) -> bool {
    const ABBREVIATIONS: [&str; 15] = [
        "U.S", "Mr", "Dr", "Ms", "Mrs", "Prof", "Inc", "Ltd", "Co", "vs", "etc", "i.e", "e.g",
        "Jr", "Sr",
    ];
    let mut tail = before.chars().rev();
    if let (Some(last), prev) = (tail.next(), tail.next())
        && last.is_ascii_uppercase()
        && prev.is_none_or(|p| p == ' ' || p == '.')
    {
        return true;
    }
    ABBREVIATIONS
        .iter()
        .any(|abbreviation| before.ends_with(abbreviation))
}

fn join(left: &str, right: &str, language: &str) -> String {
    let language = language.trim().to_lowercase().replace('_', "-");
    let language = language.split('-').next().unwrap_or_default();
    if matches!(language, "ja" | "th" | "zh") {
        format!("{}{}", left.trim(), right.trim())
    } else {
        format!("{} {}", left.trim(), right.trim())
            .trim()
            .to_string()
    }
}

fn sentence_end(text: &str) -> bool {
    let trimmed = text
        .trim()
        .trim_end_matches(['"', '\'', '”', '’', ')', '}', ']', '】', '》', '」', '』']);
    trimmed.ends_with(['.', '!', '?', '。', '！', '？', '؟', '।', '॥'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn original(speaker: &str, text: &str, ts: f64) -> TranscriptMessage {
        TranscriptMessage {
            text: Some(text.into()),
            timestamp: Some(ts),
            speaker: Some(speaker.into()),
            language: Some("zh".into()),
            ..Default::default()
        }
    }

    fn translation(speaker: &str, text: &str, ts: f64) -> TranscriptMessage {
        TranscriptMessage {
            translation_status: Some("translation".into()),
            language: Some("en".into()),
            ..original(speaker, text, ts)
        }
    }

    #[test]
    fn every_payload_shape_is_read() {
        let line = r#"{"text":"你好","speaker":"1"}"#;
        assert_eq!(parse_payload(&format!("[{line}]")).len(), 1);
        assert_eq!(
            parse_payload(&format!(r#"{{"transcription":[{line}]}}"#)).len(),
            1
        );
        assert_eq!(
            parse_payload(&format!(r#"{{"messages":[{line},{line}]}}"#)).len(),
            2
        );
        assert_eq!(
            parse_payload(&format!("{line}\n\nnot json\n{line}")).len(),
            2
        );
        assert!(parse_payload("  ").is_empty());
    }

    #[test]
    fn translations_pair_by_timestamp_and_times_start_at_zero() {
        let items = build_items(&[
            original("1", "你好。", 1_793_000_000_000.0),
            translation("1", "Hello.", 1_793_000_000_000.0),
            original("2", "早上好。", 1_793_000_018_000.0),
            translation("2", "Good morning.", 1_793_000_020_500.0),
        ]);
        assert_eq!(items.len(), 2);
        assert_eq!(
            (items[0].start, items[0].translation.as_str()),
            (0.0, "Hello.")
        );
        assert_eq!(
            (items[1].start, items[1].translation.as_str()),
            (18.0, "Good morning.")
        );
    }

    #[test]
    fn utterance_id_wins_and_far_translations_stand_alone() {
        let mut first = original("1", "第一句。", 1_000.0);
        first.utterance_id = Some("u1".into());
        let mut paired = translation("1", "First.", 9_999.0);
        paired.utterance_id = Some("u1".into());
        let items = build_items(&[first, paired, translation("2", "Lonely.", 1_000.0)]);
        assert_eq!(items[0].translation, "First.");
        assert_eq!(items[0].source_ranges[0].utterance_id, "u1");
        assert_eq!(
            items[0].source_ranges[0].end,
            "第一句。".encode_utf16().count()
        );
        assert_eq!(
            (items[1].text.as_str(), items[1].translation.as_str()),
            ("", "Lonely.")
        );
    }

    #[test]
    fn short_turns_of_one_speaker_merge() {
        let items = build_items(&[
            original("1", "今天", 0.0),
            original("1", "开会。", 1.0),
            original("2", "好。", 2.0),
        ]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].text, "今天开会。");
    }

    #[test]
    fn transcript_segments_follow_web_spacing_rules() {
        let mut arabic = original("1", "مرحبا", 0.0);
        arabic.language = Some("ar".into());
        let mut arabic_next = original("1", "بكم.", 1.0);
        arabic_next.language = Some("ar".into());
        let items = build_items(&[arabic, arabic_next]);
        assert_eq!(items[0].text, "مرحبا بكم.");

        let mut thai = original("1", "ภาษา", 0.0);
        thai.language = Some("th".into());
        let mut thai_next = original("1", "ไทย.", 1.0);
        thai_next.language = Some("th".into());
        let items = build_items(&[thai, thai_next]);
        assert_eq!(items[0].text, "ภาษาไทย.");
    }

    #[test]
    fn separate_classroom_bookmarks_for_split_turns_use_utf16_offsets() {
        let left = format!("{}😀，", "甲".repeat(44));
        let right = format!("{}。", "乙".repeat(45));
        let mut message = original("1", &format!("{left}{right}"), 0.);
        message.utterance_id = Some("u".into());
        let rows = build_items(&[message]);
        assert_eq!(rows.len(), 2);
        let boundary = left.encode_utf16().count();
        assert_eq!(rows[0].source_ranges[0].end, boundary);
        assert_eq!(rows[1].source_ranges[0].start, boundary);
        assert_eq!(
            rows[1].source_ranges[0].end,
            boundary + right.encode_utf16().count()
        );
        let mut a = original("1", &left, 0.);
        let mut b = original("1", &right, 1.);
        a.utterance_id = Some("a".into());
        b.utterance_id = Some("b".into());
        let rows = build_items(&[a, b]);
        assert_eq!(rows[0].source_ranges.len(), 1);
        assert_eq!(rows[1].source_ranges.len(), 1);
        assert_eq!(rows[1].source_ranges[0].utterance_id, "b");
        assert_eq!(rows[1].source_ranges[0].start, 0);
    }

    #[test]
    fn long_single_turn_splits_at_natural_chinese_pauses_without_losing_text() {
        let sentence = "需要大幅增加钢材用量，更厚的龙骨，更密集的肋骨，更厚的外板，";
        let text = format!("{}{sentence}最终形成恶性循环。", sentence.repeat(8));
        let items = build_items(&[original("1", &text, 0.0)]);

        assert!(items.len() > 1);
        assert_eq!(
            items
                .iter()
                .map(|item| item.text.as_str())
                .collect::<String>(),
            text
        );
        assert!(items.iter().all(|item| item.text.chars().count() <= 80));
    }

    #[test]
    fn markdown_cache_round_trips_transcript_and_translation() {
        let items = vec![TranscriptItem {
            speaker: "Speaker 1".into(),
            start: 61.125,
            timestamp: 61.125,
            text: "你好，世界。".into(),
            translation: "Hello, world.".into(),
            source_ranges: vec![],
        }];
        let markdown = to_markdown(&items);
        assert_eq!(
            markdown,
            "[00:01:01.125] **Speaker 1**: 你好，世界。\n  > Hello, world."
        );
        assert_eq!(from_markdown(&markdown), items);
    }

    #[test]
    fn markdown_cache_round_trips_bookmark_source_ranges() {
        let items = vec![TranscriptItem {
            speaker: "Speaker 1".into(),
            start: 1.0,
            timestamp: 1.0,
            text: "你好🙂".into(),
            translation: String::new(),
            source_ranges: vec![TranscriptSourceRange {
                utterance_id: "u-1".into(),
                start: 0,
                end: "你好🙂".encode_utf16().count(),
            }],
        }];
        assert_eq!(from_markdown(&to_markdown(&items)), items);
    }
}
