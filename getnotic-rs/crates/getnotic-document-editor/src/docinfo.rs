use crate::model::{Block, BlockKind, Document};

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x2fa1f | 0x3040..=0x30ff | 0xac00..=0xd7af)
}

pub fn word_count(s: &str) -> usize {
    let mut n = 0;
    let mut in_word = false;
    for c in s.chars() {
        let wordy = c.is_alphanumeric() && !is_cjk(c)
            || (in_word && matches!(c, '\'' | '’' | '-' | '.' | '_'));
        if wordy {
            if !in_word {
                n += 1;
            }
            in_word = true;
        } else {
            in_word = false;
            if !c.is_whitespace() && !c.is_ascii() && c != '\u{fffc}' {
                n += 1;
            }
        }
    }
    n
}

pub fn blocks_word_count(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| {
            let cells = match &b.kind {
                BlockKind::Table(t) => t
                    .rows
                    .iter()
                    .flatten()
                    .map(|c| blocks_word_count(&c.blocks))
                    .sum(),
                _ => 0,
            };
            word_count(&b.text.text) + blocks_word_count(&b.children) + cells
        })
        .sum()
}

pub fn char_count(s: &str) -> usize {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '\u{fffc}')
        .count()
}
pub fn doc_text(doc: &Document) -> String {
    format!("{}\n{}", doc.title.text, doc.plain_text())
}
