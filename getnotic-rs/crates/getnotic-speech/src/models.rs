//! Speech model catalog: transcription models plus voice activity detection
//! and speaker separation, pinned by URL, size and SHA-256.
//!
//! Most models are one `.tar.bz2` archive extracted into [`model_dir`]. Some
//! Hugging Face exports are pinned as several files and downloaded into the
//! same folder. The engine checks every file before [`finish_install`] writes
//! the install marker.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use getnotic_core::LibraryPaths;
use serde::{Deserialize, Serialize};

const MARKER: &str = ".getnotic-installed.json";

/// How a transcription model decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// Qwen3-ASR: conv front end + encoder + LLM decoder; takes a language and hotwords per span.
    Qwen3Asr,
    /// NeMo transducer (Parakeet TDT); token timestamps, automatic language.
    NemoTransducer,
    /// Streaming Nemotron 3.5 ASR transducer.
    NemotronStreaming,
    /// SenseVoice CTC; language fixed per recognizer.
    SenseVoice,
    /// Whisper encoder/decoder; language fixed per recognizer, 30 s windows.
    Whisper,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    CohereNano,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelKind {
    Transcription(Family),
    VoiceActivity,
    SpeakerSegmentation,
    SpeakerEmbedding,
}

/// One pinned download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadInfo {
    pub url: &'static str,
    /// Archive digest, or a manifest digest for a multi-file export.
    pub sha256: &'static str,
    pub size: u64,
    /// Top folder inside a `.tar.bz2`; `None` for a single file.
    pub archive_root: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeechModel {
    /// Stable id stored in settings (`transcriptionModel`) and used for the folder name.
    pub id: &'static str,
    pub display_name: &'static str,
    pub kind: ModelKind,
    /// ISO 639 codes the model transcribes (empty for support models).
    pub languages: &'static [&'static str],
    pub archive: DownloadInfo,
    /// Individually pinned files for models not published as one archive.
    pub downloads: &'static [DownloadPart],
    /// Files that must exist in the model folder once installed.
    pub files: &'static [&'static str],
    /// Short description for the model picker.
    pub summary: &'static str,
    pub license: &'static str,
    /// Uses the vocabulary prompt (names and terms) as decoding context.
    pub supports_prompt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadPart {
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub file: &'static str,
}

impl SpeechModel {
    pub fn family(&self) -> Option<Family> {
        match self.kind {
            ModelKind::Transcription(family) => Some(family),
            _ => None,
        }
    }

    pub fn is_transcription(&self) -> bool {
        self.family().is_some()
    }

    pub fn supports_language(&self, code: &str) -> bool {
        self.languages.contains(&code)
    }
}

/// Qwen3-ASR's languages (model card), as ISO codes.
const QWEN3_LANGUAGES: &[&str] = &[
    "zh", "en", "yue", "ar", "de", "fr", "es", "pt", "id", "it", "ko", "ru", "th", "vi", "ja",
    "tr", "hi", "ms", "nl", "sv", "da", "fi", "pl", "cs", "fil", "fa", "el", "hu", "mk", "ro",
];
const NEMOTRON_LANGUAGES: &[&str] = &[
    "en", "es", "fr", "it", "pt", "nl", "de", "tr", "ru", "ar", "hi", "ja", "ko", "vi", "uk", "pl",
    "sv", "cs", "nb", "no", "da", "bg", "fi", "hr", "sk", "zh", "hu", "ro", "et", "el", "lt", "lv",
    "mt", "sl", "he", "th",
];
const PARAKEET_V3_LANGUAGES: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];
const SENSE_VOICE_LANGUAGES: &[&str] = &["zh", "en", "ja", "ko", "yue"];
/// Whisper covers ~100 languages; these are the ones the language picker offers.
const WHISPER_LANGUAGES: &[&str] = &[
    "en", "de", "es", "fr", "it", "nl", "pt", "pl", "sv", "da", "no", "tr", "ru", "sr", "zh",
    "yue", "ja", "ko", "ar", "hi", "th", "vi",
];

