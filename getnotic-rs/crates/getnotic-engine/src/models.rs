//! Which models are installed, and downloading the ones a feature needs.
//!
//! Ids are shared with the UI: GGUF catalog ids (`qwen3.5-4b`), speech model
//! ids (`qwen3-asr-0.6b`), `llama-runtime` for the llama.cpp binaries and
//! `pdf-ocr-ppocr-v6-small` for scanned PDF recognition.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, anyhow};
use parking_lot::Mutex;

use getnotic_core::settings::{SummarizerBackend, TranscriptionProviderConfig};
use getnotic_speech::models as speech;

use crate::{BackgroundItem, BackgroundKind, DownloadUpdate, EngineEvent, ModelStatus, Shared};

pub const RUNTIME_ID: &str = "llama-runtime";
/// Models used for on-device translation behind the live socket.
fn local_translation_requirements(settings: &getnotic_core::Settings) -> Vec<String> {
    if (crate::uses_local_realtime(settings)
        || (!settings.model_source.is_official()
            && matches!(
                settings.transcription_config.default,
                TranscriptionProviderConfig::Remote {
                    provider: getnotic_core::settings::RemoteTranscriptionProvider::DeepgramLive
                        | getnotic_core::settings::RemoteTranscriptionProvider::GroqLive,
                    ..
                }
            )))
        && crate::local_translation::options(settings).is_some()
    {
        local_text_requirements(settings)
    } else {
        Vec::new()
    }
}

pub fn local_text_requirements(settings: &getnotic_core::Settings) -> Vec<String> {
    vec![settings.built_in_model_id.clone(), RUNTIME_ID.to_string()]
}

fn transcription_model(id: &str) -> Option<(&'static str, u64)> {
    if id == crate::r2t2::local::ID {
        return Some((crate::r2t2::local::ID, crate::r2t2::local::size_bytes()));
    }
    speech::find(id)
        .filter(|model| model.is_transcription())
        .map(|model| (model.id, model.archive.size))
}

/// Missing components first, so a new recognizer only becomes selectable once its bundle is ready.
pub fn transcription_downloads(
    id: &str,
    installed: impl Fn(&str) -> bool,
) -> Vec<(&'static str, u64)> {
    let Some(main) = transcription_model(id) else {
        return Vec::new();
    };
    speech::supporting_models()
        .iter()
        .map(|m| (m.id, m.archive.size))
        .chain([main])
        .filter(|(id, _)| !installed(id))
        .collect()
}

/// A missing shared component is repaired through the selected model's download.
pub fn missing_model_downloads(ids: &[String], installed: impl Fn(&str) -> bool) -> Vec<String> {
    let main = ids.iter().find(|id| transcription_model(id).is_some());
    let mut missing = Vec::new();
    for id in ids.iter().filter(|id| !installed(id)) {
        let request = if speech::supporting_models().iter().any(|m| m.id == id) {
            main.unwrap_or(id)
        } else {
            id
        };
        if !missing.contains(request) {
            missing.push(request.clone());
        }
    }
    missing
}

#[derive(Clone)]
pub struct Models {
    shared: Arc<Shared>,
    active: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    component_install: Arc<Mutex<()>>,
}

fn configured_speech_model(settings: &getnotic_core::Settings) -> Option<String> {
    match &settings.transcription_config.default {
        getnotic_core::settings::TranscriptionProviderConfig::Local { model, .. } => {
            Some(model.clone())
        }
        getnotic_core::settings::TranscriptionProviderConfig::Remote { .. } => None,
    }
}

enum ModelRef {
    Gguf(&'static getnotic_ai::catalog::ModelEntry),
    Speech(&'static getnotic_speech::models::SpeechModel),
    Runtime,
    Ocr,
    Pdfium,
    R2t2,
}

impl Models {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            active: Arc::new(Mutex::new(HashMap::new())),
            component_install: Arc::default(),
        }
    }

    fn resolve(id: &str) -> Option<ModelRef> {
        if id == crate::r2t2::local::ID {
            return Some(ModelRef::R2t2);
        }
        if id == RUNTIME_ID {
            return Some(ModelRef::Runtime);
        }
        if id == getnotic_ai::pdf_ocr::MODEL_ID {
            return Some(ModelRef::Ocr);
        }
        if id == getnotic_ai::pdf_ocr::PDFIUM_ID {
            return Some(ModelRef::Pdfium);
        }
        if let Some(entry) = getnotic_ai::catalog::entry(id) {
            return Some(ModelRef::Gguf(entry));
        }
        getnotic_speech::models::find(id).map(ModelRef::Speech)
    }

