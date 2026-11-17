use anyhow::{Result, ensure};
use getnotic_core::{Segment, Transcript};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Debug, PartialEq)]
pub(super) struct Candidate {
    pub language: String,
    pub automatic: bool,
}

pub(super) fn candidates(info: &Value, language: &str) -> Vec<Candidate> {
    let language = if matches!(language, "auto" | "match" | "") {
        info["language"].as_str().unwrap_or("en")
    } else {
        language
    };
    let mut result = Vec::new();
    for (key, automatic) in [("subtitles", false), ("automatic_captions", true)] {
        if let Some(languages) = info[key].as_object() {
            for (language, formats) in languages {
                if language != "live_chat"
                    && formats.as_array().is_some_and(|formats| {
                        formats
                            .iter()
                            .any(|f| matches!(f["ext"].as_str(), Some("vtt" | "json3" | "srt")))
                    })
                {
                    result.push(Candidate {
                        language: language.clone(),
                        automatic,
                    });
                }
            }
        }
    }
    let rank = |candidate: &str| {
        if candidate.eq_ignore_ascii_case(language) {
            0
        } else if candidate.split('-').next().map(str::to_ascii_lowercase)
            == language.split('-').next().map(str::to_ascii_lowercase)
        {
            1
        } else if Some(candidate) == info["language"].as_str() {
            2
        } else if candidate == "en" {
            3
        } else {
            4
        }
    };
    result.sort_by_key(|c| (rank(&c.language), c.automatic, c.language.clone()));
    result
}

pub(super) fn parse(path: &Path) -> Result<Transcript> {
    ensure!(
        fs::metadata(path)?.len() <= 16 * 1024 * 1024,
        "Subtitle file is too large."
    );
    let text = fs::read_to_string(path)?;
    let mut segments = if path.extension().is_some_and(|e| e == "json3") {
        parse_json(&text)?
    } else {
        parse_cues(&text)
    };
    segments.retain(|s| {
        s.start.is_finite()
            && s.end.is_finite()
            && s.start >= 0.
            && s.end >= s.start
            && !s.text.trim().is_empty()
    });
    segments.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut deduped: Vec<Segment> = Vec::new();
    for mut segment in segments {
        if let Some(previous) = deduped.last_mut().filter(|p| segment.start <= p.end + 0.1) {
            if previous.text == segment.text {
                previous.end = previous.end.max(segment.end);
                continue;
            }
            // YouTube rolling captions repeat the previous visible line.
            if let Some(rest) = segment
                .text
                .strip_prefix(&previous.text)
                .filter(|rest| rest.starts_with(char::is_whitespace))
            {
                segment.text = rest.trim().to_owned();
            } else {
                let lines: Vec<_> = segment.text.lines().collect();
                if lines.len() > 1 && previous.text.lines().last() == lines.first().copied() {
                    segment.text = lines[1..].join("\n");
                }
            }
        }
        if !segment.text.is_empty() {
            deduped.push(segment);
        }
    }
    ensure!(!deduped.is_empty(), "No usable subtitle text.");
    Ok(Transcript {
        engine: "Downloaded subtitles".into(),
        segments: deduped,
        ..Default::default()
    })
}

fn segment(start: f64, end: f64, text: String) -> Segment {
    Segment {
        start,
        end,
        text,
        speaker: "unknown".into(),
        confidence: None,
        timing_precision: None,
        attribution: None,
    }
}

fn parse_json(text: &str) -> Result<Vec<Segment>> {
    let json: Value = serde_json::from_str(text)?;
    Ok(json["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|event| {
            let start = event["tStartMs"].as_f64()? / 1000.;
            let end = start + event["dDurationMs"].as_f64()? / 1000.;
            let text = event["segs"]
                .as_array()?
                .iter()
                .filter_map(|s| s["utf8"].as_str())
                .collect::<String>();
            Some(segment(start, end, text.trim().to_owned()))
        })
        .collect())
}

fn timestamp(text: &str) -> Option<f64> {
    let parts: Vec<_> = text.split(':').collect();
    if !matches!(parts.len(), 2 | 3) {
        return None;
    }
    let mut result = 0.;
    for part in parts {
        result = result * 60. + part.replace(',', ".").parse::<f64>().ok()?;
    }
    Some(result)
}

fn parse_cues(text: &str) -> Vec<Segment> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let mut lines = block.lines();
        let Some(timing) = lines.find(|line| line.contains(" --> ")) else {
            continue;
        };
        let Some((start, end)) = timing.split_once(" --> ") else {
            continue;
        };
        let Some((start, end)) =
            timestamp(start.trim()).zip(end.split_whitespace().next().and_then(timestamp))
        else {
            continue;
        };
        let raw = lines.collect::<Vec<_>>().join("\n");
        cues.push(segment(start, end, clean_text(&raw)));
    }
    cues
}

fn clean_text(text: &str) -> String {
    let mut output = String::new();
    let mut tag = false;
    for ch in text.chars() {
        match ch {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if !tag => output.push(ch),
            _ => {}
        }
    }
    let entities =
        regex::Regex::new(r"&(#x[0-9a-fA-F]+|#[0-9]+|amp|lt|gt|quot|apos|nbsp);").unwrap();
    entities
        .replace_all(&output, |caps: &regex::Captures<'_>| {
            let entity = &caps[1];
            match entity {
                "amp" => "&".into(),
                "lt" => "<".into(),
                "gt" => ">".into(),
                "quot" => "\"".into(),
                "apos" => "'".into(),
                "nbsp" => " ".into(),
                _ => {
                    let number = if let Some(hex) = entity.strip_prefix("#x") {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        entity[1..].parse().ok()
                    };
                    number
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| caps[0].into())
                }
            }
        })
        .trim()
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_language_manual_precedes_automatic_and_other_languages() {
        let info = serde_json::json!({"language":"en", "subtitles":{"en":[{"ext":"vtt"}],"zh-Hans":[{"ext":"srt"}],"live_chat":[{"ext":"json"}]},"automatic_captions":{"zh-Hans":[{"ext":"json3"}]}});
        let candidates = candidates(&info, "zh-Hans");
        assert_eq!(
            candidates,
            vec![
                Candidate {
                    language: "zh-Hans".into(),
                    automatic: false
                },
                Candidate {
                    language: "zh-Hans".into(),
                    automatic: true
                },
                Candidate {
                    language: "en".into(),
                    automatic: false
                }
            ]
        );
    }
    #[test]
    fn vtt_keeps_timing_decodes_entities_and_removes_rolling_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub.vtt");
        fs::write(&path, "WEBVTT\n\n00:00:01.000 --> 00:00:02.000 align:start\n<c>Hello &amp; &#x4e16;&#30028;</c>\n\n00:00:01.900 --> 00:00:03.000\nHello &amp; 世界\nNext line\n").unwrap();
        let result = parse(&path).unwrap();
        assert_eq!(result.segments.len(), 2);
        assert_eq!(result.segments[0].text, "Hello & 世界");
        assert_eq!(result.segments[1].text, "Next line");
        assert_eq!(result.segments[1].end, 3.);
    }
    #[test]
    fn srt_and_json3_and_empty_captions() {
        assert_eq!(
            parse_cues("1\n00:00:01,250 --> 00:00:02,500\nText")[0].start,
            1.25
        );
        assert_eq!(parse_json(r#"{"events":[{"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"Hello "},{"utf8":"world"}]}]}"#).unwrap()[0].text, "Hello world");
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(parse(file.path()).is_err());
    }
}
