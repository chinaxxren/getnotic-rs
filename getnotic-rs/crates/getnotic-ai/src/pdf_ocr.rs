//! Local OCR fallback for scanned PDF pages.
//!
//! Native text is extracted by `pdf-inspector`. Only pages it marks as needing
//! OCR are decoded from their largest embedded page image and recognized with
//! PP-OCRv6 Small. Model files are pinned to the same PaddlePaddle exports used
//! by ModuReader and live under `<library>/models/pdf-ocr/ppocr-v6-small-1`.

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use anyhow::{Context as _, Result, anyhow, bail};
use getnotic_core::LibraryPaths;
use image::{DynamicImage, GrayImage, RgbImage};
use lopdf::Document;
use pure_onnx_ocr::{OcrEngine, OcrEngineBuilder, OcrResult};

use crate::download::{self, DownloadSpec};

pub const MODEL_ID: &str = "pdf-ocr-ppocr-v6-small";
pub const DISPLAY_NAME: &str = "PP-OCRv6 Small";
pub const MODEL_LICENSE: &str = "Apache-2.0";
const MODEL_DIRECTORY: &str = "ppocr-v6-small-1";
const MAX_DECOMPRESSED_IMAGE_BYTES: usize = 128 * 1024 * 1024;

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
    let _guard = model_access()
        .read()
        .map_err(|_| anyhow!("PDF OCR model lock is unavailable"))?;
    let engine = load_engine(paths)?;
    let document = Document::load_mem(bytes).context("opening PDF for OCR")?;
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
            let image = largest_page_image(&document, page_number)
                .with_context(|| format!("reading scanned PDF page {page_number}"))?;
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

fn largest_page_image(document: &Document, page_number: u32) -> Result<DynamicImage> {
    let pages = document.get_pages();
    let page_id = pages
        .get(&page_number)
        .copied()
        .with_context(|| format!("PDF page {page_number} does not exist"))?;
    let image = document
        .get_page_images(page_id)?
        .into_iter()
        .max_by_key(|image| image.width.saturating_mul(image.height))
        .with_context(|| format!("PDF page {page_number} has no embedded image to recognize"))?;
    let stream = document.get_object(image.id)?.as_stream()?;
    decode_pdf_image(
        stream,
        image.width,
        image.height,
        image.bits_per_component,
        image.color_space.as_deref(),
        image.filters.as_deref().unwrap_or_default(),
    )
}

fn decode_pdf_image(
    stream: &lopdf::Stream,
    width: i64,
    height: i64,
    bits: Option<i64>,
    color_space: Option<&str>,
    filters: &[String],
) -> Result<DynamicImage> {
    let width = u32::try_from(width).context("invalid PDF image width")?;
    let height = u32::try_from(height).context("invalid PDF image height")?;
    anyhow::ensure!(width > 0 && height > 0, "PDF image has no pixels");
    if filters.iter().any(|filter| filter == "DCTDecode") {
        return image::load_from_memory(&stream.content).context("decoding PDF JPEG image");
    }
    anyhow::ensure!(
        filters
            .iter()
            .all(|filter| matches!(filter.as_str(), "FlateDecode" | "RunLengthDecode")),
        "PDF image compression is not supported for local OCR"
    );
    anyhow::ensure!(bits.unwrap_or(8) == 8, "PDF OCR requires 8-bit page images");
    let raw = stream
        .decompressed_content_with_limit(MAX_DECOMPRESSED_IMAGE_BYTES)
        .context("decompressing PDF page image")?;
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .context("PDF image dimensions are too large")?;
    match (color_space.unwrap_or_default(), raw.len()) {
        ("DeviceGray", length) if length == pixels => GrayImage::from_raw(width, height, raw)
            .map(DynamicImage::ImageLuma8)
            .context("invalid grayscale PDF image"),
        ("DeviceRGB", length) if length == pixels * 3 => RgbImage::from_raw(width, height, raw)
            .map(DynamicImage::ImageRgb8)
            .context("invalid RGB PDF image"),
        ("DeviceCMYK", length) if length == pixels * 4 => {
            let mut rgb = Vec::with_capacity(pixels * 3);
            for pixel in raw.chunks_exact(4) {
                let [c, m, y, k] = [
                    pixel[0] as u16,
                    pixel[1] as u16,
                    pixel[2] as u16,
                    pixel[3] as u16,
                ];
                rgb.extend([
                    255u16.saturating_sub((c + k).min(255)) as u8,
                    255u16.saturating_sub((m + k).min(255)) as u8,
                    255u16.saturating_sub((y + k).min(255)) as u8,
                ]);
            }
            RgbImage::from_raw(width, height, rgb)
                .map(DynamicImage::ImageRgb8)
                .context("invalid CMYK PDF image")
        }
        (_, length) if length == pixels => GrayImage::from_raw(width, height, raw)
            .map(DynamicImage::ImageLuma8)
            .context("invalid grayscale PDF image"),
        (_, length) if length == pixels * 3 => RgbImage::from_raw(width, height, raw)
            .map(DynamicImage::ImageRgb8)
            .context("invalid RGB PDF image"),
        _ => bail!("PDF page image has an unsupported color layout"),
    }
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
    fn raw_grayscale_pdf_image_is_decoded() {
        let stream = lopdf::Stream::new(lopdf::Dictionary::new(), vec![0, 64, 128, 255]);
        let image = decode_pdf_image(&stream, 2, 2, Some(8), Some("DeviceGray"), &[]).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
    }

    #[test]
    #[ignore = "downloads about 31 MB of pinned PP-OCRv6 model files"]
    fn downloads_and_loads_pinned_model() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(directory.path());
        download(&paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert!(is_installed(&paths));
        let engine = load_engine(&paths).unwrap();
        let blank =
            DynamicImage::ImageRgb8(RgbImage::from_pixel(128, 64, image::Rgb([255, 255, 255])));
        assert!(recognize(&engine, &blank).unwrap().is_empty());
    }

    #[test]
    #[ignore = "downloads the model and reads GETNOTIC_PDF_OCR_FIXTURE"]
    fn recognizes_scanned_pdf_fixture() {
        let fixture = std::env::var_os("GETNOTIC_PDF_OCR_FIXTURE")
            .map(PathBuf::from)
            .expect("set GETNOTIC_PDF_OCR_FIXTURE to a scanned PDF");
        let directory = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(directory.path());
        download(&paths, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        let markdown = to_markdown(&std::fs::read(fixture).unwrap(), &paths).unwrap();
        assert!(
            markdown.to_ascii_lowercase().contains("getnotic pdf ocr"),
            "{markdown}"
        );
    }
}
