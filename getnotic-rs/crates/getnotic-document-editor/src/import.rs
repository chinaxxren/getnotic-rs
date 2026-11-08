use crate::model::{Block, BlockKind, Document, RichText};
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

/// Parse a local Markdown/TXT file with Quiet.md's paste rules and bring its
/// local images into the document library before the source file can move.
pub fn markdown(path: &Path) -> Result<Document> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    let text = text.trim_start_matches('\u{feff}');
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .trim();
    if text.trim().is_empty() {
        bail!("Cannot import an empty Markdown file");
    }
    let mut blocks = crate::paste::markdown_to_blocks(
        text,
        crate::paste::Off {
            file: true,
            ..Default::default()
        },
    );
    if blocks.first().is_some_and(|b| {
        matches!(b.kind, BlockKind::Heading { level: 1, .. }) && b.text.text.trim() == title
    }) {
        blocks.remove(0);
    }
    if let Some(base) = path.parent() {
        resolve_images(&mut blocks, base);
    }
    crate::editor::image::localize_pasted_images(&mut blocks);
    if blocks.is_empty() {
        blocks.push(Block::text(""));
    }
    Ok(Document {
        title: RichText::plain(title),
        icon: None,
        cover: None,
        blocks,
    })
}

fn resolve_images(blocks: &mut [Block], base: &Path) {
    for block in blocks {
        resolve_images(&mut block.children, base);
        if let BlockKind::Table(table) = &mut block.kind {
            for cell in table.rows.iter_mut().flatten() {
                resolve_images(&mut cell.blocks, base);
            }
        }
        let BlockKind::Image { src, .. } = &mut block.kind else {
            continue;
        };
        if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("data:") {
            continue;
        }
        let relative = src
            .strip_prefix("file://")
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join(src.as_str()));
        *src = relative.to_string_lossy().into_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::markdown;
    use std::fs;

    #[test]
    fn empty_markdown_is_rejected() {
        let path = std::env::temp_dir().join(format!("getnotic-empty-{}.md", uuid::Uuid::new_v4()));
        for contents in ["", "   \n\t", "\u{feff}"] {
            fs::write(&path, contents).unwrap();
            let error = markdown(&path).unwrap_err();
            assert!(error.to_string().contains("empty Markdown"));
        }
        let _ = fs::remove_file(path);
    }
}
