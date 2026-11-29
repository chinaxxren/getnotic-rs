//! The GGUF models GetNotic can download (`Engines/ModelCatalog.swift`,
//! `Services/EmbeddingIndex.swift`). Files, revisions, sizes and SHA-256
//! digests are the macOS pins, so a library moved between platforms reuses
//! its `models/` folder.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use getnotic_core::LibraryPaths;

use crate::download::{self, DownloadSpec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelKind {
    /// Chat/completion models for Think.
    Text,
    /// Dedicated machine translation; not offered for summaries.
    Translation,
    /// The embedder for "Search by meaning".
    Embedding,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModelEntry {
    pub id: &'static str,
    pub display_name: &'static str,
    /// Hugging Face `owner/repo`.
    pub repo: &'static str,
    /// Immutable 40-hex commit the file is pinned to.
    pub revision: &'static str,
    pub file: &'static str,
    pub quant: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
    pub blurb: &'static str,
    pub kind: ModelKind,
    /// Offered for Think (summaries and digests).
    pub think: bool,
    pub license: Option<&'static str>,
    /// Sampling the vendor requires, merged last into built-in chat requests
    /// (`MainLLMRuntimePolicy.requestOverrides`).
    pub request_overrides: &'static [(&'static str, f64)],
    /// The model has no thinking-budget control on llama-server.
    pub no_reasoning_control: bool,
}

impl ModelEntry {
    pub fn url(&self) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, self.file
        )
    }

    /// Decimal gigabytes, as the pickers show them.
    pub fn size_gb(&self) -> f64 {
        self.size_bytes as f64 / 1e9
    }

    pub fn download_spec(&self, paths: &LibraryPaths) -> DownloadSpec {
        DownloadSpec {
            url: self.url(),
            sha256: self.sha256.to_string(),
            size: self.size_bytes,
            dest: model_path(paths, self),
        }
    }
}

pub const COMPACT_FALLBACK_ID: &str = "qwen3.5-0.8b";
pub const DEFAULT_THINK_ID: &str = "qwen3.5-4b";
pub const DEFAULT_TRANSLATION_ID: &str = "hy-mt2-1.8b-q4";
pub const RECOMMENDED_SUMMARIZATION_ID: &str = "qwen3.6-35b-a3b";
pub const EMBEDDING_ID: &str = "embeddinggemma-2-q8";
/// Alias the engine uses.
pub const EMBEDDING_MODEL_ID: &str = EMBEDDING_ID;
/// Persisted with every vector (`EmbeddingIndex.indexVersion`); vectors made
/// under another value are stale.
pub const EMBEDDING_INDEX_VERSION: &str = "embeddinggemma-2-q8-mean-768-v1";
pub const EMBEDDING_DIMENSIONS: usize = 768;

#[allow(clippy::too_many_arguments)] // a table row constructor
const fn text(
    id: &'static str,
    display_name: &'static str,
    repo: &'static str,
    revision: &'static str,
    file: &'static str,
    quant: &'static str,
    size_bytes: u64,
    sha256: &'static str,
    blurb: &'static str,
    think: bool,
) -> ModelEntry {
    ModelEntry {
        id,
        display_name,
        repo,
        revision,
        file,
        quant,
        size_bytes,
        sha256,
        blurb,
        kind: ModelKind::Text,
        think,
        license: None,
        request_overrides: &[],
        no_reasoning_control: false,
    }
}

