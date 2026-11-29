//! Local OCR fallback for scanned PDF pages.
//!
//! Native text is extracted by `pdf-inspector`. Only pages it marks as needing
//! OCR are rendered in full with PDFium and recognized with
//! PP-OCRv6 Small. Model files are pinned to the same PaddlePaddle exports used
//! by ModuReader and live under `<library>/models/pdf-ocr/ppocr-v6-small-1`.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use anyhow::{Context as _, Result, anyhow, bail};
use firecrawl_pdfium::{Pdfium, PixelFormat, RenderConfig};
use getnotic_core::LibraryPaths;
use image::{DynamicImage, RgbaImage};
use pure_onnx_ocr::{OcrEngine, OcrEngineBuilder, OcrResult};
use sha2::{Digest as _, Sha256};

use crate::download::{self, DownloadSpec};

pub const MODEL_ID: &str = "pdf-ocr-ppocr-v6-small";
pub const DISPLAY_NAME: &str = "PP-OCRv6 Small";
pub const MODEL_LICENSE: &str = "Apache-2.0";
pub const PDFIUM_ID: &str = "pdfium-runtime";
pub const PDFIUM_DISPLAY_NAME: &str = "PDFium runtime";
pub const PDFIUM_VERSION: &str = "8066";
const MODEL_DIRECTORY: &str = "ppocr-v6-small-1";
const PDFIUM_BASE: &str =
    "https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8066";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub const MODEL_FILES: [ModelFile; 3] = [
    ModelFile {
        name: "det.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx",
        size: 9_880_512,
        sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    },
    ModelFile {
        name: "rec.onnx",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
        size: 21_159_378,
        sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
    },
    ModelFile {
        name: "rec.yml",
        url: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml",
        size: 150_579,
        sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
    },
];

#[derive(Clone, Copy)]
struct PdfiumAsset {
    archive: &'static str,
    archive_size: u64,
    archive_sha256: &'static str,
    library_path: &'static str,
    library_name: &'static str,
    library_sha256: &'static str,
}

fn pdfium_asset() -> Option<PdfiumAsset> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some(PdfiumAsset {
            archive: "pdfium-mac-arm64.tgz",
            archive_size: 3_483_717,
            archive_sha256: "336219e80580b93c6523f44db7dc1de59cc497b13a7390ddac84223f68ca162b",
            library_path: "lib/libpdfium.dylib",
            library_name: "libpdfium.dylib",
            library_sha256: "1c5326c2ebf250026715c696ca7a391955028cf34312170ed9cf4d904382e59b",
        }),
        ("macos", "x86_64") => Some(PdfiumAsset {
            archive: "pdfium-mac-x64.tgz",
            archive_size: 3_676_986,
            archive_sha256: "841ecac278cdd46288dd065873522cf72f3996560d8978f473d336f01d59942c",
            library_path: "lib/libpdfium.dylib",
            library_name: "libpdfium.dylib",
            library_sha256: "3653e54d1348cd6024e6d8031f31c0fb33885ad80d4ae9fdf3447a4b366f5a1e",
        }),
        ("linux", "x86_64") => Some(PdfiumAsset {
            archive: "pdfium-linux-x64.tgz",
            archive_size: 3_743_765,
            archive_sha256: "0b43f405477cf2cfc4dbff06905093c3309756c6bca1fb9da99234a2ca97fed2",
            library_path: "lib/libpdfium.so",
            library_name: "libpdfium.so",
            library_sha256: "7670b3c597b02dfa3f98b23b49c3bb52536312f1ea686b739321731b6011f5a9",
        }),
        ("linux", "aarch64") => Some(PdfiumAsset {
            archive: "pdfium-linux-arm64.tgz",
            archive_size: 3_664_840,
            archive_sha256: "0e6f90dccbc6b81fd5d7106abaf164c4222178f024c204d00d526b60fd2ad535",
            library_path: "lib/libpdfium.so",
            library_name: "libpdfium.so",
            library_sha256: "9d00f11a0b27d6860aadd6301c4d18c03d455a2d149f0fbef9dccdb9fb2f19f5",
        }),
        ("windows", "x86_64") => Some(PdfiumAsset {
            archive: "pdfium-win-x64.tgz",
            archive_size: 3_823_498,
            archive_sha256: "739a57d597d864297909cc40a2411eba728490c76a0fa25e3ea299c7f6b07020",
            library_path: "bin/pdfium.dll",
            library_name: "pdfium.dll",
            library_sha256: "d42c452a4cf8ca19a87e9c659d4e05035be742c21696ac13431cf73ac1bbf14b",
        }),
        ("windows", "aarch64") => Some(PdfiumAsset {
            archive: "pdfium-win-arm64.tgz",
            archive_size: 3_596_873,
            archive_sha256: "5d04b6d0281e78613ef836dea2e0fefe6831f3ae92b3573e8fdf55330de67d3d",
            library_path: "bin/pdfium.dll",
            library_name: "pdfium.dll",
            library_sha256: "6742bf441a0333fa5a796abe9f8ce0b23e51400a826255947f279038dfabe7d2",
        }),
        _ => None,
    }
}

