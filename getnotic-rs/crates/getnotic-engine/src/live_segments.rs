//! Live transcript segments from GetNotic server messages, as the web client
//! builds them (`newnote/transcription/segmentState.ts`): one segment per
//! speaker turn, with the settled text (`text`), the part still being
//! recognized (`temp`) and its translation. A long turn is split at a
//! sentence end so segments stay readable.

/// One server `transcription` message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveMessage {
    pub speaker: String,
    /// Settled text.
    pub text: String,
    /// Text still being recognized; replaces the previous `temp`.
    pub temp: String,
    pub language: String,
    /// `translation` for a translation of the speaker's latest segment.
    pub translation_status: String,
    /// Seconds from the start of the recording.
    pub time: f64,
    /// The server's utterance id; a translation names the utterance it translates.
    pub utterance_id: Option<String>,
    /// The message's wall-clock `timestamp` (ms), to pair translations by time.
    pub timestamp: Option<f64>,
    /// A final with the same utterance id replaces its provisional text completely.
    pub is_final: bool,
}

/// Translations further than this from every segment of the speaker are
/// dropped (`MAX_TRANSLATION_PAIR_DISTANCE_SECONDS`).
const MAX_PAIR_DISTANCE_MS: f64 = 5_000.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveSegment {
    pub speaker: String,
    pub time: f64,
    /// Every utterance id this segment holds text from (`utteranceIds`).
    pub utterance_ids: Vec<String>,
    pub timestamp: Option<f64>,
    pub language: String,
    pub settled: String,
    pub pending: String,
    pub translation: String,
    pub translation_language: String,
    pub translation_pending: String,
    pub completed: bool,
}

impl LiveSegment {
    /// What the transcript shows: the settled text, then the pending part.
    pub fn display_text(&self) -> String {
        let settled = self.settled.trim();
        let pending = self.pending.trim();
        if pending.is_empty() || self.completed {
            settled.to_string()
        } else {
            append(settled, pending, &self.language)
        }
    }

    pub fn display_translation(&self) -> String {
        append(
            self.translation.trim(),
            self.translation_pending.trim(),
            &self.language,
        )
    }

    fn finalize(&mut self) {
        let text = self.display_text();
        if text.is_empty() {
            return;
        }
        self.settled = with_ending(&text, &self.language);
        self.pending.clear();
        self.translation = self.display_translation();
        self.translation_pending.clear();
        self.completed = true;
    }
}

/// R2T2 sends a full replacement hypothesis and one final per timed utterance.
pub(crate) fn apply_r2t2(segments: &mut Vec<LiveSegment>, message: &LiveMessage) -> bool {
    let Some(id) = message.utterance_id.as_ref() else {
        return apply(segments, message);
    };
    let row = match segments.last_mut() {
        Some(row) if row.utterance_ids.contains(id) => row,
        _ => {
            segments.push(LiveSegment {
                time: message.time,
                speaker: message.speaker.clone(),
                language: message.language.clone(),
                utterance_ids: vec![id.clone()],
                ..Default::default()
            });
            segments.last_mut().unwrap()
        }
    };
    row.settled.clone_from(&message.text);
    row.pending.clone_from(&message.temp);
    row.completed = message.is_final;
    true
}