static CATALOG: [ModelEntry; 15] = [
    ModelEntry {
        kind: ModelKind::Translation,
        license: Some("Apache-2.0"),
        no_reasoning_control: true,
        request_overrides: &[("top_p", 0.6), ("top_k", 20.0), ("repeat_penalty", 1.05)],
        ..text(
            DEFAULT_TRANSLATION_ID,
            "Hy-MT2 1.8B",
            "tencent/Hy-MT2-1.8B-GGUF",
            "a0c709d9fac510f2c807aa3af52872340dc37a4a",
            "Hy-MT2-1.8B-Q4_K_M.gguf",
            "Q4_K_M",
            1_133_080_448,
            "dc5f44fcf1fa496ee7ad725982c0c8c553a4de00259b53af84c4b89fb0c06699",
            "Dedicated multilingual translation model.",
            false,
        )
    },
    text(
        COMPACT_FALLBACK_ID,
        "Qwen3.5 0.8B",
        "unsloth/Qwen3.5-0.8B-GGUF",
        "6ab461498e2023f6e3c1baea90a8f0fe38ab64d0",
        "Qwen3.5-0.8B-Q4_K_M.gguf",
        "Q4_K_M",
        532_517_120,
        "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517",
        "Tiny downloadable fallback for short meetings.",
        true,
    ),
    ModelEntry {
        license: Some("LFM Open License v1.0"),
        ..text(
            "lfm2.5-1.2b-instruct",
            "LFM2.5 1.2B Instruct",
            "unsloth/LFM2.5-1.2B-Instruct-GGUF",
            "bf1ebe055f24ddd24f3622d933a63b42606773f3",
            "LFM2.5-1.2B-Instruct-Q4_K_M.gguf",
            "Q4_K_M",
            730_895_584,
            "856aeee6d85ac684b1db8dee48795b44fc06731ecda03aee36ece682413a9b9a",
            "Lightweight, English-first alternative. Under 1 GB.",
            true,
        )
    },
    ModelEntry {
        license: Some("Apache 2.0"),
        ..text(
            "gemma4-e2b-base-q6",
            "Gemma 4 E2B Base",
            "mradermacher/gemma-4-E2B-i1-GGUF",
            "a9bf638e53783fc93778f357cc5c672eab5393b1",
            "gemma-4-E2B.i1-Q6_K.gguf",
            "i1-Q6_K",
            3_845_328_608,
            "20f49b221691c71d955e1d5a840b6e26329db4a5e1626f702fa4226e80a9c629",
            "Default model for higher-quality summaries. 16 GB+ RAM.",
            false,
        )
    },
    text(
        "qwen3.5-2b",
        "Qwen3.5 2B",
        "unsloth/Qwen3.5-2B-GGUF",
        "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        "Qwen3.5-2B-Q4_K_M.gguf",
        "Q4_K_M",
        1_280_835_840,
        "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        "Lightweight multilingual option. Any PC.",
        true,
    ),
    text(
        DEFAULT_THINK_ID,
        "Qwen3.5 4B",
        "unsloth/Qwen3.5-4B-GGUF",
        "e87f176479d0855a907a41277aca2f8ee7a09523",
        "Qwen3.5-4B-Q4_K_M.gguf",
        "Q4_K_M",
        2_740_937_888,
        "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        "Default Think model with balanced local summaries and long context. 16 GB RAM.",
        true,
    ),
    ModelEntry {
        request_overrides: &[
            ("temperature", 0.1),
            ("top_k", 50.0),
            ("repeat_penalty", 1.1),
        ],
        ..text(
            "lfm2.5-2.6b",
            "LFM2.5 2.6B Reasoning",
            "LiquidAI/LFM2.5-2.6B-GGUF",
            "b22e29ebf6249a8c9fcdda36914743e9980595c4",
            "LFM2.5-2.6B-Q4_K_M.gguf",
            "Q4_K_M",
            1_674_454_848,
            "79fdf00351b46cf26f020aead28d01889886be87c55fa0eb907e6f9b00bfee14",
            "Experimental compact reasoning model for summaries and extraction. 16 GB RAM.",
            true,
        )
    },
    text(
        "granite-4.1-3b",
        "Granite 4.1 3B (Experimental)",
        "ibm-granite/granite-4.1-3b-GGUF",
        "ab4701481089b58a082ef63cc1cee738887293ff",
        "granite-4.1-3b-Q4_K_M.gguf",
        "Q4_K_M",
        2_099_501_664,
        "662b0626cd58f443baea23559b469df6576a81d349649c59413b36a9fb32eb29",
        "Experimental 3B Think model for summaries, extraction, and JSON. 16 GB RAM.",
        true,
    ),
    ModelEntry {
        request_overrides: &[("temperature", 0.05)],
        no_reasoning_control: true,
        ..text(
            "ministral-3-3b-instruct-2512",
            "Ministral 3 3B Instruct (Experimental)",
            "mistralai/Ministral-3-3B-Instruct-2512-GGUF",
            "eb599d408350ea2bb60452cb86be7c7b2fc28227",
            "Ministral-3-3B-Instruct-2512-Q4_K_M.gguf",
            "Q4_K_M",
            2_147_023_008,
            "9ed150d4367e68df0ac8e1540f6ddc65b42d0ee26378329d1ecbca60f93fc5f8",
            "Experimental 3B Think model with native JSON and long context. 16 GB RAM.",
            true,
        )
    },
    text(
        "gemma4-e4b-q5-xl",
        "Gemma 4 · E4B",
        "unsloth/gemma-4-E4B-it-GGUF",
        "0720adb23527c2cd5ea01d1db067cd960327fdac",
        "gemma-4-E4B-it-UD-Q5_K_XL.gguf",
        "UD-Q5_K_XL",
        6_656_152_736,
        "5fb55145c335edd0c2e0cdd7505ed1557cd346787449479be65094c6f5b016c6",
        "Higher-capacity option (Q5 XL quant). 16 GB+ RAM.",
        true,
    ),
    text(
        "lfm2.5-8b-a1b",
        "LFM2.5 8B (MoE)",
        "LiquidAI/LFM2.5-8B-A1B-GGUF",
        "dfd5fdcad7a1c0d31473fb4ca443b8befbacddf0",
        "LFM2.5-8B-A1B-Q4_K_M.gguf",
        "Q4_K_M",
        5_155_564_768,
        "4923ec14f06b968b74d663e5949867d2d9c3bf13a20b8be1a9f9af39989b2bb0",
        "Fast meeting summaries; ~1B active. 16 GB RAM.",
        true,
    ),
    text(
        RECOMMENDED_SUMMARIZATION_ID,
        "Qwen 3.6 · 35B-A3B",
        "unsloth/Qwen3.6-35B-A3B-GGUF",
        "a483e9e6cbd595906af30beda3187c2663a1118c",
        "Qwen3.6-35B-A3B-UD-IQ4_XS.gguf",
        "UD-IQ4_XS",
        17_730_509_792,
        "649d7508507b84638732c4f52c24c8b15843c6dca2f3ff793ae07c14a67ebbb3",
        "Higher-quality long-meeting option; ~3B active. 32 GB+ RAM.",
        true,
    ),
    text(
        "qwen3.6-27b",
        "Qwen3.6 27B",
        "unsloth/Qwen3.6-27B-GGUF",
        "82d411acf4a06cfb8d9b073a5211bf410bfc29bf",
        "Qwen3.6-27B-Q4_K_M.gguf",
        "Q4_K_M",
        16_817_244_384,
        "5ed60d0af4650a854b1755bd392f9aef4872643dc25a254bc68043fa638392a0",
        "Maximum-quality dense summaries. Best on 32 GB+ RAM.",
        true,
    ),
    text(
        "gemma4-12b",
        "Gemma 4 12B",
        "unsloth/gemma-4-12B-it-GGUF",
        "d997c805aafe035a8024f961c6e1afd6b30d79a5",
        "gemma-4-12b-it-Q4_K_M.gguf",
        "Q4_K_M",
        7_121_860_000,
        "43fec98c5102b1c446b4ddd0a9439f1db3a2e1f2e0b8cd143ce1ea619a9403d6",
        "Multimodal-family summary option for screenshot and slide workflows.",
        true,
    ),
    ModelEntry {
        kind: ModelKind::Embedding,
        ..text(
            EMBEDDING_ID,
            "EmbeddingGemma 2",
            "ggml-org/embeddinggemma-2-GGUF",
            "bfcd298762cc34d0357ece5ebdd31791a3a374d8",
            "embeddinggemma-2-Q8_0.gguf",
            "Q8_0",
            309_855_456,
            "2188ac1deca4b77dffefd603c2776a9d76d9d74ec01841392982ebb840b09135",
            "Search by meaning across your meetings.",
            false,
        )
    },
];