    pub fn is_installed(&self, id: &str) -> bool {
        let paths = self.shared.library.paths();
        match Self::resolve(id) {
            Some(ModelRef::Gguf(entry)) => getnotic_ai::catalog::is_downloaded(paths, entry),
            Some(ModelRef::Speech(model)) => getnotic_speech::models::is_installed(paths, model),
            Some(ModelRef::Runtime) => self.shared.runtime.usable_backend().is_some(),
            Some(ModelRef::Ocr) => getnotic_ai::pdf_ocr::is_installed(paths),
            Some(ModelRef::Pdfium) => getnotic_ai::pdf_ocr::pdfium_installed(paths),
            Some(ModelRef::R2t2) => crate::r2t2::local::installed(paths),
            None => false,
        }
    }

    /// Ids the current settings need for meeting processing.
    pub fn meeting_requirements(&self, summarize: bool) -> Vec<String> {
        self.meeting_requirements_for(&self.shared.settings(), summarize)
    }

    pub fn meeting_requirements_for(
        &self,
        settings: &getnotic_core::Settings,
        summarize: bool,
    ) -> Vec<String> {
        let mut ids = configured_speech_model(settings)
            .into_iter()
            .collect::<Vec<_>>();
        ids.extend(getnotic_speech::models::supporting_ids(true));
        if crate::uses_local_realtime(settings) {
            if settings.r2t2_live_transcription {
                ids.extend([crate::r2t2::local::ID.into(), RUNTIME_ID.into()]);
            }
        }
        if summarize {
            ids.extend(self.think_requirements_for(settings));
        }
        ids
    }

    /// Ids the Think role needs: the built-in model and runtime, or nothing
    /// for an external server.
    pub fn think_requirements(&self) -> Vec<String> {
        self.think_requirements_for(&self.shared.settings())
    }

    pub fn think_requirements_for(&self, settings: &getnotic_core::Settings) -> Vec<String> {
        match settings.summarizer_backend {
            SummarizerBackend::BuiltIn => local_text_requirements(settings),
            _ => Vec::new(),
        }
    }

    pub fn embedding_requirements(&self) -> Vec<String> {
        vec![
            getnotic_ai::catalog::EMBEDDING_MODEL_ID.to_string(),
            RUNTIME_ID.to_string(),
        ]
    }

    pub fn transcription_requirements(&self) -> Vec<String> {
        let settings = self.shared.settings();
        if crate::uses_local_realtime(&settings) {
            if settings.r2t2_live_transcription {
                return vec![crate::r2t2::local::ID.into(), RUNTIME_ID.into()];
            }
        }
        let mut ids = configured_speech_model(&settings)
            .into_iter()
            .collect::<Vec<_>>();
        ids.extend(getnotic_speech::models::supporting_ids(false));
        ids
    }

    pub fn missing(&self, ids: &[String]) -> Vec<String> {
        missing_model_downloads(ids, |id| self.is_installed(id))
    }

    pub fn publish_status(&self) {
        let speech_requirements = self.transcription_requirements();
        let mut installed: Vec<String> = getnotic_ai::catalog::catalog()
            .iter()
            .filter(|entry| getnotic_ai::catalog::is_downloaded(self.shared.library.paths(), entry))
            .map(|entry| entry.id.to_string())
            .collect();
        installed.extend(
            getnotic_speech::models::all()
                .iter()
                .filter(|model| {
                    getnotic_speech::models::is_installed(self.shared.library.paths(), model)
                })
                .map(|model| model.id.to_string()),
        );
        // Built-in models stay ready on Vulkan or CPU while a CUDA selection
        // waits for setup; `runtime_backend` reports the selected runtime.
        if self.is_installed(crate::r2t2::local::ID) {
            installed.push(crate::r2t2::local::ID.into());
        }
        let runtime_backend = self.shared.runtime.installed_backend();
        if self.shared.runtime.usable_backend().is_some() {
            installed.push(RUNTIME_ID.to_string());
        }
        if getnotic_ai::pdf_ocr::is_installed(self.shared.library.paths()) {
            installed.push(getnotic_ai::pdf_ocr::MODEL_ID.to_string());
        }
        if getnotic_ai::pdf_ocr::pdfium_installed(self.shared.library.paths()) {
            installed.push(getnotic_ai::pdf_ocr::PDFIUM_ID.to_string());
        }
        let ready = |ids: Vec<String>| ids.iter().all(|id| installed.contains(id));
        let status = ModelStatus {
            transcription_ready: ready(speech_requirements),
            think_ready: ready(self.think_requirements()),
            embeddings_ready: ready(self.embedding_requirements()),
            runtime_backend,
            runtime_needs_check: self.shared.runtime.runtime_needs_check(),
            runtime_storage: self.shared.runtime.storage(),
            installed,
        };
        self.shared.emit(EngineEvent::Models(status));
    }