const QWEN3_1_7B_DOWNLOADS: &[DownloadPart] = &[
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/conv_frontend.onnx",
        sha256: "fa894a4ba53da6a4238f2a6ca0b09362e505d39cecbd646051b033e2e8d7e2fb",
        size: 48_080_441,
        file: "conv_frontend.onnx",
    },
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/encoder.int8.onnx",
        sha256: "436fbd910a0c8914851e5ac1354e807be9f283d08a5da728adaa609731c41469",
        size: 314_222_162,
        file: "encoder.int8.onnx",
    },
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/decoder.int8.onnx",
        sha256: "c43c853fa6e97d08365cb8a5502b360b595cd43c00dc60e4d8ca7cc18cad460b",
        size: 2_037_458_645,
        file: "decoder.int8.onnx",
    },
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/tokenizer/vocab.json",
        sha256: "ca10d7e9fb3ed18575dd1e277a2579c16d108e32f27439684afa0e10b1440910",
        size: 2_776_833,
        file: "tokenizer/vocab.json",
    },
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/tokenizer/merges.txt",
        sha256: "8831e4f1a044471340f7c0a83d7bd71306a5b867e95fd870f74d0c5308a904d5",
        size: 1_671_853,
        file: "tokenizer/merges.txt",
    },
    DownloadPart {
        url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/tokenizer/tokenizer_config.json",
        sha256: "4942d005604266809309cabc9f4e9cb89ce855d59b14681fdc0e1cc62ea26c4c",
        size: 12_487,
        file: "tokenizer/tokenizer_config.json",
    },
];
// SHA-256 of the pinned `path:sha256:size` manifest for this multi-file export.
const QWEN3_1_7B_MANIFEST_SHA256: &str =
    "cc781f3b2801d0386354c1b88e1cf64037dfd9c194ca7b47996c07774674ff11";

pub const DEFAULT_TRANSCRIPTION_MODEL: &str = "qwen3-asr-0.6b";
pub const VAD_MODEL: &str = "silero-vad";
pub const SEGMENTATION_MODEL: &str = "pyannote-segmentation-3.0";
pub const EMBEDDING_MODEL: &str = "speaker-titanet-small";