/// Every downloadable model, text models roughly smallest first, then the embedder.
pub fn catalog() -> &'static [ModelEntry] {
    &CATALOG
}

pub fn entry(id: &str) -> Option<&'static ModelEntry> {
    CATALOG.iter().find(|e| e.id == id)
}

pub fn embedding_entry() -> &'static ModelEntry {
    entry(EMBEDDING_ID).expect("the embedder is in the catalog")
}

/// Think picker entries (`mainLLMEntries`).
pub fn think_entries() -> impl Iterator<Item = &'static ModelEntry> {
    CATALOG
        .iter()
        .filter(|e| e.kind == ModelKind::Text && e.think)
}

pub fn translation_entries() -> impl Iterator<Item = &'static ModelEntry> {
    CATALOG.iter().filter(|e| e.kind == ModelKind::Translation)
}

/// The pinned download of `entry` into `<root>/models/`.
pub fn download_spec(paths: &LibraryPaths, entry: &ModelEntry) -> DownloadSpec {
    entry.download_spec(paths)
}

/// `<root>/models/<file>`.
pub fn model_path(paths: &LibraryPaths, entry: &ModelEntry) -> PathBuf {
    paths.models_dir().join(entry.file)
}

/// Cheap check for the UI: the exact size and GGUF magic, plus a matching
/// `.sha256` sidecar when one exists. [`verify_downloaded`] hashes a file that
/// has no sidecar yet.
pub fn is_downloaded(paths: &LibraryPaths, entry: &ModelEntry) -> bool {
    let path = model_path(paths, entry);
    if !has_size_and_magic(&path, entry.size_bytes) {
        return false;
    }
    match download::read_sidecar(&path) {
        Some(digest) => digest.eq_ignore_ascii_case(entry.sha256),
        None => true,
    }
}