    /// Downloads the models the current settings need, one after another.
    pub fn prepare_for_settings(&self) {
        let mut ids = self.meeting_requirements(true);
        ids.extend(local_translation_requirements(&self.shared.settings()));
        // System language packs are prepared explicitly from their model rows.
        if self.shared.settings().semantic_search_enabled {
            ids.extend(self.embedding_requirements());
        }
        // Think and search both need the runtime; download it once.
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(id.clone()));
        let missing = self.missing(&ids);
        if missing.is_empty() {
            self.shared
                .message("Everything this setup needs is already on this PC.");
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            for id in missing {
                if let Err(err) = this.download_blocking(&id) {
                    this.shared
                        .error(format!("Downloading {id} failed: {err:#}"));
                    break;
                }
            }
        });
    }

    pub fn download(&self, id: &str) {
        let this = self.clone();
        let id = id.to_string();
        std::thread::spawn(move || {
            if let Err(err) = this.download_blocking(&id)
                && !matches!(
                    getnotic_ai::ai_error(&err),
                    Some(getnotic_ai::AiError::Cancelled)
                )
                && !err.to_string().contains("cancelled")
            {
                this.shared
                    .error(format!("Downloading {id} failed: {err:#}"));
            }
        });
    }

    /// Ensures the given ids are installed, downloading them when allowed.
    /// Returns `Ok(false)` when something is missing and downloads are not allowed.
    pub fn ensure(&self, ids: &[String], allow_download: bool) -> Result<bool> {
        let missing = self.missing(ids);
        if missing.is_empty() {
            return Ok(true);
        }
        if !allow_download {
            return Ok(false);
        }
        for id in missing {
            self.download_blocking(&id)?;
        }
        Ok(true)
    }

    pub fn cancel(&self, id: &str) {
        if let Some(flag) = self.active.lock().get(id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn delete(&self, id: &str) {
        let paths = self.shared.library.paths().clone();
        let result = match Self::resolve(id) {
            Some(ModelRef::Gguf(entry)) => getnotic_ai::download::remove_download(
                &getnotic_ai::catalog::model_path(&paths, entry),
            ),
            Some(ModelRef::Speech(model)) => (|| -> Result<()> {
                for part in getnotic_speech::models::download_parts(model) {
                    getnotic_ai::download::remove_download(
                        &getnotic_speech::models::download_part_dest(&paths, model, part),
                    )?;
                }
                getnotic_ai::download::remove_download(&getnotic_speech::models::download_dest(
                    &paths, model,
                ))?;
                getnotic_speech::models::uninstall(&paths, model)
            })(),
            Some(ModelRef::Runtime) => self.shared.runtime.uninstall(),
            Some(ModelRef::Ocr) => getnotic_ai::pdf_ocr::delete(&paths),
            Some(ModelRef::Pdfium) => getnotic_ai::pdf_ocr::delete_pdfium(&paths),
            Some(ModelRef::R2t2) => {
                std::fs::remove_dir_all(crate::r2t2::local::path(&paths)).map_err(Into::into)
            }
            None => Err(anyhow!("unknown model {id}")),
        };
        if let Err(err) = result {
            self.shared.error(format!("Removing {id} failed: {err:#}"));
        }
        self.publish_status();
    }

    fn download_blocking(&self, id: &str) -> Result<()> {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.active.lock();
            if active.contains_key(id) {
                return Ok(());
            }
            active.insert(id.to_string(), cancel.clone());
        }
        let model = if Self::resolve(id).is_some() {
            id
        } else {
            "unknown"
        };
        log::info!("model download: starting model={model}");
        let result = self.download_inner(id, &cancel);
        match &result {
            Ok(()) => log::info!("model download: installed model={model}"),
            Err(_) if cancel.load(Ordering::Relaxed) => {
                log::info!("model download: cancelled model={model}")
            }
            Err(err) => log::warn!(
                "model download: failed model={model} reason={}",
                getnotic_ai::diagnostic_code(err)
            ),
        }
        self.active.lock().remove(id);
        self.shared.clear_background(&format!("download:{id}"));
        let error = result.as_ref().err().map(|err| format!("{err:#}"));
        self.shared.emit(EngineEvent::Download(DownloadUpdate {
            id: id.to_string(),
            done_bytes: 0,
            total_bytes: 0,
            finished: result.is_ok(),
            error,
        }));
        self.publish_status();
        result
    }

    fn download_inner(&self, id: &str, cancel: &AtomicBool) -> Result<()> {
        let model = Self::resolve(id).with_context(|| format!("unknown model {id}"))?;
        let name = match &model {
            ModelRef::Gguf(entry) => entry.display_name.to_string(),
            ModelRef::Speech(model) => model.display_name.to_string(),
            ModelRef::Runtime => "the llama.cpp runtime".to_string(),
            ModelRef::Ocr => getnotic_ai::pdf_ocr::DISPLAY_NAME.to_string(),
            ModelRef::Pdfium => getnotic_ai::pdf_ocr::PDFIUM_DISPLAY_NAME.to_string(),
            ModelRef::R2t2 => crate::r2t2::local::MODEL.into(),
        };
        let shared = self.shared.clone();
        let id_owned = id.to_string();
        let mut last_emit = std::time::Instant::now() - std::time::Duration::from_secs(1);
        let mut progress = move |done: u64, total: u64| {
            if last_emit.elapsed() < std::time::Duration::from_millis(250) && done < total {
                return;
            }
            last_emit = std::time::Instant::now();
            let fraction = if total > 0 {
                done as f32 / total as f32
            } else {
                0.0
            };
            shared.set_background(BackgroundItem {
                id: format!("download:{id_owned}"),
                kind: BackgroundKind::Download,
                title: getnotic_i18n::format("Downloading {name}…", &[("name", name.to_string())]),
                detail: format!("{:.0}%", fraction * 100.0),
                progress: Some(fraction),
            });
            shared.emit(EngineEvent::Download(DownloadUpdate {
                id: id_owned.clone(),
                done_bytes: done,
                total_bytes: total,
                finished: false,
                error: None,
            }));
        };
        if transcription_model(id).is_some() {
            let files = transcription_downloads(id, |part| self.is_installed(part));
            let total = files.iter().map(|(_, bytes)| bytes).sum();
            let mut completed = 0;
            progress(0, total);
            for (part, bytes) in files {
                if cancel.load(Ordering::Relaxed) {
                    return Err(getnotic_ai::AiError::Cancelled.into());
                }
                let item = Self::resolve(part).context("unknown transcription component")?;
                self.install(item, cancel, &mut |done, _| {
                    progress(completed + done, total)
                })
                .with_context(|| format!("installing {part}"))?;
                if part != id {
                    self.publish_status();
                }
                completed += bytes;
                progress(completed, total);
            }
            return Ok(());
        }
        self.install(model, cancel, &mut progress)
    }

    fn install(
        &self,
        model: ModelRef,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<()> {
        let paths = self.shared.library.paths().clone();
        match model {
            ModelRef::R2t2 => crate::r2t2::local::install(&paths, cancel, progress),
            ModelRef::Gguf(entry) => {
                let spec = getnotic_ai::catalog::download_spec(&paths, entry);
                getnotic_ai::download::download(&spec, cancel, progress)
            }
            ModelRef::Speech(model) => {
                // Concurrent model downloads share the same staging files for these components.
                let _guard = (!model.is_transcription()).then(|| self.component_install.lock());
                if speech::is_installed(&paths, model) {
                    return Ok(());
                }
                let parts = getnotic_speech::models::download_parts(model);
                let total = if parts.is_empty() {
                    model.archive.size
                } else {
                    parts.iter().map(|part| part.size).sum()
                };
                let mut completed = 0;
                if parts.is_empty() {
                    let info = getnotic_speech::models::download_info(model);
                    let spec = getnotic_ai::download::DownloadSpec {
                        url: info.url,
                        sha256: info.sha256,
                        size: info.size,
                        dest: getnotic_speech::models::download_dest(&paths, model),
                    };
                    if let Some(parent) = spec.dest.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    getnotic_ai::download::download(&spec, cancel, &mut |done, _| {
                        progress(done, total)
                    })?;
                    if info.archive {
                        let target = getnotic_speech::models::model_dir(&paths, model);
                        getnotic_ai::download::extract_archive(&spec.dest, &target)?;
                        let _ = std::fs::remove_file(&spec.dest);
                    }
                } else {
                    for part in parts {
                        let dest = getnotic_speech::models::download_part_dest(&paths, model, part);
                        let spec = getnotic_ai::download::DownloadSpec {
                            url: part.url.to_string(),
                            sha256: part.sha256.to_string(),
                            size: part.size,
                            dest,
                        };
                        if let Some(parent) = spec.dest.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        let base = completed;
                        getnotic_ai::download::download(&spec, cancel, &mut |done, _| {
                            progress(base + done, total)
                        })?;
                        completed += part.size;
                    }
                }
                getnotic_speech::models::finish_install(&paths, model)
            }
            ModelRef::Runtime => {
                let settings = self.shared.settings();
                self.shared
                    .runtime
                    .ensure_runtime(&settings, cancel, progress)
            }
            ModelRef::Ocr => getnotic_ai::pdf_ocr::download(&paths, cancel, progress),
            ModelRef::Pdfium => getnotic_ai::pdf_ocr::download_pdfium(&paths, cancel, progress),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use getnotic_core::Settings;
    use getnotic_core::settings::{ModelSource, RemoteTranscriptionProvider};

    #[test]
    fn transcription_downloads_bundle_shared_components() {
        for id in speech::transcription_models()
            .iter()
            .map(|m| m.id)
            .chain([crate::r2t2::local::ID])
        {
            let mut requirements = vec![id.to_owned()];
            requirements.extend(speech::supporting_ids(true));
            let models = transcription_downloads(id, |_| false);
            assert_eq!(models.len(), 4);
            assert_eq!(models.last().unwrap().0, id);
            assert_eq!(missing_model_downloads(&requirements, |_| false), [id]);
            assert_eq!(
                missing_model_downloads(&requirements, |part| part != speech::VAD_MODEL),
                [id]
            );
            assert_eq!(transcription_downloads(id, |part| part != id).len(), 1);
            assert_eq!(
                transcription_downloads(id, |part| part != speech::VAD_MODEL),
                [(speech::VAD_MODEL, speech::vad_model().archive.size)]
            );
            assert!(transcription_downloads(id, |_| true).is_empty());
        }
        assert!(transcription_downloads(RUNTIME_ID, |_| false).is_empty());
    }

    #[test]
    fn live_translation_uses_the_selected_local_text_model() {
        let mut settings = Settings {
            model_source: ModelSource::Local,
            summarizer_backend: SummarizerBackend::OpenAICompatible,
            built_in_model_id: "qwen3.5-2b".into(),
            live_translation: true,
            live_source_language: "en".into(),
            live_target_language: "zh".into(),
            ..Default::default()
        };
        assert_eq!(
            local_translation_requirements(&settings),
            [settings.built_in_model_id.clone(), RUNTIME_ID.into()]
        );
        for source in [ModelSource::Official, ModelSource::Remote] {
            settings.model_source = source;
            assert!(local_translation_requirements(&settings).is_empty());
        }
        settings.model_source = ModelSource::Local;
        settings.live_translation = false;
        assert!(local_translation_requirements(&settings).is_empty());
        settings.live_translation = true;
        settings.live_target_language = "en".into();
        assert!(local_translation_requirements(&settings).is_empty());
        settings.live_target_language = "zh".into();
        settings.transcription_config.default = TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::Deepgram,
            model: "nova-3".into(),
            base_url: "https://api.deepgram.com".into(),
        };
        assert!(local_translation_requirements(&settings).is_empty());
        settings.model_source = ModelSource::Remote;
        let TranscriptionProviderConfig::Remote { provider, .. } =
            &mut settings.transcription_config.default
        else {
            unreachable!();
        };
        *provider = RemoteTranscriptionProvider::DeepgramLive;
        assert_eq!(
            local_translation_requirements(&settings),
            [settings.built_in_model_id.clone(), RUNTIME_ID.into()]
        );
        settings.transcription_config.default = TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::GroqLive,
            model: "whisper-large-v3".into(),
            base_url: crate::groq::BASE_URL.into(),
        };
        settings.live_source_language = "zh".into();
        settings.live_target_language = "en".into();
        assert_eq!(
            local_translation_requirements(&settings),
            ["qwen3.5-2b", RUNTIME_ID],
        );
    }
}