/// Applies one message. Returns true when the segments changed.
pub fn apply(segments: &mut Vec<LiveSegment>, message: &LiveMessage) -> bool {
    let text = message.text.trim();
    let temp = message.temp.trim();
    if text.is_empty() && temp.is_empty() {
        return false;
    }
    let speaker = message.speaker.trim().to_string();

    if message.translation_status == "translation" {
        let Some(index) = translation_target(segments, &speaker, message) else {
            return false;
        };
        let segment = &mut segments[index];
        if !message.language.trim().is_empty() {
            segment.translation_language = message.language.clone();
        }
        if !text.is_empty() {
            segment.translation = merge_translation(&segment.translation, text, &message.language);
        }
        segment.translation_pending = temp.to_string();
        return true;
    }

    // A new speaker finishes the previous turn.
    if let Some(last) = segments.last_mut()
        && !last.completed
        && last.speaker != speaker
    {
        last.finalize();
    }

    // The server can emit a revised final for a turn after another speaker's
    // interim message. Keep that revision on the existing row, as the web
    // client does, instead of rendering every revision as a new row.
    if let Some(index) = recent_same_speaker(segments, &speaker, message, text) {
        let segment = &mut segments[index];
        let existing = segment.display_text();
        let normalized_existing = normalize_for_compare(&existing);
        let normalized_text = normalize_for_compare(text);
        if !normalized_text.is_empty() && normalized_existing.contains(&normalized_text) {
            if temp.is_empty() {
                return false;
            }
            segment.pending = temp.to_string();
            segment.completed = false;
            return true;
        }
        if !normalized_existing.is_empty() && normalized_text.contains(&normalized_existing) {
            segment.settled = text.to_string();
            segment.pending = temp.to_string();
            segment.completed = false;
            segment.timestamp = message.timestamp.or(segment.timestamp);
            if !message.language.trim().is_empty() {
                segment.language = message.language.trim().to_string();
            }
            return true;
        }
    }

    let language = message.language.trim().to_string();
    match segments
        .last_mut()
        .filter(|s| !s.completed && s.speaker == speaker)
    {
        Some(last) => {
            if !temp.is_empty() {
                last.pending = temp.to_string();
            }
            if !text.is_empty() {
                last.settled = append(&last.settled, text, &last.language);
                last.pending = if message.is_final
                    && temp.is_empty()
                    && message
                        .utterance_id
                        .as_ref()
                        .is_some_and(|id| last.utterance_ids.contains(id))
                {
                    String::new()
                } else {
                    remove_overlap(&last.pending, text)
                };
            }
            if !language.is_empty() {
                last.language = language;
            }
            if let Some(id) = message.utterance_id.as_deref().filter(|id| !id.is_empty())
                && !last.utterance_ids.iter().any(|known| known == id)
            {
                last.utterance_ids.push(id.to_string());
            }
            if message.timestamp.is_some() {
                last.timestamp = message.timestamp;
            }
        }
        None => segments.push(LiveSegment {
            speaker,
            time: message.time.max(0.0),
            utterance_ids: message
                .utterance_id
                .iter()
                .filter(|id| !id.is_empty())
                .cloned()
                .collect(),
            timestamp: message.timestamp,
            language,
            settled: text.to_string(),
            pending: temp.to_string(),
            ..LiveSegment::default()
        }),
    }

    // Split a long turn at a sentence end, keeping the rest open.
    let last = segments.len() - 1;
    if let Some(split) = split_point(&segments[last].settled, &segments[last].language) {
        let open = &mut segments[last];
        let rest = open.settled[split..].trim().to_string();
        let pending = std::mem::take(&mut open.pending);
        open.settled = open.settled[..split].trim().to_string();
        open.completed = true;
        if !rest.is_empty() || !pending.trim().is_empty() {
            let next = LiveSegment {
                speaker: open.speaker.clone(),
                time: message.time.max(open.time),
                language: open.language.clone(),
                settled: rest,
                pending,
                ..LiveSegment::default()
            };
            segments.push(next);
        }
    }
    true
}

fn recent_same_speaker(
    segments: &[LiveSegment],
    speaker: &str,
    message: &LiveMessage,
    text: &str,
) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    let timestamp = message.timestamp?;
    segments
        .iter()
        .enumerate()
        .rev()
        .find_map(|(index, segment)| {
            (segment.speaker == speaker
                && segment.completed
                && segment
                    .timestamp
                    .is_some_and(|at| (at - timestamp).abs() <= MAX_PAIR_DISTANCE_MS)
                && (normalize_for_compare(&segment.display_text())
                    .contains(&normalize_for_compare(text))
                    || normalize_for_compare(text)
                        .contains(&normalize_for_compare(&segment.display_text()))))
            .then_some(index)
        })
}

fn normalize_for_compare(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !matches!(
                c,
                ' ' | '\t' | '\n' | '.' | ',' | '。' | '，' | '！' | '？' | '!' | '?'
            )
        })
        .collect()
}