/// Full integrity check before a model is loaded. A file without a sidecar
/// (copied in by hand, or written by an older build) is hashed once and the
/// sidecar recorded. A file that fails is left in place; the caller decides
/// whether to delete it.
pub fn verify_downloaded(paths: &LibraryPaths, entry: &ModelEntry) -> anyhow::Result<bool> {
    let path = model_path(paths, entry);
    if !has_size_and_magic(&path, entry.size_bytes) {
        return Ok(false);
    }
    if let Some(digest) = download::read_sidecar(&path) {
        return Ok(digest.eq_ignore_ascii_case(entry.sha256));
    }
    let digest = download::sha256_file(&path, None)?;
    if !digest.eq_ignore_ascii_case(entry.sha256) {
        return Ok(false);
    }
    download::write_sidecar(&path, &digest)?;
    Ok(true)
}

/// Imports a local GGUF only when its exact size and digest match a pinned
/// catalog entry. The source remains untouched; installation is atomic.
pub fn import_local(paths: &LibraryPaths, source: &Path) -> anyhow::Result<&'static ModelEntry> {
    use anyhow::{Context as _, bail};

    let metadata = std::fs::metadata(source).context("reading the selected model")?;
    let candidates = CATALOG
        .iter()
        .filter(|entry| metadata.len() == entry.size_bytes)
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        bail!("No pinned catalog model has this file size.");
    }
    if !looks_like_gguf(source) {
        bail!("The selected file is not a GGUF model.");
    }
    let digest = download::sha256_file(source, None)?;
    let entry = candidates
        .into_iter()
        .find(|entry| digest.eq_ignore_ascii_case(entry.sha256))
        .ok_or_else(|| {
            anyhow::anyhow!("The selected model does not match a verified catalog model.")
        })?;
    import_entry(paths, source, entry, &digest)?;
    Ok(entry)
}

fn import_entry(
    paths: &LibraryPaths,
    source: &Path,
    entry: &ModelEntry,
    digest: &str,
) -> anyhow::Result<()> {
    use anyhow::{Context as _, ensure};

    ensure!(
        std::fs::metadata(source)?.len() == entry.size_bytes && looks_like_gguf(source),
        "The selected file is not this catalog model."
    );
    ensure!(
        digest.eq_ignore_ascii_case(entry.sha256),
        "The selected model does not match a verified catalog model."
    );

    let destination = model_path(paths, entry);
    if destination.exists() {
        if verify_downloaded(paths, entry)? {
            return Ok(());
        }
        anyhow::bail!("A model file already exists at the installation path.");
    }
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow::anyhow!("model installation path has no parent"))?;
    std::fs::create_dir_all(parent).context("creating the model folder")?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    std::io::copy(&mut std::fs::File::open(source)?, &mut staged)?;
    staged.as_file().sync_all()?;
    ensure!(
        download::sha256_file(staged.path(), None)?.eq_ignore_ascii_case(entry.sha256),
        "The selected model changed while it was being imported."
    );
    staged
        .persist_noclobber(&destination)
        .map_err(|error| error.error)
        .context("installing the verified model")?;
    if let Err(error) = download::write_sidecar(&destination, digest) {
        let _ = std::fs::remove_file(&destination);
        return Err(error).context("recording model verification");
    }
    Ok(())
}

/// Removes a downloaded model and its sidecar.
pub fn delete_model(paths: &LibraryPaths, entry: &ModelEntry) -> std::io::Result<()> {
    let path = model_path(paths, entry);
    for file in [path.clone(), download::sidecar_path(&path)] {
        match std::fs::remove_file(&file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
    }
    Ok(())
}

fn has_size_and_magic(path: &Path, size: u64) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.len() == size && looks_like_gguf(path)
}

/// `ModelFileValidator.looksLikeGGUF`: the first four bytes are `GGUF`.
pub fn looks_like_gguf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"GGUF"
}

/// A one-click local setup (`ModelStackPreset`).
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub think: &'static str,
}