static MODEL_ACCESS: OnceLock<RwLock<()>> = OnceLock::new();
static ENGINE: OnceLock<Mutex<Option<(PathBuf, Arc<OcrEngine>)>>> = OnceLock::new();

fn model_access() -> &'static RwLock<()> {
    MODEL_ACCESS.get_or_init(|| RwLock::new(()))
}

fn engine_cache() -> &'static Mutex<Option<(PathBuf, Arc<OcrEngine>)>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

pub fn total_size() -> u64 {
    MODEL_FILES.iter().map(|file| file.size).sum()
}

pub fn model_dir(paths: &LibraryPaths) -> PathBuf {
    paths.models_dir().join("pdf-ocr").join(MODEL_DIRECTORY)
}

pub fn pdfium_dir(paths: &LibraryPaths) -> PathBuf {
    paths.runtimes_dir().join("pdfium").join(format!(
        "{PDFIUM_VERSION}-{}-{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ))
}

pub fn pdfium_download_bytes() -> u64 {
    pdfium_asset().map_or(0, |asset| asset.archive_size)
}

fn pdfium_library(paths: &LibraryPaths) -> Option<PathBuf> {
    let asset = pdfium_asset()?;
    Some(pdfium_dir(paths).join(asset.library_name))
}

pub fn pdfium_installed(paths: &LibraryPaths) -> bool {
    let Some(asset) = pdfium_asset() else {
        return false;
    };
    let Some(path) = pdfium_library(paths) else {
        return false;
    };
    path.is_file()
        && download::read_sidecar(&path)
            .is_some_and(|digest| digest.eq_ignore_ascii_case(asset.library_sha256))
}

pub fn download_pdfium(
    paths: &LibraryPaths,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let asset = pdfium_asset().context("PDFium is unavailable on this platform")?;
    let target = pdfium_dir(paths);
    let parent = target
        .parent()
        .context("PDFium runtime has no parent folder")?;
    std::fs::create_dir_all(parent)?;
    let archive = parent.join(format!(".{}", asset.archive));
    download::download(
        &DownloadSpec {
            url: format!("{PDFIUM_BASE}/{}", asset.archive),
            sha256: asset.archive_sha256.into(),
            size: asset.archive_size,
            dest: archive.clone(),
        },
        cancel,
        progress,
    )?;
    let stage = tempfile::tempdir_in(parent)?;
    download::extract_archive(&archive, stage.path())?;
    let source = stage.path().join(asset.library_path);
    verify_pdfium_library(&source, asset.library_sha256)?;
    let ready = stage.path().join("ready");
    std::fs::create_dir(&ready)?;
    let library = ready.join(asset.library_name);
    std::fs::rename(source, &library)?;
    download::write_sidecar(&library, asset.library_sha256)?;
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
    }
    std::fs::rename(ready, &target)?;
    let _ = download::remove_download(&archive);
    Ok(())
}

pub fn delete_pdfium(paths: &LibraryPaths) -> Result<()> {
    match std::fs::remove_dir_all(pdfium_dir(paths)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(Into::into),
    }
}

fn verify_pdfium_library(path: &std::path::Path, expected: &str) -> Result<()> {
    let actual = format!("{:x}", Sha256::digest(std::fs::read(path)?));
    anyhow::ensure!(
        actual == expected,
        "PDFium library failed its SHA-256 check"
    );
    Ok(())
}

fn file_path(paths: &LibraryPaths, file: &ModelFile) -> PathBuf {
    model_dir(paths).join(file.name)
}

pub fn is_installed(paths: &LibraryPaths) -> bool {
    MODEL_FILES.iter().all(|file| {
        let path = file_path(paths, file);
        std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() == file.size)
            && download::read_sidecar(&path)
                .is_some_and(|digest| digest.eq_ignore_ascii_case(file.sha256))
    })
}