static MODELS: &[SpeechModel] = &[
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    SpeechModel {
        id: "cohere-transcribe-2.0-nano",
        display_name: "Cohere Transcribe 2 Nano",
        kind: ModelKind::Transcription(Family::CohereNano),
        languages: &[
            "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
        ],
        archive: DownloadInfo {
            url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q4_K_M.gguf",
            sha256: "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81",
            size: 334_728_224,
            archive_root: None,
        },
        downloads: &[],
        files: &["cohere-transcribe-2.0-nano-Q4_K_M.gguf"],
        summary: "14 languages including Mandarin and English. Supports chunked live transcription.",
        license: "Apache-2.0",
        supports_prompt: false,
    },
    SpeechModel {
        id: DEFAULT_TRANSCRIPTION_MODEL,
        display_name: "Qwen3-ASR 0.6B",
        kind: ModelKind::Transcription(Family::Qwen3Asr),
        languages: QWEN3_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2",
            sha256: "393f8a14e2f5fb96746aaab342997a40641001fbd5bf9592a080a8329178ee96",
            size: 878_702_423,
            archive_root: Some("sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25"),
        },
        downloads: &[],
        files: &[
            "conv_frontend.onnx",
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "tokenizer/vocab.json",
            "tokenizer/merges.txt",
            "tokenizer/tokenizer_config.json",
        ],
        summary: "30 languages and 22 Chinese dialects. Uses meeting names and terms as hints.",
        license: "Apache-2.0",
        supports_prompt: true,
    },
    SpeechModel {
        id: "qwen3-asr-1.7b",
        display_name: "Qwen3-ASR 1.7B",
        kind: ModelKind::Transcription(Family::Qwen3Asr),
        languages: QWEN3_LANGUAGES,
        archive: DownloadInfo {
            url: "https://huggingface.co/ilmina/qwen3-asr-1.7b-sherpa-onnx/resolve/66fb5ea2d4d1682ff8a663bf7e788913604996a0/conv_frontend.onnx",
            sha256: QWEN3_1_7B_MANIFEST_SHA256,
            size: 2_404_222_421,
            archive_root: None,
        },
        downloads: QWEN3_1_7B_DOWNLOADS,
        files: &[
            "conv_frontend.onnx",
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "tokenizer/vocab.json",
            "tokenizer/merges.txt",
            "tokenizer/tokenizer_config.json",
        ],
        summary: "Community sherpa-onnx export with higher capacity. About 2.4 GB; uses substantially more memory.",
        license: "Apache-2.0",
        supports_prompt: true,
    },
    SpeechModel {
        id: "nemotron-3.5-asr-0.6b",
        display_name: "NVIDIA Nemotron 3.5 ASR 0.6B",
        kind: ModelKind::Transcription(Family::NemotronStreaming),
        languages: NEMOTRON_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11.tar.bz2",
            sha256: "c6bf5e0df765f9d5b43bc9e0536d4b4b3e7d40bdf5ecf13e45f134c51c05ae3a",
            size: 475_271_763,
            archive_root: Some("sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11"),
        },
        downloads: &[],
        files: &[
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ],
        summary: "Streaming multilingual transcription, optimized for 560 ms chunks.",
        license: "OpenMDW-1.1",
        supports_prompt: false,
    },
    SpeechModel {
        id: "parakeet-v3",
        display_name: "Parakeet TDT 0.6B v3",
        kind: ModelKind::Transcription(Family::NemoTransducer),
        languages: PARAKEET_V3_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2",
            sha256: "5793d0fd397c5778d2cf2126994d58e9d56b1be7c04d13c7a15bb1b4eafb16bf",
            size: 487_170_055,
            archive_root: Some("sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"),
        },
        downloads: &[],
        files: &[
            "encoder.int8.onnx",
            "decoder.int8.onnx",
            "joiner.int8.onnx",
            "tokens.txt",
        ],
        summary: "Fast, with word timings. 25 European languages, detected automatically.",
        license: "CC-BY-4.0",
        supports_prompt: false,
    },
    SpeechModel {
        id: "sense-voice",
        display_name: "SenseVoice (zh/ja/ko/yue/en)",
        kind: ModelKind::Transcription(Family::SenseVoice),
        languages: SENSE_VOICE_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2",
            sha256: "7305f7905bfcf77fa0b39388a313f3da35c68d971661a65475b56fb2162c8e63",
            size: 165_783_878,
            archive_root: Some("sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09"),
        },
        downloads: &[],
        files: &["model.int8.onnx", "tokens.txt"],
        summary: "Chinese, Japanese, Korean, Cantonese and English. Very fast.",
        license: "FunASR Model License",
        supports_prompt: false,
    },
    SpeechModel {
        id: "whisper-large-v3-turbo",
        display_name: "Whisper large-v3 turbo",
        kind: ModelKind::Transcription(Family::Whisper),
        languages: WHISPER_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-whisper-turbo.tar.bz2",
            sha256: WHISPER_TURBO_SHA256,
            size: 563_790_207,
            archive_root: Some("sherpa-onnx-whisper-turbo"),
        },
        downloads: &[],
        files: &[
            "turbo-encoder.int8.onnx",
            "turbo-decoder.int8.onnx",
            "turbo-tokens.txt",
        ],
        summary: "About 100 languages. Slower on most computers.",
        license: "MIT",
        supports_prompt: false,
    },
    SpeechModel {
        id: "whisper-large-v3",
        display_name: "Whisper large-v3",
        kind: ModelKind::Transcription(Family::Whisper),
        languages: WHISPER_LANGUAGES,
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-whisper-large-v3.tar.bz2",
            sha256: WHISPER_LARGE_V3_SHA256,
            size: 1_068_482_488,
            archive_root: Some("sherpa-onnx-whisper-large-v3"),
        },
        downloads: &[],
        files: &[
            "large-v3-encoder.int8.onnx",
            "large-v3-decoder.int8.onnx",
            "large-v3-tokens.txt",
        ],
        summary: "Higher-accuracy multilingual transcription. Uses substantially more memory.",
        license: "MIT",
        supports_prompt: false,
    },
    SpeechModel {
        id: VAD_MODEL,
        display_name: "Silero VAD",
        kind: ModelKind::VoiceActivity,
        languages: &[],
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx",
            sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
            size: 643_854,
            archive_root: None,
        },
        downloads: &[],
        files: &["silero_vad.onnx"],
        summary: "Finds speech in recordings.",
        license: "MIT",
        supports_prompt: false,
    },
    SpeechModel {
        id: SEGMENTATION_MODEL,
        display_name: "Pyannote segmentation 3.0",
        kind: ModelKind::SpeakerSegmentation,
        languages: &[],
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2",
            sha256: "24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488",
            size: 6_958_444,
            archive_root: Some("sherpa-onnx-pyannote-segmentation-3-0"),
        },
        downloads: &[],
        files: &["model.onnx"],
        summary: "Finds where each voice speaks.",
        license: "MIT",
        supports_prompt: false,
    },
    SpeechModel {
        id: EMBEDDING_MODEL,
        display_name: "NeMo TitaNet small",
        kind: ModelKind::SpeakerEmbedding,
        languages: &[],
        archive: DownloadInfo {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/nemo_en_titanet_small.onnx",
            sha256: "ad4a1802485d8b34c722d2a9d04249662f2ece5d28a7a039063ca22f515a789e",
            size: 40_257_283,
            archive_root: None,
        },
        downloads: &[],
        files: &["nemo_en_titanet_small.onnx"],
        summary: "Tells voices apart.",
        // NVIDIA's NGC card for titanet_small (the model sherpa-onnx
        // converted) puts it under the NeMo toolkit's license.
        license: "Apache-2.0",
        supports_prompt: false,
    },
];