/// The segment a translation belongs to (`findTranslationTargetIndex`): the
/// one holding its utterance id; else the speaker's segment with the same
/// timestamp; else the nearest within five seconds; without a timestamp,
/// the speaker's first segment still being translated.
fn translation_target(
    segments: &[LiveSegment],
    speaker: &str,
    message: &LiveMessage,
) -> Option<usize> {
    if let Some(id) = message.utterance_id.as_deref().filter(|id| !id.is_empty()) {
        return segments
            .iter()
            .position(|s| s.utterance_ids.iter().any(|known| known == id));
    }
    let candidates: Vec<usize> = (0..segments.len())
        .filter(|&i| segments[i].speaker == speaker && !segments[i].display_text().is_empty())
        .collect();
    let Some(timestamp) = message.timestamp else {
        return candidates
            .iter()
            .copied()
            .find(|&i| !segments[i].completed || segments[i].translation.is_empty())
            .or_else(|| candidates.last().copied());
    };
    if let Some(&exact) = candidates
        .iter()
        .find(|&&i| segments[i].timestamp == Some(timestamp))
    {
        return Some(exact);
    }
    candidates
        .iter()
        .filter_map(|&i| segments[i].timestamp.map(|t| (i, (t - timestamp).abs())))
        .filter(|(_, distance)| *distance <= MAX_PAIR_DISTANCE_MS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// `isHighDensityLanguage`; without a language, CJK text counts as dense.
fn dense(language: &str) -> bool {
    getnotic_ai::getnotic_transcript::is_high_density(language, "")
}

/// Strong sentence ends. Commas remain inside the current sentence.
fn is_ending(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '.' | '!' | '?' | '؟' | '।' | '॥')
}

/// Joins two pieces; languages without word spaces join directly.
fn append(left: &str, right: &str, language: &str) -> String {
    let (left, right) = (left.trim(), right.trim());
    if left.is_empty() {
        return right.to_string();
    }
    if right.is_empty() {
        return left.to_string();
    }
    let cjk = |c: char| c as u32 >= 0x2E80;
    let joined = left.chars().last().is_some_and(cjk) || right.chars().next().is_some_and(cjk);
    if joined || (dense(language) && !language.is_empty()) {
        format!("{left}{right}")
    } else {
        format!("{left} {right}")
    }
}

/// Translation updates may repeat a settled snapshot; don't append it twice.
fn merge_translation(previous: &str, next: &str, language: &str) -> String {
    let previous = previous.trim();
    let next = next.trim();
    if previous.is_empty() || next.starts_with(previous) {
        return next.to_string();
    }
    if previous.starts_with(next) {
        return previous.to_string();
    }
    append(previous, next, language)
}

fn with_ending(text: &str, language: &str) -> String {
    let text = text.trim();
    if text.chars().last().is_some_and(is_ending) {
        return text.to_string();
    }
    let cjk = text.chars().last().is_some_and(|c| c as u32 >= 0x2E80);
    if cjk || (dense(language) && !language.is_empty()) {
        format!("{text}。")
    } else {
        format!("{text}.")
    }
}

/// The byte offset after the first sentence end once the text is long
/// enough: 50 characters for dense scripts, 250 otherwise (`utils.ts`).
/// A turn that ends exactly at a sentence end closes too, with no remainder
/// (`findSentenceSplitPoint` returns the text length then).
fn split_point(text: &str, language: &str) -> Option<usize> {
    let min = getnotic_ai::getnotic_transcript::group_min(language, text);
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (count, &(index, c)) in chars.iter().enumerate() {
        if count + 1 < min || !is_ending(c) {
            continue;
        }
        // "U.S." and "Mr." are not sentence ends.
        if c == '.' && is_abbreviation(&text[..index]) {
            continue;
        }
        return Some(index + c.len_utf8());
    }

    None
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
    ABBREVIATIONS.iter().any(|a| before.ends_with(a))
}

/// Drops the start of `pending` that `settled` already contains
/// (`removeOverlapFromTranscription`).
fn remove_overlap(pending: &str, settled: &str) -> String {
    let pending = pending.trim();
    let settled = settled.trim();
    if pending.is_empty() || settled.is_empty() {
        return pending.to_string();
    }
    if settled.contains(pending) {
        return String::new();
    }
    let bounds: Vec<usize> = pending
        .char_indices()
        .map(|(i, _)| i)
        .skip(1)
        .chain([pending.len()])
        .collect();
    for &end in bounds.iter().rev() {
        if settled.contains(&pending[..end]) {
            return pending[end..].trim().to_string();
        }
    }
    pending.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(speaker: &str, text: &str, temp: &str) -> LiveMessage {
        LiveMessage {
            speaker: speaker.into(),
            text: text.into(),
            temp: temp.into(),
            ..Default::default()
        }
    }

    #[test]
    fn translations_pair_by_utterance_id_then_timestamp() {
        let mut segments = Vec::new();
        let mut first = message("1", "第一句。", "");
        first.utterance_id = Some("u1".into());
        first.timestamp = Some(1_000.0);
        apply(&mut segments, &first);
        let mut second = message("2", "第二句", "");
        second.utterance_id = Some("u2".into());
        second.timestamp = Some(4_000.0);
        apply(&mut segments, &second);

        let mut by_id = message("1", "First.", "");
        by_id.translation_status = "translation".into();
        by_id.utterance_id = Some("u1".into());
        apply(&mut segments, &by_id);
        assert_eq!(segments[0].display_translation(), "First.");
        assert!(segments[1].display_translation().is_empty());

        let mut by_time = message("2", "Second", "");
        by_time.translation_status = "translation".into();
        by_time.timestamp = Some(4_500.0);
        apply(&mut segments, &by_time);
        assert_eq!(segments[1].display_translation(), "Second");

        let mut too_far = message("2", "Lost", "");
        too_far.translation_status = "translation".into();
        too_far.timestamp = Some(60_000.0);
        assert!(!apply(&mut segments, &too_far));
    }

    #[test]
    fn repeated_and_cumulative_translation_updates_are_idempotent() {
        let mut segments = Vec::new();
        let mut original = message("1", "你好", "");
        original.utterance_id = Some("u1".into());
        apply(&mut segments, &original);

        let mut translated = message("1", "Hello", "");
        translated.translation_status = "translation".into();
        translated.utterance_id = Some("u1".into());
        apply(&mut segments, &translated);
        apply(&mut segments, &translated);
        assert_eq!(segments[0].display_translation(), "Hello");

        translated.text = "Hello there".into();
        apply(&mut segments, &translated);
        assert_eq!(segments[0].display_translation(), "Hello there");

        translated.text = "How are you?".into();
        apply(&mut segments, &translated);
        assert_eq!(
            segments[0].display_translation(),
            "Hello there How are you?"
        );
    }

    #[test]
    fn temp_text_is_replaced_and_settled_text_appended() {
        let mut segments = Vec::new();
        apply(&mut segments, &message("1", "", "今天"));
        apply(&mut segments, &message("1", "", "今天开会"));
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].display_text(), "今天开会");
        apply(&mut segments, &message("1", "今天开会", "讨论"));
        assert_eq!(segments[0].settled, "今天开会");
        assert_eq!(segments[0].display_text(), "今天开会讨论");
        assert!(!segments[0].completed);
    }

    #[test]
    fn a_new_speaker_finishes_the_previous_turn() {
        let mut segments = Vec::new();
        apply(&mut segments, &message("1", "你好", ""));
        apply(&mut segments, &message("2", "", "早上好"));
        assert_eq!(segments.len(), 2);
        assert!(segments[0].completed);
        assert_eq!(segments[0].settled, "你好。");
        assert_eq!(segments[1].speaker, "2");
    }

    #[test]
    fn translation_attaches_to_the_speakers_latest_segment() {
        let mut segments = Vec::new();
        apply(&mut segments, &message("1", "你好", ""));
        let mut translation = message("1", "Hello", "");
        translation.translation_status = "translation".into();
        translation.language = "en".into();
        apply(&mut segments, &translation);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].display_translation(), "Hello");
    }

    #[test]
    fn long_turns_split_at_a_sentence_end() {
        let mut segments = Vec::new();
        // Over 50 characters, so the turn splits once more text is appended,
        // as `segmentState.ts` does when it updates an open segment.
        let first = "这是一段很长的发言内容，用来测试分段逻辑是否会在足够长的时候按照句号切开，并且把句号后面剩余的部分保留成新的一段文字。";
        apply(&mut segments, &message("1", "这是一段很长的发言内容", ""));
        let rest = first.strip_prefix("这是一段很长的发言内容").unwrap();
        apply(&mut segments, &message("1", &format!("{rest}剩下的话"), ""));
        assert_eq!(segments.len(), 2);
        assert!(segments[0].completed);
        assert!(segments[0].settled.ends_with('。'));
        assert_eq!(segments[1].settled, "剩下的话");
    }

    #[test]
    fn commas_do_not_split_an_unfinished_sentence() {
        let chinese = format!("{}，后续内容", "中".repeat(50));
        assert_eq!(split_point(&chinese, "zh"), None);

        let english = format!("{}{}, tail", "word ".repeat(50), ',');
        assert_eq!(split_point(&english, "en"), None);
    }

    #[test]
    fn revised_turn_updates_old_row_instead_of_duplicating_it() {
        let mut segments = Vec::new();
        let mut first = message("1", "真没想到嫁。", "");
        first.timestamp = Some(1_000.0);
        apply(&mut segments, &first);
        let mut second = message("2", "给你竟是这种。", "");
        second.timestamp = Some(1_500.0);
        apply(&mut segments, &second);
        let mut revised = message("1", "真没想到嫁。", "");
        revised.timestamp = Some(2_000.0);
        apply(&mut segments, &revised);
        let mut longer = message("2", "给你竟是这种光景。", "");
        longer.timestamp = Some(3_000.0);
        apply(&mut segments, &longer);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].display_text(), "真没想到嫁。");
        assert_eq!(segments[1].display_text(), "给你竟是这种光景。");
    }
}