pub fn download(
    paths: &LibraryPaths,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let _guard = model_access()
        .write()
        .map_err(|_| anyhow!("PDF OCR model lock is unavailable"))?;
    let total = total_size();
    let mut completed = 0;
    for file in &MODEL_FILES {
        let spec = DownloadSpec {
            url: file.url.to_string(),
            sha256: file.sha256.to_string(),
            size: file.size,
            dest: file_path(paths, file),
        };
        download::download(&spec, cancel, &mut |done, _| {
            progress(completed + done, total)
        })?;
        completed += file.size;
    }
    progress(total, total);
    Ok(())
}

pub fn delete(paths: &LibraryPaths) -> Result<()> {
    let _guard = model_access()
        .try_write()
        .map_err(|_| anyhow!("PDF OCR model is in use"))?;
    for file in &MODEL_FILES {
        download::remove_download(&file_path(paths, file))?;
    }
    let root = model_dir(paths);
    if let Ok(mut cached) = engine_cache().lock()
        && cached.as_ref().is_some_and(|(path, _)| path == &root)
    {
        *cached = None;
    }
    let _ = std::fs::remove_dir(root);
    let _ = std::fs::remove_dir(paths.models_dir().join("pdf-ocr"));
    Ok(())
}

/// Converts a PDF to complete Markdown, using OCR only on pages whose native
/// text layer is missing or unusable.
pub fn to_markdown(bytes: &[u8], paths: &LibraryPaths) -> Result<String> {
    let extraction =
        pdf_inspector::extract_pages_markdown_mem(bytes, None).context("inspecting PDF pages")?;
    let needs_ocr = extraction.pages.iter().any(|page| page.needs_ocr)
        || !extraction.pages_needing_ocr.is_empty();
    if !needs_ocr {
        return join_pages(extraction.pages.into_iter().map(|page| page.markdown));
    }
    anyhow::ensure!(
        is_installed(paths),
        "PDF OCR model is not downloaded. Open Settings → Local Resources and download PP-OCRv6 Small."
    );
    anyhow::ensure!(
        pdfium_installed(paths),
        "PDFium runtime is not downloaded. Open Settings → Local Resources and download PDFium runtime."
    );
    let _guard = model_access()
        .read()
        .map_err(|_| anyhow!("PDF OCR model lock is unavailable"))?;
    let engine = load_engine(paths)?;
    let pdfium =
        Pdfium::load_from_path(pdfium_library(paths).context("PDFium runtime is unavailable")?)
            .context("loading PDFium runtime")?;
    let document = pdfium
        .load_document(bytes.to_vec(), None)
        .context("opening PDF for OCR")?;
    let flagged = extraction
        .pages_needing_ocr
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    let mut pages = extraction.pages;
    pages.sort_by_key(|page| page.page);
    let mut markdown = Vec::with_capacity(pages.len());
    for page in pages {
        let page_number = page.page + 1;
        if page.needs_ocr || flagged.contains(&page_number) {
            let image = render_page(&document, page_number)
                .with_context(|| format!("rendering PDF page {page_number}"))?;
            let text = recognize(&engine, &image)
                .with_context(|| format!("recognizing scanned PDF page {page_number}"))?;
            if text.trim().is_empty() {
                bail!("PDF OCR found no text on page {page_number}");
            }
            markdown.push(text);
        } else {
            markdown.push(page.markdown);
        }
    }
    join_pages(markdown)
}