/// Pinned after downloading the release asset (GitHub publishes no digest for it).
const WHISPER_TURBO_SHA256: &str =
    "b11acbbcd660b44a8e0df33724feb5aaa709cf65668f2823d59f656312544f22";
const WHISPER_LARGE_V3_SHA256: &str =
    "2d0e134b3b5fc4a0533baf24a0c9d473b629aa47f030af0a165a05f461df7a03";

/// Every speech model: transcription models first, then VAD and speaker separation.
pub fn all() -> &'static [SpeechModel] {
    MODELS
}

const SUPPORT_START: usize = MODELS.len() - 3;

pub fn transcription_models() -> &'static [SpeechModel] {
    &MODELS[..SUPPORT_START]
}

pub fn supporting_models() -> &'static [SpeechModel] {
    &MODELS[SUPPORT_START..]
}

pub fn vad_model() -> &'static SpeechModel {
    &MODELS[SUPPORT_START]
}

/// Segmentation and speaker-embedding models used for "Separate speakers".
pub fn diarization_models() -> &'static [SpeechModel] {
    &MODELS[SUPPORT_START + 1..]
}

pub fn find(id: &str) -> Option<&'static SpeechModel> {
    MODELS.iter().find(|m| m.id == id)
}

/// Models a transcription needs besides the transcription model itself.
pub fn supporting_ids(diarize: bool) -> Vec<String> {
    supporting_models()
        .iter()
        .filter(|model| diarize || model.kind == ModelKind::VoiceActivity)
        .map(|model| model.id.to_string())
        .collect()
}

/// `<root>/models/speech/<id>/`.
pub fn model_dir(paths: &LibraryPaths, model: &SpeechModel) -> PathBuf {
    paths.models_dir().join("speech").join(model.id)
}

/// Absolute path of one of the model's files.
pub fn model_file(paths: &LibraryPaths, model: &SpeechModel, file: &str) -> PathBuf {
    let mut path = model_dir(paths, model);
    for part in file.split('/') {
        path.push(part);
    }
    path
}

pub fn is_archive(model: &SpeechModel) -> bool {
    model.downloads.is_empty() && model.archive.archive_root.is_some()
}

pub fn download_parts(model: &SpeechModel) -> &'static [DownloadPart] {
    model.downloads
}

/// The primary download metadata, kept for the catalog/example output.
/// Multi-file models use [`download_parts`] in the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelDownload {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// A `.tar.bz2` to extract into [`model_dir`] (otherwise the file is the model).
    pub archive: bool,
}

pub fn download_info(model: &SpeechModel) -> ModelDownload {
    ModelDownload {
        url: model.archive.url.to_string(),
        sha256: model.archive.sha256.to_string(),
        size: model.archive.size,
        archive: is_archive(model),
    }
}

