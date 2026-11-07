//! Evidence markers in Ask answers (`ChatCitationParser.swift`).
//!
//! The assistant writes `[meeting:<id>@m:ss]`, `[meeting:<id>]` or
//! `[screen:<n>]` inline. The UI shows them as numbered `[n]` references,
//! deduped in order of first appearance, so a repeated source keeps its number.

/// One cited source. Meeting ids may be full UUIDs or short-id prefixes.
#[derive(Clone, Debug, PartialEq)]
pub enum CitationSource {
    Meeting { id: String, at: Option<f64> },
    Screen { snapshot_id: i64 },
}

/// A piece of answer text: plain text or a citation reference.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Cite(usize),
}

/// Splits `text` into plain pieces and numbered citations. Invalid markers
/// stay as written. Spaces before punctuation and doubled spaces left around
/// markers are tidied the way the macOS parser does.
pub fn split(text: &str) -> (Vec<Piece>, Vec<CitationSource>) {
    let mut pieces = Vec::new();
    let mut citations: Vec<CitationSource> = Vec::new();
    let mut plain = String::new();
    let mut cursor = 0;
    while let Some(open_rel) = text[cursor..].find('[') {
        let open = cursor + open_rel;
        match parse_marker(&text[open..]) {
            Some((len, source)) => {
                plain.push_str(&text[cursor..open]);
                pieces.push(Piece::Text(std::mem::take(&mut plain)));
                let number = match citations.iter().position(|c| *c == source) {
                    Some(existing) => existing,
                    None => {
                        citations.push(source);
                        citations.len() - 1
                    }
                };
                pieces.push(Piece::Cite(number));
                cursor = open + len;
            }
            None => {
                plain.push_str(&text[cursor..open + 1]);
                cursor = open + 1;
            }
        }
    }
    plain.push_str(&text[cursor..]);
    pieces.push(Piece::Text(plain));

    let mut tidied: Vec<Piece> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match piece {
            Piece::Text(text) => {
                let after_cite = matches!(tidied.last(), Some(Piece::Cite(_)));
                let text = tidy(&text, after_cite);
                if !text.is_empty() {
                    tidied.push(Piece::Text(text));
                }
            }
            cite => tidied.push(cite),
        }
    }
    if let Some(Piece::Text(first)) = tidied.first_mut() {
        *first = first.trim_start().to_string();
    }
    if let Some(Piece::Text(last)) = tidied.last_mut() {
        *last = last.trim_end().to_string();
    }
    (tidied, citations)
}

/// Parses one marker at the start of `text`; returns its byte length.
fn parse_marker(text: &str) -> Option<(usize, CitationSource)> {
    let body = text.strip_prefix('[')?;
    let (kind, rest) = match body.strip_prefix("meeting:") {
        Some(rest) => ("meeting", rest),
        None => ("screen", body.strip_prefix("screen:")?),
    };
    let id_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        .count();
    if id_len == 0 || id_len > 64 {
        return None;
    }
    let id = &rest[..id_len];
    let mut after = &rest[id_len..];
    let mut stamp = None;
    if let Some(time) = after.strip_prefix('@') {
        let stamp_len = time
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b':')
            .count();
        let raw = &time[..stamp_len];
        if !valid_stamp(raw) {
            return None;
        }
        stamp = getnotic_core::time::parse_stamp(raw);
        after = &time[stamp_len..];
    }
    after.strip_prefix(']')?;
    let consumed = text.len() - after.len() + 1;
    let source = if kind == "screen" {
        let snapshot_id: i64 = id.parse().ok().filter(|n| *n > 0)?;
        if stamp.is_some() {
            return None;
        }
        CitationSource::Screen { snapshot_id }
    } else {
        if id.len() < 3 {
            return None;
        }
        CitationSource::Meeting {
            id: id.to_string(),
            at: stamp,
        }
    };
    Some((consumed, source))
}

/// `M:SS`, `MM:SS` or `HH:MM:SS`.
fn valid_stamp(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return false;
    }
    let first_ok = !parts[0].is_empty() && parts[0].len() <= 2;
    first_ok
        && parts[1..].iter().all(|p| p.len() == 2)
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
}

/// Drops spaces before punctuation and collapses repeated spaces after text.
/// `after_text` says whether the piece follows visible text (a marker).
fn tidy(text: &str, after_text: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ' ' || c == '\t' {
            let mut j = i;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            let next_is_punct =
                j < chars.len() && matches!(chars[j], '.' | ',' | ';' | ':' | '!' | '?');
            if next_is_punct {
                i = j;
                continue;
            }
            let previous_is_text = match out.chars().last() {
                Some(previous) => !previous.is_whitespace(),
                None => after_text,
            };
            if j - i >= 2 && previous_is_text {
                out.push(' ');
            } else {
                out.extend(&chars[i..j]);
            }
            i = j;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}