pub const PRESETS: [Preset; 2] = [
    Preset {
        id: "balanced",
        name: "Balanced local",
        description: "Balanced local models for everyday work.",
        think: DEFAULT_THINK_ID,
    },
    Preset {
        id: "lightweight",
        name: "Lightweight local",
        description: "Smaller downloads and a lighter memory footprint.",
        think: COMPACT_FALLBACK_ID,
    },
];

impl Preset {
    /// Bytes still to download to apply this preset.
    pub fn missing_bytes(&self, paths: &LibraryPaths) -> u64 {
        let mut ids = vec![self.think];
        ids.dedup();
        ids.iter()
            .filter_map(|id| entry(id))
            .filter(|e| !is_downloaded(paths, e))
            .map(|e| e.size_bytes)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_are_well_formed() {
        for e in catalog() {
            assert_eq!(e.revision.len(), 40, "{}", e.id);
            assert!(
                e.revision.chars().all(|c| c.is_ascii_hexdigit()),
                "{}",
                e.id
            );
            assert_eq!(e.sha256.len(), 64, "{}", e.id);
            assert!(e.url().starts_with("https://huggingface.co/"));
            assert!(e.file.ends_with(".gguf"));
        }
        let ids: std::collections::HashSet<_> = catalog().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), catalog().len());
    }

    #[test]
    fn presets_and_pickers_follow_macos() {
        let translator = entry(DEFAULT_TRANSLATION_ID).unwrap();
        assert_eq!(
            getnotic_core::Settings::default().translation_model_id,
            translator.id
        );
        assert_eq!(translator.size_bytes, 1_133_080_448);
        assert_eq!(translator.license, Some("Apache-2.0"));
        assert!(!think_entries().any(|entry| entry.id == translator.id));
        assert!(translation_entries().all(|entry| !entry.think));
        assert_eq!(entry("qwen3.5-4b").unwrap().size_bytes, 2_740_937_888);
        assert_eq!(
            embedding_entry().url(),
            "https://huggingface.co/ggml-org/embeddinggemma-2-GGUF/resolve/bfcd298762cc34d0357ece5ebdd31791a3a374d8/embeddinggemma-2-Q8_0.gguf"
        );
        for preset in PRESETS {
            assert!(entry(preset.think).unwrap().think);
        }
    }

    #[test]
    fn downloaded_status_checks_size_magic_and_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path());
        let entry = ModelEntry {
            size_bytes: 8,
            ..entry(COMPACT_FALLBACK_ID).unwrap().clone()
        };
        let path = model_path(&paths, &entry);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert!(!is_downloaded(&paths, &entry));
        std::fs::write(&path, b"GGUFxxxx").unwrap();
        assert!(is_downloaded(&paths, &entry));
        // A sidecar that disagrees with the pinned digest means another file.
        download::write_sidecar(&path, &"0".repeat(64)).unwrap();
        assert!(!is_downloaded(&paths, &entry));
        assert!(!verify_downloaded(&paths, &entry).unwrap());
        std::fs::write(&path, b"NOPExxxx").unwrap();
        assert!(!is_downloaded(&paths, &entry));
        delete_model(&paths, &entry).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn local_import_requires_a_pinned_model_and_installs_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let paths = LibraryPaths::new(dir.path().join("library"));
        let source = dir.path().join("offline.gguf");
        let bytes = b"GGUFtest model";
        std::fs::write(&source, bytes).unwrap();
        let digest = "91117f4540589edf59337dbc91dd5adf38a49d0bfdc21471212e2cc374531d78";
        let entry = ModelEntry {
            id: "fixture-model",
            file: "fixture-model.gguf",
            size_bytes: bytes.len() as u64,
            sha256: digest,
            ..entry(COMPACT_FALLBACK_ID).unwrap().clone()
        };

        import_entry(&paths, &source, &entry, digest).unwrap();
        assert_eq!(std::fs::read(model_path(&paths, &entry)).unwrap(), bytes);
        assert!(verify_downloaded(&paths, &entry).unwrap());
        assert_eq!(std::fs::read(&source).unwrap(), bytes);

        std::fs::remove_file(model_path(&paths, &entry)).unwrap();
        std::fs::remove_file(download::sidecar_path(&model_path(&paths, &entry))).unwrap();
        std::fs::write(&source, b"GGUFother model").unwrap();
        let wrong_digest = download::sha256_file(&source, None).unwrap();
        assert!(import_entry(&paths, &source, &entry, &wrong_digest).is_err());
        assert!(!model_path(&paths, &entry).exists());
    }
}
