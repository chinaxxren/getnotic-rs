use crate::model::{Block, BlockKind, Document, RichText};
use anyhow::{Context as _, Result, bail};
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Parse a local Markdown/TXT file with Quiet.md's paste rules and bring its
/// local images into the document library before the source file can move.
pub fn markdown(path: &Path) -> Result<Document> {
    let bytes = std::fs::read(path)?;
    let text = String::from_utf8_lossy(&bytes);
    parse_markdown(path, &text, true)
}

pub fn can_convert(path: &Path) -> bool {
    anydoc::Format::from_path(path).is_some()
}

/// Convert supported files locally, without resolving image paths.
pub fn converted(path: &Path) -> Result<Document> {
    let format = anydoc::Format::from_path(path).context("Unsupported document format")?;
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        bail!("Not a regular file");
    }
    if meta.len() > MAX_BYTES {
        bail!("Document exceeds the 64 MiB import limit");
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!("Document exceeds the 64 MiB import limit");
    }
    let text = anydoc::to_markdown_bytes(&bytes, format)?;
    parse_markdown(path, &text, false)
}

pub fn needs_pdf_ocr(error: &anyhow::Error) -> bool {
    matches!(
        error.downcast_ref::<anydoc::ConvertError>(),
        Some(anydoc::ConvertError::NeedsOcr { .. })
    )
}

/// Repeats a PDF conversion with local OCR for only the scanned/image-only
/// pages. The caller must invoke this only after [`converted`] reports
/// [`anydoc::ConvertError::NeedsOcr`].
pub fn converted_pdf_with_ocr(
    path: &Path,
    paths: &getnotic_core::LibraryPaths,
) -> Result<Document> {
    anyhow::ensure!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")),
        "PDF OCR only supports PDF files"
    );
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let metadata = std::fs::metadata(path)?;
    anyhow::ensure!(metadata.is_file(), "Not a regular file");
    anyhow::ensure!(
        metadata.len() <= MAX_BYTES,
        "Document exceeds the 64 MiB import limit"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Document exceeds the 64 MiB import limit"
    );
    let text = getnotic_ai::pdf_ocr::to_markdown(&bytes, paths)?;
    parse_markdown(path, &text, false)
}

fn parse_markdown(path: &Path, text: &str, import_images: bool) -> Result<Document> {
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
            file: import_images,
            ..Default::default()
        },
    );
    if blocks.first().is_some_and(|b| {
        matches!(b.kind, BlockKind::Heading { level: 1, .. }) && b.text.text.trim() == title
    }) {
        blocks.remove(0);
    }
    if import_images {
        if let Some(base) = path.parent() {
            resolve_images(&mut blocks, base);
        }
        crate::editor::image::localize_pasted_images(&mut blocks);
    }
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
    use super::{
        can_convert, converted, converted_pdf_with_ocr, markdown, needs_pdf_ocr, parse_markdown,
    };
    use std::fs;
    use std::path::{Path, PathBuf};

    fn fixture(filename: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/import")
            .join(filename)
    }

    #[test]
    fn conversion_accepts_every_supported_extension() {
        for ext in [
            "doc", "docx", "docm", "ppt", "pps", "pot", "pptx", "pptm", "ppsx", "ppsm", "xls",
            "xlsx", "xlsm", "xlsb", "odt", "ods", "odp", "rtf", "epub", "csv", "pdf",
        ] {
            for ext in [ext.to_string(), ext.to_ascii_uppercase()] {
                assert!(
                    can_convert(&Path::new("file").with_extension(&ext)),
                    "{ext}"
                );
            }
        }
        for name in ["notes.md", "notes.txt", "notes.xml", "page.html", "noext"] {
            assert!(!can_convert(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn imports_csv_table_and_rtf_text() {
        let csv = converted(&fixture("table.CSV")).unwrap();
        assert!(
            csv.blocks
                .iter()
                .any(|block| matches!(block.kind, super::BlockKind::Table(_)))
        );
        let rtf = converted(&fixture("notes.rtf")).unwrap();
        assert!(
            rtf.blocks
                .iter()
                .any(|block| block.text.text == "Quarterly review")
        );
    }

    #[test]
    fn imports_word_and_text_pdf_as_editable_notes() {
        for (name, text) in [
            (
                "word.docx",
                "Quarterly review \u{4e2d}\u{6587}\u{7b14}\u{8bb0}",
            ),
            ("text.pdf", "Quarterly review"),
        ] {
            let path = fixture(name);
            let doc = converted(&path).unwrap();
            assert_eq!(doc.title.text, path.file_stem().unwrap().to_str().unwrap());
            assert!(doc.blocks.iter().any(|block| block.text.text == text));
        }
    }

    #[test]
    fn rejects_scan_without_ocr() {
        let err = converted(&fixture("scan.pdf")).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<anydoc::ConvertError>(),
            Some(anydoc::ConvertError::NeedsOcr { .. })
        ));
        assert!(needs_pdf_ocr(&err));
    }

    #[test]
    fn scanned_pdf_fallback_names_the_missing_local_model() {
        let directory = tempfile::tempdir().unwrap();
        let paths = getnotic_core::LibraryPaths::new(directory.path());
        let error = converted_pdf_with_ocr(&fixture("scan.pdf"), &paths).unwrap_err();
        assert!(error.to_string().contains("PP-OCRv6 Small"));
    }

    #[test]
    #[ignore = "requires GETNOTIC_IMPORT_PDF and GETNOTIC_IMPORT_LIBRARY; no downloads"]
    fn imports_external_pdf_with_installed_resources() {
        let path = PathBuf::from(std::env::var_os("GETNOTIC_IMPORT_PDF").expect("PDF path"));
        let paths = getnotic_core::LibraryPaths::new(
            PathBuf::from(std::env::var_os("GETNOTIC_IMPORT_LIBRARY").expect("library path")),
        );
        let started = std::time::Instant::now();
        let result = match converted(&path) {
            Err(error) if needs_pdf_ocr(&error) => {
                eprintln!("native extraction requires OCR: {error}");
                converted_pdf_with_ocr(&path, &paths)
            }
            result => result,
        };
        let doc = result.expect("PDF must import completely");
        assert!(!doc.blocks.is_empty());
        let directory = tempfile::tempdir().unwrap();
        let id = {
            let mut store = fdl_core::store::Store::open_at(directory.path().to_path_buf()).unwrap();
            store.create_from(&doc).expect("import must save")
        };
        let store = fdl_core::store::Store::open_at(directory.path().to_path_buf()).unwrap();
        let saved = store.load(&id).expect("import must reopen");
        assert_eq!(saved.title.text, doc.title.text);
        assert_eq!(saved.blocks.len(), doc.blocks.len());
        assert_eq!(saved.plain_text(), doc.plain_text());
        eprintln!(
            "import saved and reopened: blocks={} elapsed={:?}",
            saved.blocks.len(),
            started.elapsed()
        );
    }

    #[test]
    fn converted_markdown_does_not_create_image_blocks() {
        let doc = parse_markdown(
            Path::new("import.pdf"),
            "![local](/tmp/picture.png)\n![remote](https://example.com/picture.png)",
            false,
        )
        .unwrap();
        assert_eq!(doc.blocks.len(), 2);
        assert!(
            doc.blocks
                .iter()
                .all(|block| !matches!(block.kind, super::BlockKind::Image { .. }))
        );
    }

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