/// Where the download goes: archives into `<root>/models/speech/.downloads/`,
/// single files straight to their final path inside [`model_dir`].
pub fn download_dest(paths: &LibraryPaths, model: &SpeechModel) -> PathBuf {
    let name = model.archive.url.rsplit('/').next().unwrap_or(model.id);
    if is_archive(model) {
        paths
            .models_dir()
            .join("speech")
            .join(".downloads")
            .join(name)
    } else {
        model_file(paths, model, model.files.first().copied().unwrap_or(name))
    }
}

pub fn download_part_dest(
    paths: &LibraryPaths,
    model: &SpeechModel,
    part: &DownloadPart,
) -> PathBuf {
    model_file(paths, model, part.file)
}

/// Imports a pinned speech-model archive/direct file, or all files of a
/// pinned multi-file export, into the downloader's verified staging paths.
/// The normal model installer then performs extraction and final validation.
pub fn import_local(paths: &LibraryPaths, sources: &[PathBuf]) -> Result<&'static SpeechModel> {
    import_from_catalog(paths, sources, MODELS)
}

fn import_from_catalog<'a>(
    paths: &LibraryPaths,
    sources: &[PathBuf],
    catalog: &'a [SpeechModel],
) -> Result<&'a SpeechModel> {
    anyhow::ensure!(!sources.is_empty(), "Select model files to import.");
    let verified = sources
        .iter()
        .map(|path| {
            let size = std::fs::metadata(path)?.len();
            anyhow::ensure!(
                catalog.iter().any(|model| {
                    (model.downloads.is_empty() && model.archive.size == size)
                        || model.downloads.iter().any(|part| part.size == size)
                }),
                "A selected file size does not match a catalog speech model."
            );
            let digest = sha256_file(path)?;
            Ok((path.clone(), size, digest))
        })
        .collect::<Result<Vec<_>>>()?;

    if verified.len() == 1 {
        let (source, size, digest) = &verified[0];
        if let Some(model) = catalog.iter().find(|model| {
            model.downloads.is_empty()
                && model.archive.size == *size
                && model.archive.sha256.eq_ignore_ascii_case(digest)
        }) {
            install_verified_source(source, &download_dest(paths, model), *size, digest)?;
            return Ok(model);
        }
    }

    let mut matched_model: Option<&'a SpeechModel> = None;
    let mut matched_parts = std::collections::HashSet::new();
    let mut installs = Vec::new();
    for (source, size, digest) in &verified {
        let mut matches = Vec::new();
        for model in catalog {
            for part in model.downloads {
                if part.size == *size && part.sha256.eq_ignore_ascii_case(digest) {
                    matches.push((model, part));
                }
            }
        }
        anyhow::ensure!(
            matches.len() == 1,
            "A selected file is not a unique pinned model part."
        );
        let (model, part) = matches[0];
        if let Some(current) = matched_model {
            anyhow::ensure!(
                current.id == model.id,
                "Select files for one model at a time."
            );
        } else {
            matched_model = Some(model);
        }
        anyhow::ensure!(
            matched_parts.insert(part.file),
            "A model file was selected more than once."
        );
        installs.push((
            source.clone(),
            download_part_dest(paths, model, part),
            *size,
            digest.clone(),
        ));
    }
    let model = matched_model
        .ok_or_else(|| anyhow::anyhow!("No supported model matched the selected files."))?;
    anyhow::ensure!(
        matched_parts.len() == model.downloads.len(),
        "Select every file listed for this multi-file model."
    );
    for (source, destination, size, digest) in installs {
        install_verified_source(&source, &destination, size, &digest)?;
    }
    Ok(model)
}

fn install_verified_source(
    source: &Path,
    destination: &Path,
    size: u64,
    digest: &str,
) -> Result<()> {
    anyhow::ensure!(
        std::fs::metadata(source)?.len() == size,
        "The selected model file changed."
    );
    anyhow::ensure!(
        sha256_file(source)?.eq_ignore_ascii_case(digest),
        "The selected model file failed its SHA-256 check."
    );
    if destination.exists() {
        let installed = std::fs::metadata(destination).is_ok_and(|meta| meta.len() == size)
            && sha256_file(destination).is_ok_and(|current| current.eq_ignore_ascii_case(digest));
        anyhow::ensure!(
            installed,
            "A different file already exists at this model path."
        );
        write_sidecar(destination, digest)?;
        return Ok(());
    }
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Model download path has no parent."))?;
    std::fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(source)?, &mut staged)?;
    staged.as_file().sync_all()?;
    anyhow::ensure!(
        sha256_file(staged.path())?.eq_ignore_ascii_case(digest),
        "The selected model file changed while importing."
    );
    staged
        .persist_noclobber(destination)
        .map_err(|error| error.error)?;
    if let Err(error) = write_sidecar(destination, digest) {
        let _ = std::fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}

fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex::encode(hasher.finalize()))
}

fn write_sidecar(path: &Path, digest: &str) -> Result<()> {
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(".sha256");
    getnotic_core::library::write_atomic(
        &PathBuf::from(sidecar),
        digest.to_ascii_lowercase().as_bytes(),
    )?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Marker {
    id: String,
    sha256: String,
}

/// Whether every file is present and the install marker matches the pinned download.
pub fn is_installed(paths: &LibraryPaths, model: &SpeechModel) -> bool {
    let dir = model_dir(paths, model);
    let marker = std::fs::read(dir.join(MARKER))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Marker>(&bytes).ok());
    marker.is_some_and(|m| m.id == model.id && m.sha256 == model.archive.sha256)
        && files_present(paths, model)
}

fn files_present(paths: &LibraryPaths, model: &SpeechModel) -> bool {
    model.files.iter().all(|file| {
        std::fs::metadata(model_file(paths, model, file)).is_ok_and(|m| m.is_file() && m.len() > 0)
    })
}

/// Finishes an install after the engine downloaded (and, for archives,
/// extracted) the model into [`model_dir`]: moves the archive's top folder
/// up, drops sample audio shipped with it, checks every file and writes the
/// marker [`is_installed`] looks for.
pub fn finish_install(paths: &LibraryPaths, model: &SpeechModel) -> Result<()> {
    let dir = model_dir(paths, model);
    std::fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    if let Some(root) = model
        .archive
        .archive_root
        .filter(|_| model.downloads.is_empty())
    {
        let nested = dir.join(root);
        if nested.is_dir() {
            flatten(&nested, &dir)?;
        }
    }
    let samples = dir.join("test_wavs");
    if samples.is_dir() {
        let _ = std::fs::remove_dir_all(&samples);
    }
    let missing: Vec<&str> = model
        .files
        .iter()
        .copied()
        .filter(|file| {
            !std::fs::metadata(model_file(paths, model, file))
                .is_ok_and(|m| m.is_file() && m.len() > 0)
        })
        .collect();
    if !missing.is_empty() {
        bail!(
            "{} is incomplete: missing {}",
            model.display_name,
            missing.join(", ")
        );
    }
    let marker = Marker {
        id: model.id.to_string(),
        sha256: model.archive.sha256.to_string(),
    };
    std::fs::write(dir.join(MARKER), serde_json::to_vec_pretty(&marker)?)
        .context("could not write the install marker")?;
    Ok(())
}

fn flatten(nested: &Path, dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(nested)? {
        let entry = entry?;
        let target = dir.join(entry.file_name());
        if target.is_dir() {
            std::fs::remove_dir_all(&target)?;
        } else if target.exists() {
            std::fs::remove_file(&target)?;
        }
        std::fs::rename(entry.path(), &target).with_context(|| {
            format!(
                "could not move {} into {}",
                entry.path().display(),
                dir.display()
            )
        })?;
    }
    std::fs::remove_dir(nested)?;
    Ok(())
}