fn join_pages(pages: impl IntoIterator<Item = String>) -> Result<String> {
    let text = pages
        .into_iter()
        .map(|page| page.trim().to_string())
        .filter(|page| !page.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    anyhow::ensure!(!text.is_empty(), "PDF contains no readable text");
    Ok(format!("{text}\n"))
}

fn load_engine(paths: &LibraryPaths) -> Result<Arc<OcrEngine>> {
    let dir = model_dir(paths);
    let mut cached = engine_cache()
        .lock()
        .map_err(|_| anyhow!("PDF OCR engine cache is unavailable"))?;
    if let Some((path, engine)) = cached.as_ref()
        && path == &dir
    {
        return Ok(engine.clone());
    }
    let engine = Arc::new(
        OcrEngineBuilder::new()
            .det_model_path(dir.join("det.onnx"))
            .rec_model_path(dir.join("rec.onnx"))
            .dictionary_path(dir.join("rec.yml"))
            .det_threshold(0.2)
            .det_box_threshold(0.45)
            .det_limit_side_len(960)
            .det_max_side_limit(2_000)
            .rec_batch_size(8)
            .build()
            .context("loading PP-OCRv6 Small")?,
    );
    *cached = Some((dir, engine.clone()));
    Ok(engine)
}

fn recognize(engine: &OcrEngine, image: &DynamicImage) -> Result<String> {
    let mut results = engine.run_from_image(image)?;
    results.retain(|result| !result.text.trim().is_empty());
    results.sort_by(reading_order);
    Ok(results
        .into_iter()
        .map(|result| result.text.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n"))
}

fn reading_order(left: &OcrResult, right: &OcrResult) -> Ordering {
    let (left_x, left_y) = top_left(left);
    let (right_x, right_y) = top_left(right);
    left_y
        .partial_cmp(&right_y)
        .unwrap_or(Ordering::Equal)
        .then_with(|| left_x.partial_cmp(&right_x).unwrap_or(Ordering::Equal))
}

fn top_left(result: &OcrResult) -> (f64, f64) {
    result
        .bounding_box
        .exterior()
        .points()
        .fold((f64::MAX, f64::MAX), |(x, y), point| {
            (x.min(point.x()), y.min(point.y()))
        })
}

fn render_page(document: &firecrawl_pdfium::PdfDocument, page_number: u32) -> Result<DynamicImage> {
    let index = usize::try_from(page_number.saturating_sub(1))?;
    let page = document.page(index)?;
    let rendered = page.render(
        &RenderConfig::new()
            .dpi(150.0)
            .pixel_format(PixelFormat::Rgba8)
            .max_output_bytes(256 * 1024 * 1024),
    )?;
    let row_bytes = rendered.width() as usize * 4;
    let mut pixels = Vec::with_capacity(row_bytes * rendered.height() as usize);
    for row in rendered.pixels().chunks(rendered.stride()) {
        let slice = row
            .get(..row_bytes)
            .context("PDFium bitmap row is shorter than expected")?;
        pixels.extend_from_slice(slice);
    }
    RgbaImage::from_raw(rendered.width(), rendered.height(), pixels)
        .map(DynamicImage::ImageRgba8)
        .context("PDFium returned an invalid page bitmap")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_files_are_pinned_to_ppocr_v6_small() {
        assert_eq!(total_size(), 31_190_469);
        for file in MODEL_FILES {
            assert!(file.url.starts_with("https://huggingface.co/PaddlePaddle/"));
            assert_eq!(file.sha256.len(), 64);
            assert!(download::source_refusal(file.url, file.sha256, false).is_none());
        }
    }

    #[test]
    fn installed_requires_every_verified_file() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(directory.path());
        assert!(!is_installed(&paths));
        std::fs::create_dir_all(model_dir(&paths)).unwrap();
        for file in &MODEL_FILES {
            let path = file_path(&paths, file);
            std::fs::File::create(&path)
                .unwrap()
                .set_len(file.size)
                .unwrap();
            download::write_sidecar(&path, file.sha256).unwrap();
        }
        assert!(is_installed(&paths));
        delete(&paths).unwrap();
        assert!(!is_installed(&paths));
    }

    #[test]
    #[cfg(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
    ))]
    fn pdfium_asset_is_pinned_for_supported_platforms() {
        let asset = pdfium_asset().unwrap();
        assert!(asset.archive.ends_with(".tgz"));
        assert_eq!(asset.archive_sha256.len(), 64);
        assert_eq!(asset.library_sha256.len(), 64);
        assert!(pdfium_download_bytes() > 3_000_000);
    }

    #[test]
    #[ignore = "downloads about 31 MB of pinned PP-OCRv6 model files"]
    fn downloads_and_loads_pinned_model() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(directory.path());
        download(&paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert!(is_installed(&paths));
        let engine = load_engine(&paths).unwrap();
        let blank = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            128,
            64,
            image::Rgb([255, 255, 255]),
        ));
        assert!(recognize(&engine, &blank).unwrap().is_empty());
    }

    #[test]
    #[ignore = "downloads the model and reads GETNOTIC_PDF_OCR_FIXTURE"]
    fn recognizes_scanned_pdf_fixture() {
        let fixture = std::env::var_os("GETNOTIC_PDF_OCR_FIXTURE")
            .map(PathBuf::from)
            .expect("set GETNOTIC_PDF_OCR_FIXTURE to a scanned PDF");
        let temporary = tempfile::tempdir().unwrap();
        let root = std::env::var_os("GETNOTIC_PDF_OCR_LIBRARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| temporary.path().to_path_buf());
        let paths = LibraryPaths::new(root);
        if !is_installed(&paths) {
            download(&paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        }
        if !pdfium_installed(&paths) {
            download_pdfium(&paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        }
        let markdown = to_markdown(&std::fs::read(fixture).unwrap(), &paths).unwrap();
        assert!(
            markdown.to_ascii_lowercase().contains("getnotic pdf ocr"),
            "{markdown}"
        );
    }
}