/// Removes an installed model.
pub fn uninstall(paths: &LibraryPaths, model: &SpeechModel) -> Result<()> {
    let dir = model_dir(paths, model);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)
            .with_context(|| format!("could not delete {}", dir.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn cohere_nano_is_a_downloadable_transcription_model() {
        let model = transcription_models()
            .iter()
            .find(|model| model.id == "cohere-transcribe-2.0-nano")
            .expect("Cohere Nano must appear in the transcription catalog");
        assert_eq!(model.family(), Some(Family::CohereNano));
        assert!(model.supports_language("zh") && model.supports_language("en"));
        assert_eq!(download_info(model).size, 334_728_224);
        assert!(!is_archive(model));
    }

    const RELEASES: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
    const FIXTURE_PARTS: [DownloadPart; 2] = [
        DownloadPart {
            url: "https://models.example/encoder.onnx",
            sha256: "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed",
            size: 3,
            file: "encoder.onnx",
        },
        DownloadPart {
            url: "https://models.example/decoder.onnx",
            sha256: "3fc4ccfe745870e2c0d99f71f30ff0656c8dedd41cc1d7d3d376b0dbe685e2f3",
            size: 3,
            file: "decoder.onnx",
        },
    ];
    const FIXTURE_FILES: [&str; 2] = ["encoder.onnx", "decoder.onnx"];
    const FIXTURE_MODEL: SpeechModel = SpeechModel {
        id: "fixture-multifile",
        display_name: "Fixture multi-file model",
        kind: ModelKind::VoiceActivity,
        languages: &[],
        archive: DownloadInfo {
            url: "https://models.example/encoder.onnx",
            sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            size: 6,
            archive_root: None,
        },
        downloads: &FIXTURE_PARTS,
        files: &FIXTURE_FILES,
        summary: "Test fixture.",
        license: "MIT",
        supports_prompt: false,
    };
    const FIXTURE_CATALOG: &[SpeechModel] = &[FIXTURE_MODEL];

    #[test]
    fn catalog_is_consistent() {
        let mut ids = std::collections::HashSet::new();
        for model in all() {
            assert!(ids.insert(model.id), "duplicate id {}", model.id);
            if model.downloads.is_empty() {
                assert!(
                    model.archive.url.starts_with(RELEASES)
                        || (!is_archive(model)
                            && model.archive.url.starts_with("https://huggingface.co/")),
                    "{}",
                    model.id
                );
            } else {
                assert_eq!(
                    model.downloads.iter().map(|part| part.size).sum::<u64>(),
                    model.archive.size
                );
                assert_eq!(model.archive.url, model.downloads[0].url);
                for part in model.downloads {
                    assert!(part.url.starts_with("https://huggingface.co/"));
                    assert_eq!(part.sha256.len(), 64);
                    assert_eq!(
                        part.url.rsplit('/').next(),
                        Some(part.file.rsplit('/').next().unwrap())
                    );
                }
            }
            assert_eq!(model.archive.sha256.len(), 64, "{}", model.id);
            assert!(model.archive.size > 0);
            assert!(!model.files.is_empty());
            if let Some(root) = model
                .archive
                .archive_root
                .filter(|_| model.downloads.is_empty())
            {
                assert!(
                    model.archive.url.ends_with(&format!("/{root}.tar.bz2")),
                    "{}",
                    model.id
                );
            } else if model.downloads.is_empty() {
                assert!(model.archive.url.ends_with(model.files[0]), "{}", model.id);
            }
        }
        assert!(
            transcription_models()
                .iter()
                .all(SpeechModel::is_transcription)
        );
        assert_eq!(vad_model().kind, ModelKind::VoiceActivity);
        assert_eq!(
            find(DEFAULT_TRANSCRIPTION_MODEL).unwrap().display_name,
            "Qwen3-ASR 0.6B"
        );
        assert_eq!(
            find("nemotron-3.5-asr-0.6b").unwrap().archive.size,
            475_271_763
        );
        assert_eq!(
            find("nemotron-3.5-asr-0.6b").unwrap().family(),
            Some(Family::NemotronStreaming)
        );
        assert_eq!(
            find("whisper-large-v3").unwrap().archive.size,
            1_068_482_488
        );
        assert_eq!(download_parts(find("qwen3-asr-1.7b").unwrap()).len(), 6);
        assert_eq!(
            download_parts(find("qwen3-asr-1.7b").unwrap())
                .iter()
                .map(|part| part.size)
                .sum::<u64>(),
            2_404_222_421
        );
        assert_eq!(supporting_ids(false), vec!["silero-vad"]);
        assert_eq!(supporting_ids(true).len(), 3);
    }

    #[test]
    fn verified_speech_file_import_is_atomic_and_rejects_wrong_digest() {
        use sha2::{Digest as _, Sha256};

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("model.onnx");
        let destination = dir.path().join("models/model.onnx");
        let bytes = b"fixed speech model bytes";
        std::fs::write(&source, bytes).unwrap();
        let digest = hex::encode(Sha256::digest(bytes));

        install_verified_source(&source, &destination, bytes.len() as u64, &digest).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), bytes);
        assert_eq!(
            std::fs::read_to_string(format!("{}.sha256", destination.display()))
                .ok()
                .as_deref(),
            Some(digest.as_str())
        );

        let wrong = dir.path().join("wrong.onnx");
        std::fs::write(&wrong, b"different bytes").unwrap();
        assert!(
            install_verified_source(
                &wrong,
                &dir.path().join("bad.onnx"),
                bytes.len() as u64,
                &digest
            )
            .is_err()
        );
        assert!(!dir.path().join("bad.onnx").exists());
    }

    #[test]
    fn local_import_matches_a_pinned_direct_model_file() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path().join("library"));
        let source = dir.path().join("offline.onnx");
        std::fs::write(&source, b"fixed speech model bytes").unwrap();
        let direct = SpeechModel {
            id: "fixture-direct",
            display_name: "Fixture direct model",
            kind: ModelKind::VoiceActivity,
            languages: &[],
            archive: DownloadInfo {
                url: "https://models.example/fixture.onnx",
                sha256: "9baef3b6a96f6bc9b462ed67f139563a6c7c38e2f2197489b0f41f44e6c57ec1",
                size: 24,
                archive_root: None,
            },
            downloads: &[],
            files: &["fixture.onnx"],
            summary: "Test fixture.",
            license: "MIT",
            supports_prompt: false,
        };
        let catalog = [direct];
        let imported = import_from_catalog(&paths, &[source.clone()], &catalog).unwrap();
        assert_eq!(imported.id, direct.id);
        assert_eq!(
            std::fs::read(model_file(&paths, imported, "fixture.onnx")).unwrap(),
            b"fixed speech model bytes"
        );
        assert_eq!(std::fs::read(source).unwrap(), b"fixed speech model bytes");
    }

    #[test]
    fn local_import_requires_every_pinned_part_from_the_same_model() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path().join("library"));
        let encoder = dir.path().join("offline-encoder.bin");
        let decoder = dir.path().join("offline-decoder.bin");
        std::fs::write(&encoder, b"one").unwrap();
        std::fs::write(&decoder, b"two").unwrap();

        assert!(
            import_from_catalog(&paths, std::slice::from_ref(&encoder), FIXTURE_CATALOG).is_err()
        );
        let imported =
            import_from_catalog(&paths, &[encoder.clone(), decoder.clone()], FIXTURE_CATALOG)
                .unwrap();
        assert_eq!(imported.id, FIXTURE_MODEL.id);
        assert!(download_part_dest(&paths, imported, &FIXTURE_PARTS[0]).is_file());
        assert!(download_part_dest(&paths, imported, &FIXTURE_PARTS[1]).is_file());
        assert!(import_from_catalog(&paths, &[encoder, decoder], FIXTURE_CATALOG).is_ok());
    }

    #[test]
    fn install_flattens_archives_and_writes_a_marker() {
        let root = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(root.path());
        let model = find("sense-voice").unwrap();
        assert!(download_dest(&paths, model).ends_with("models/speech/.downloads/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2"));
        let nested = model_dir(&paths, model).join(model.archive.archive_root.unwrap());
        std::fs::create_dir_all(nested.join("test_wavs")).unwrap();
        std::fs::write(nested.join("model.int8.onnx"), b"onnx").unwrap();
        assert!(
            finish_install(&paths, model).is_err(),
            "tokens.txt is missing"
        );
        // The failed attempt already moved the files up; complete the folder.
        std::fs::write(model_dir(&paths, model).join("tokens.txt"), b"a 0").unwrap();
        finish_install(&paths, model).unwrap();
        assert!(is_installed(&paths, model));
        assert!(!model_dir(&paths, model).join("test_wavs").exists());

        let vad = vad_model();
        let dest = download_dest(&paths, vad);
        assert_eq!(dest, model_dir(&paths, vad).join("silero_vad.onnx"));
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, b"vad").unwrap();
        assert!(!is_installed(&paths, vad));
        finish_install(&paths, vad).unwrap();
        assert!(is_installed(&paths, vad));
        uninstall(&paths, vad).unwrap();
        assert!(!is_installed(&paths, vad));
    }
}
