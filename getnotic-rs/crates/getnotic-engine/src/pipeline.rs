//! The processing queue: transcribe, then write notes and actions, one meeting
//! at a time (`ProcessingPipeline.swift`, `PipelineJobStore.swift`).

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use parking_lot::{Condvar, Mutex};
use uuid::Uuid;

use getnotic_core::Meeting;
use getnotic_core::model::{AttributionSource, ChunkMetadata, Segment, Transcript};
use getnotic_speech::{MeetingTranscriptionAdapter, TranscribeProgress};

use crate::models::Models;
use crate::{BackgroundItem, BackgroundKind, EngineEvent, Shared, Stage};

/// Launch resume stops retrying a job after this many starts.
const MAX_AUTO_ATTEMPTS: u32 = 3;

#[derive(Clone)]
pub struct Pipeline {
    inner: Arc<Inner>,
}

struct Inner {
    shared: Arc<Shared>,
    models: Models,
    queue: Mutex<VecDeque<Job>>,
    signal: Condvar,
    stop: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
struct Job {
    meeting_id: Uuid,
    transcribe: bool,
    summarize: bool,
    user_initiated: bool,
    attempts: u32,
    ready_at: Option<Instant>,
}

fn pop_ready(queue: &mut VecDeque<Job>, now: Instant) -> Option<Job> {
    let index = queue
        .iter()
        .position(|job| job.ready_at.is_none_or(|at| at <= now))?;
    queue.remove(index)
}

enum Outcome {
    Done,
    WaitingForModels,
}

impl Pipeline {
    pub fn start(shared: Arc<Shared>, models: Models) -> Self {
        let inner = Arc::new(Inner {
            shared: shared.clone(),
            models,
            queue: Mutex::new(VecDeque::new()),
            signal: Condvar::new(),
            stop: Arc::new(AtomicBool::new(false)),
        });
        match shared.library.pending_jobs() {
            Ok(jobs) => {
                let mut queue = inner.queue.lock();
                for job in jobs {
                    if job.attempts >= MAX_AUTO_ATTEMPTS {
                        let message = job.last_error.clone().unwrap_or_else(|| {
                            "Processing stopped after repeated failures.".into()
                        });
                        shared.emit(EngineEvent::Processing {
                            meeting_id: job.meeting_id,
                            stage: Some(Stage::Failed(message)),
                        });
                        continue;
                    }
                    shared.emit(EngineEvent::Processing {
                        meeting_id: job.meeting_id,
                        stage: Some(Stage::Queued),
                    });
                    queue.push_back(Job {
                        meeting_id: job.meeting_id,
                        transcribe: job.transcribe && !job.transcription_completed,
                        summarize: job.summarize,
                        user_initiated: false,
                        attempts: job.attempts,
                        ready_at: None,
                    });
                }
            }
            Err(err) => log::warn!("could not read pending jobs: {err:#}"),
        }
        let worker = inner.clone();
        std::thread::Builder::new()
            .name("getnotic-pipeline".into())
            .spawn(move || worker.run())
            .expect("spawning the pipeline thread");
        crate::speech::start_idle_release(shared.speech.clone(), shared);
        Self { inner }
    }

    pub fn enqueue(
        &self,
        meeting_id: Uuid,
        transcribe: bool,
        summarize: bool,
        user_initiated: bool,
    ) {
        let shared = &self.inner.shared;
        if let Err(err) =
            shared
                .library
                .enqueue_job(meeting_id, transcribe, summarize, user_initiated)
        {
            log::warn!("could not persist the processing job: {err:#}");
        }
        {
            let mut queue = self.inner.queue.lock();
            if let Some(existing) = queue.iter_mut().find(|job| job.meeting_id == meeting_id) {
                existing.transcribe |= transcribe;
                existing.summarize = if user_initiated {
                    summarize
                } else {
                    existing.summarize || summarize
                };
                existing.user_initiated |= user_initiated;
                if user_initiated {
                    existing.attempts = 0;
                    existing.ready_at = None;
                }
            } else {
                queue.push_back(Job {
                    meeting_id,
                    transcribe,
                    summarize,
                    user_initiated,
                    attempts: 0,
                    ready_at: None,
                });
            }
        }
        shared.emit(EngineEvent::Processing {
            meeting_id,
            stage: Some(Stage::Queued),
        });
        self.inner.signal.notify_one();
    }

    pub fn stop(&self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        self.inner.signal.notify_all();
    }

    pub fn resume(&self, meeting_id: Uuid) {
        match self.inner.shared.library.job(meeting_id) {
            Ok(Some(job)) if job.attempts < MAX_AUTO_ATTEMPTS => {
                let mut queue = self.inner.queue.lock();
                if queue.iter().any(|queued| queued.meeting_id == meeting_id) {
                    return;
                }
                queue.push_back(Job {
                    meeting_id,
                    transcribe: job.transcribe && !job.transcription_completed,
                    summarize: job.summarize,
                    user_initiated: false,
                    attempts: job.attempts,
                    ready_at: None,
                });
                drop(queue);
                self.inner.shared.emit(EngineEvent::Processing {
                    meeting_id,
                    stage: Some(Stage::Queued),
                });
                self.inner.signal.notify_one();
            }
            Ok(_) => {}
            Err(err) => self
                .inner
                .shared
                .error(format!("Could not resume processing: {err:#}")),
        }
    }
}

impl Inner {
    fn run(self: Arc<Self>) {
        loop {
            let job = {
                let mut queue = self.queue.lock();
                loop {
                    if self.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if self.shared.capture_active.load(Ordering::Relaxed) {
                        self.signal.wait_for(&mut queue, Duration::from_millis(250));
                        continue;
                    }
                    let now = Instant::now();
                    if let Some(job) = pop_ready(&mut queue, now) {
                        break job;
                    }
                    if let Some(next) = queue.iter().filter_map(|job| job.ready_at).min() {
                        self.signal
                            .wait_for(&mut queue, next.saturating_duration_since(now));
                    } else {
                        self.signal.wait_for(&mut queue, Duration::from_secs(5));
                    }
                }
            };
            self.publish_queue_length();
            let meeting_id = job.meeting_id;
            match self.process(&job) {
                Ok(Outcome::Done) => {
                    let _ = self.shared.library.mark_job_completed(meeting_id);
                    self.shared.emit(EngineEvent::Processing {
                        meeting_id,
                        stage: None,
                    });
                }
                Ok(Outcome::WaitingForModels) => {
                    self.shared.emit(EngineEvent::Processing {
                        meeting_id,
                        stage: Some(Stage::WaitingForModels),
                    });
                }
                Err(_) if self.stop.load(Ordering::Relaxed) => return,
                Err(err) => {
                    let message = format!("{err:#}");
                    log::error!("processing {meeting_id} failed: {message}");
                    let _ = self.shared.library.mark_job_failed(meeting_id, &message);
                    let next_attempt = job.attempts.saturating_add(1);
                    let stage = retry_status(next_attempt, message);
                    let retry = matches!(stage, Stage::Queued);
                    if retry {
                        self.shared.emit(EngineEvent::Processing {
                            meeting_id,
                            stage: Some(Stage::Queued),
                        });
                        let delay = getnotic_core::jobs::retry_delay(next_attempt);
                        log::warn!("retrying {meeting_id} in {:?}", delay);
                        let mut queue = self.queue.lock();
                        if !queue.iter().any(|queued| queued.meeting_id == meeting_id) {
                            queue.push_back(Job {
                                meeting_id,
                                transcribe: job.transcribe,
                                summarize: job.summarize,
                                user_initiated: false,
                                attempts: next_attempt,
                                ready_at: Some(Instant::now() + delay),
                            });
                        }
                    } else {
                        self.shared.emit(EngineEvent::Processing {
                            meeting_id,
                            stage: Some(stage),
                        });
                    }
                }
            }
            self.shared
                .clear_background(&format!("meeting:{meeting_id}"));
            self.shared.emit(EngineEvent::LibraryChanged);
        }
    }

    fn publish_queue_length(&self) {
        let queued = self.queue.lock().len();
        if queued == 0 {
            self.shared.clear_background("meeting-queue");
        }
    }

    fn stage(&self, meeting: &Meeting, stage: Stage, detail: &str, progress: Option<f32>) {
        let queued = self.queue.lock().len();
        let detail = if queued > 0 {
            format!("{detail} · {queued} queued")
        } else {
            detail.to_string()
        };
        self.shared.set_background(BackgroundItem {
            id: format!("meeting:{}", meeting.id),
            kind: BackgroundKind::Meeting,
            title: meeting.display_title(),
            detail,
            progress,
        });
        self.shared.emit(EngineEvent::Processing {
            meeting_id: meeting.id,
            stage: Some(stage),
        });
    }

    /// Heavy work never runs while a meeting is capturing.
    fn yield_to_capture(&self) {
        wait_for_capture(&self.shared.capture_active, &self.stop);
    }

    fn process(&self, job: &Job) -> Result<Outcome> {
        let library = &self.shared.library;
        let Some(meeting) = library.meeting(job.meeting_id)? else {
            return Ok(Outcome::Done);
        };
        if meeting.is_live() {
            return Ok(Outcome::Done);
        }
        // The GetNotic server transcribed this meeting and writes its summary
        // and mind map asynchronously; the meeting page reads them from there,
        // as the web client does. No local model runs for it.
        if meeting.getnotic_meeting_id().is_some() {
            return Ok(Outcome::Done);
        }
        self.yield_to_capture();
        let mut settings = crate::link_download::local_settings(&meeting, self.shared.settings());
        let previous_transcript = library.transcript(&meeting)?;
        if let Some(model) = previous_transcript
            .as_ref()
            .and_then(|t| t.local_asr_model.as_ref())
        {
            settings.model_source = getnotic_core::settings::ModelSource::Local;
            settings.transcription_config.default =
                getnotic_core::settings::TranscriptionProviderConfig::Local {
                    model: model.clone(),
                    use_gpu: false,
                };
        }
        let has_transcript = previous_transcript.is_some();
        let transcription_completed = library
            .job(meeting.id)?
            .is_some_and(|stored| stored.transcription_completed);
        let has_audio = {
            let audio = library.audio(&meeting);
            audio.mic.is_some() || audio.system.is_some()
        };
        let mut attempt_started = false;
        if (job.transcribe && !transcription_completed && (has_audio || !has_transcript))
            || !has_transcript
        {
            let remote_selected = matches!(
                settings.transcription_config.default,
                getnotic_core::settings::TranscriptionProviderConfig::Remote { .. }
            );
            let cloud_adapter =
                crate::cloud_transcription::from_config(&settings.transcription_config);
            let cloud_configured = cloud_adapter.is_some();
            if remote_selected && !cloud_configured {
                anyhow::bail!(
                    "Remote transcription provider is configured but its API key or provider is unavailable."
                );
            }
            if let Some(adapter) = cloud_adapter {
                library.mark_job_started(meeting.id)?;
                attempt_started = true;
                let (path, _mixed) = remote_audio(library.audio(&meeting))?;
                self.stage(
                    &meeting,
                    Stage::Transcribing,
                    "Transcribing with cloud provider",
                    None,
                );
                let result = adapter.transcribe(
                    &path,
                    Some(settings.transcription_language.as_str())
                        .filter(|language| *language != "auto"),
                )?;
                let transcript = Transcript {
                    engine: "cloud".into(),
                    segments: result
                        .segments
                        .iter()
                        .map(|segment| Segment {
                            start: segment.start_ms as f64 / 1000.0,
                            end: segment.end_ms as f64 / 1000.0,
                            speaker: "unknown".into(),
                            text: segment.text.clone(),
                            confidence: segment
                                .confidence_millis
                                .map(|value| value as f64 / 1000.0),
                            timing_precision: None,
                            attribution: None,
                        })
                        .collect(),
                    chunks: result
                        .segments
                        .iter()
                        .enumerate()
                        .map(|(index, segment)| ChunkMetadata {
                            id: format!("cloud-{index}"),
                            source: AttributionSource::Unknown,
                            start_ms: segment.start_ms,
                            end_ms: segment.end_ms,
                            provider: "cloud".into(),
                            model: match &settings.transcription_config.default {
                                getnotic_core::settings::TranscriptionProviderConfig::Local {
                                    model,
                                    ..
                                }
                                | getnotic_core::settings::TranscriptionProviderConfig::Remote {
                                    model,
                                    ..
                                } => model.clone(),
                            },
                            detected_language: result.detected_language.clone(),
                            attempts: 1,
                            last_error: None,
                        })
                        .collect(),
                    ..Default::default()
                };
                library.save_transcript(&meeting, &transcript)?;
                library.mark_transcription_completed(meeting.id)?;
                library.reindex_meeting(&meeting)?;
                self.shared.emit(EngineEvent::LibraryChanged);
                if transcript.segments.is_empty() {
                    return Ok(Outcome::Done);
                }
            }
            let remote_config = if cloud_configured
                || !settings.model_source.is_official()
                || meeting.app_name == crate::link_download::APP_NAME
            {
                None
            } else {
                crate::secrets::getnotic_token()
                    .zip(crate::secrets::getnotic_user_id())
                    .map(|(bearer_token, user_id)| {
                        let websocket_url = getnotic_core::config::Config::global().websocket_url();
                        getnotic_ai::getnotic_realtime::GetNoticConfig {
                            websocket_url,
                            bearer_token,
                            user_id,
                            language: Some(settings.transcription_language.clone())
                                .filter(|v| v != "auto" && !v.is_empty()),
                            target_language: None,
                            sample_rate: 16_000,
                            channels: 1,
                            format: "pcm_s16le".into(),
                            session_uuid: None,
                        }
                    })
            };
            if let Some(config) = remote_config {
                self.stage(
                    &meeting,
                    Stage::Transcribing,
                    "Transcribing with GetNotic",
                    None,
                );
                library.mark_job_started(meeting.id)?;
                attempt_started = true;
                let (path, _mixed) = remote_audio(library.audio(&meeting))?;
                let adapter = crate::transcription_adapter::RemoteTranscriptionAdapter::new(
                    config,
                    meeting.id.as_u128() as u64,
                );
                let result = crate::transcription_adapter::transcribe_blocking(
                    &adapter,
                    getnotic_speech::TranscriptionRequest {
                        model: "realtime",
                        language: Some(settings.transcription_language.as_str())
                            .filter(|l| *l != "auto"),
                        vocabulary: None,
                        prior_context: None,
                    },
                    &path,
                )?;
                let chunks = result
                    .segments
                    .iter()
                    .enumerate()
                    .map(|(index, segment)| ChunkMetadata {
                        id: format!("remote-{index}"),
                        source: AttributionSource::Unknown,
                        start_ms: segment.start_ms,
                        end_ms: segment.end_ms,
                        provider: "getnotic".into(),
                        model: "realtime".into(),
                        detected_language: result.detected_language.clone(),
                        attempts: 1,
                        last_error: None,
                    })
                    .collect();
                let transcript = Transcript {
                    engine: "getnotic".into(),
                    chunks,
                    segments: result
                        .segments
                        .iter()
                        .map(|s| Segment {
                            start: s.start_ms as f64 / 1000.0,
                            end: s.end_ms as f64 / 1000.0,
                            speaker: if s.speaker.is_empty() {
                                "unknown".into()
                            } else {
                                s.speaker.clone()
                            },
                            text: s.text.clone(),
                            confidence: s.confidence_millis.map(|v| v as f64 / 1000.0),
                            timing_precision: None,
                            attribution: None,
                        })
                        .collect(),
                    ..Default::default()
                };
                library.save_transcript(&meeting, &transcript)?;
                library.mark_transcription_completed(meeting.id)?;
                library.reindex_meeting(&meeting)?;
                self.shared.emit(EngineEvent::LibraryChanged);
                if transcript.segments.is_empty() {
                    return Ok(Outcome::Done);
                }
            } else if !remote_selected {
                let requirements = self.models.meeting_requirements_for(&settings, false);
                if !self.models.ensure(&requirements, job.user_initiated)? {
                    return Ok(Outcome::WaitingForModels);
                }
                library.mark_job_started(meeting.id)?;
                attempt_started = true;
                self.stage(
                    &meeting,
                    Stage::PreparingModel("speech model".into()),
                    "Preparing transcription model",
                    None,
                );
                let audio = library.audio(&meeting);
                if audio.mic.is_none() && audio.system.is_none() {
                    anyhow::bail!("No recording available.");
                }
                let options = getnotic_speech::TranscribeOptions {
                    language: Some(settings.transcription_language.clone())
                        .filter(|l| l != "auto" && !l.is_empty()),
                    diarize: true,
                    microphone_is_user: settings.microphone_is_user,
                    vocabulary_prompt: Some(settings.transcription_prompt.clone())
                        .filter(|p| !p.trim().is_empty()),
                };
                self.stage(&meeting, Stage::Transcribing, "Transcribing", None);
                let model = match &settings.transcription_config.default {
                    getnotic_core::settings::TranscriptionProviderConfig::Local {
                        model, ..
                    } => model.clone(),
                    getnotic_core::settings::TranscriptionProviderConfig::Remote { .. } => {
                        anyhow::bail!(
                            "Remote transcription is only available through the realtime engine."
                        );
                    }
                };
                let transcribe_result = self
                    .shared
                    .speech
                    .with(&self.shared, &model, |transcriber| {
                        MeetingTranscriptionAdapter::transcribe_meeting(
                            transcriber,
                            audio.mic.as_deref(),
                            audio.system.as_deref(),
                            &options,
                            &mut |progress| {
                                self.yield_to_capture();
                                if self.stop.load(Ordering::Relaxed) {
                                    transcriber.cancel();
                                }
                                match progress {
                                    TranscribeProgress::Transcribing { fraction } => self.stage(
                                        &meeting,
                                        Stage::Transcribing,
                                        "Transcribing",
                                        Some(fraction),
                                    ),
                                    TranscribeProgress::IdentifyingSpeakers => self.stage(
                                        &meeting,
                                        Stage::IdentifyingSpeakers,
                                        "Separating speakers",
                                        None,
                                    ),
                                    _ => {}
                                }
                            },
                        )
                    })
                    .context("transcription");
                let mut transcript = match transcribe_result {
                    Ok(value) => value,
                    Err(error) if self.stop.load(Ordering::Relaxed) => return Err(error),
                    Err(error) => {
                        let mut failed = library.transcript(&meeting)?.unwrap_or_default();
                        let mut chunk = ChunkMetadata {
                            id: format!("local-{}", failed.chunks.len()),
                            source: AttributionSource::Unknown,
                            provider: "local".into(),
                            model: model.clone(),
                            ..Default::default()
                        };
                        chunk.failed(error.to_string());
                        failed.chunks.push(chunk);
                        library.save_transcript(&meeting, &failed)?;
                        return Err(error);
                    }
                };
                if meeting.is_merged_meeting() {
                    transcript = getnotic_core::merge::preserve_transcript_only_sources(
                        library.transcript(&meeting)?.as_ref(),
                        &library.meeting_dir(&meeting),
                        transcript,
                    )?;
                }
                if let Some(previous) = &previous_transcript {
                    crate::local_translation::carry_forward(previous, &mut transcript);
                }
                library.save_transcript(&meeting, &transcript)?;
                library.mark_transcription_completed(meeting.id)?;
                library.reindex_meeting(&meeting)?;
                self.shared.emit(EngineEvent::LibraryChanged);
                if transcript.segments.is_empty() {
                    return Ok(Outcome::Done);
                }
            }
        }

        crate::link_download::prepare_translation(library, &meeting, &settings)?;

        if job.summarize {
            let Some(transcript) = library.transcript(&meeting)? else {
                return Ok(Outcome::Done);
            };
            if transcript.segments.is_empty() {
                return Ok(Outcome::Done);
            }
            let requirements = self.models.think_requirements_for(&settings);
            if !self.models.ensure(&requirements, job.user_initiated)? {
                return Ok(Outcome::WaitingForModels);
            }
            if !attempt_started {
                library.mark_job_started(meeting.id)?;
                attempt_started = true;
            }
            self.yield_to_capture();
            self.stage(
                &meeting,
                Stage::PreparingModel("summary model".into()),
                "Preparing Think model",
                None,
            );
            let think = self.shared.think(&settings)?;
            self.stage(&meeting, Stage::Summarizing, "Writing notes", None);
            let user_notes = library.notes(&meeting)?;
            let notes = getnotic_ai::notes::generate_meeting_notes(
                &think,
                &meeting,
                &transcript,
                &user_notes,
                &settings,
                &mut |detail: &str| self.stage(&meeting, Stage::Summarizing, detail, None),
            )?;
            library.save_summary(&meeting, &notes.summary_markdown)?;
            library.save_outcomes(&meeting, &notes.outcomes)?;
            getnotic_core::library::write_json(
                &library.meeting_dir(&meeting).join("summary-claims.json"),
                &notes.claims,
            )?;
            // Notes match the transcript again (`MeetingAttributionArtifacts`).
            let _ = std::fs::remove_file(
                library
                    .meeting_dir(&meeting)
                    .join(getnotic_core::library::REFRESH_MARKER),
            );
            library.reindex_meeting(&meeting)?;
            if settings.semantic_search_enabled
                && self
                    .models
                    .missing(&self.models.embedding_requirements())
                    .is_empty()
                && let Err(err) =
                    getnotic_ai::embeddings::index_meeting(&self.shared.runtime, library, &meeting)
            {
                log::warn!("updating meaning search failed: {err:#}");
            }
        }
        if let Some(options) = library
            .transcript(&meeting)?
            .and_then(|t| t.local_translation)
            .filter(|o| !o.pending.is_empty())
        {
            let requirements = crate::models::translation_model_requirements(
                &settings.translation_model_id,
                &options.source_language,
                &options.target_language,
            );
            if !self.models.ensure(&requirements, job.user_initiated)? {
                return Ok(Outcome::WaitingForModels);
            }
            if !attempt_started {
                library.mark_job_started(meeting.id)?;
            }
            self.yield_to_capture();
            self.stage(
                &meeting,
                Stage::PreparingModel("translation model".into()),
                "Completing local translations",
                None,
            );
            crate::local_translation::finish_pending(
                self.shared.clone(),
                &meeting,
                self.stop.clone(),
            )?;
            library.reindex_meeting(&meeting)?;
            self.shared.emit(EngineEvent::LibraryChanged);
        }

        Ok(Outcome::Done)
    }
}

/// Yield between background inference calls, preserving the in-memory result.
pub(super) fn wait_for_capture(capture_active: &AtomicBool, stop: &AtomicBool) {
    if !capture_active.load(Ordering::Relaxed) {
        return;
    }
    log::info!("background processing paused: recording takes priority");
    while capture_active.load(Ordering::Relaxed) && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if !stop.load(Ordering::Relaxed) {
        log::info!("background processing resumed: recording finished");
    }
}

fn remote_audio(
    audio: getnotic_core::library::MeetingAudio,
) -> Result<(std::path::PathBuf, Option<tempfile::TempDir>)> {
    let (Some(mic), Some(system)) = (&audio.mic, &audio.system) else {
        return Ok((
            audio
                .mic
                .or(audio.system)
                .context("No recording audio track available")?,
            None,
        ));
    };
    let temp = tempfile::tempdir()?;
    let normalize = |path: &std::path::Path, name: &str| -> Result<std::path::PathBuf> {
        let reader = getnotic_audio::TrackReader::open(path)?;
        if reader.sample_rate() == getnotic_audio::SAMPLE_RATE {
            return Ok(path.to_owned());
        }
        let aligned = temp.path().join(name);
        anyhow::ensure!(
            getnotic_audio::splice_tracks(
                &[(Some(path), 0.0, reader.duration_seconds())],
                &aligned
            )? == [true],
            "Could not normalize recording track"
        );
        Ok(aligned)
    };
    let path = temp.path().join("mixed.wav");
    getnotic_audio::mix_recording_tracks(
        &normalize(mic, "mic.wav")?,
        &normalize(system, "system.wav")?,
        &path,
    )?;
    Ok((path, Some(temp)))
}

fn retry_status(next_attempt: u32, message: String) -> Stage {
    if next_attempt < MAX_AUTO_ATTEMPTS {
        Stage::Queued
    } else {
        Stage::Failed(message)
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_AUTO_ATTEMPTS, retry_status, wait_for_capture};
    use crate::Stage;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;

    #[test]
    fn deferred_retry_does_not_block_a_ready_note() {
        use super::*;
        let now = Instant::now();
        let retry = Job {
            meeting_id: Uuid::new_v4(),
            transcribe: true,
            summarize: false,
            user_initiated: false,
            attempts: 1,
            ready_at: Some(now + Duration::from_secs(2)),
        };
        let ready = Job {
            meeting_id: Uuid::new_v4(),
            ready_at: None,
            ..retry.clone()
        };
        let mut queue = VecDeque::from([retry.clone(), ready.clone()]);
        assert_eq!(
            pop_ready(&mut queue, now).unwrap().meeting_id,
            ready.meeting_id
        );
        assert!(pop_ready(&mut queue, now).is_none());
        assert_eq!(
            pop_ready(&mut queue, now + Duration::from_secs(2))
                .unwrap()
                .meeting_id,
            retry.meeting_id
        );
    }

    #[test]
    fn remote_audio_contains_both_tracks_and_keeps_the_originals() {
        use super::remote_audio;
        let fixture = tempfile::tempdir().unwrap();
        let mic = fixture.path().join("mic.wav");
        let system = fixture.path().join("system.wav");
        getnotic_audio::write_wav_16k(&mic, &vec![0.5; 16_000]).unwrap();
        let mut system_samples = vec![0.0; 16_000];
        system_samples.extend(vec![-0.5; 16_000]);
        getnotic_audio::write_wav_16k(&system, &system_samples).unwrap();
        let (mixed, temp) = remote_audio(getnotic_core::library::MeetingAudio {
            mic: Some(mic.clone()),
            system: Some(system.clone()),
        })
        .unwrap();
        let samples = getnotic_audio::read_mono_16k(&mixed).unwrap();
        assert_eq!(samples.len(), 32_000);
        assert!((samples[100] - 0.25).abs() < 0.01);
        assert!((samples[20_000] + 0.25).abs() < 0.01);
        drop(temp);
        assert!(!mixed.exists());
        assert!(mic.exists() && system.exists());
    }

    #[test]
    fn downloaded_note_resumes_without_model_downloads_and_prepares_legacy_translation() {
        use super::*;
        use getnotic_core::{Library, LibraryPaths, Settings};
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        let mut meeting = library
            .create_meeting(
                "subtitle note",
                crate::link_download::APP_NAME,
                chrono::Utc::now(),
            )
            .unwrap();
        meeting.ended_at = Some(chrono::Utc::now());
        library.save_meeting(&meeting).unwrap();
        library
            .save_transcript(
                &meeting,
                &Transcript {
                    segments: vec![Segment {
                        start: 1.0,
                        end: 2.0,
                        speaker: "unknown".into(),
                        text: "hello".into(),
                        confidence: None,
                        timing_precision: None,
                        attribution: None,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        library.enqueue_job(meeting.id, false, true, false).unwrap();
        library.mark_job_started(meeting.id).unwrap();
        // A missing model must not delete an existing summary.
        library.save_summary(&meeting, "existing summary").unwrap();
        let settings = Settings {
            live_translation: true,
            live_target_language: "zh".into(),
            transcription_language: "en".into(),
            summarizer_backend: getnotic_core::settings::SummarizerBackend::OpenAICompatible,
            openai_base_url: "https://must-not-be-contacted.invalid/v1".into(),
            ..Default::default()
        };
        let runtime = getnotic_ai::runtime::RuntimeManager::new(library.paths().clone(), &settings);
        let shared = Arc::new(Shared {
            library,
            runtime,
            settings: parking_lot::RwLock::new(settings),
            emit: Box::new(|_| {}),
            capture_active: false.into(),
            recording_active: false.into(),
            speech: Arc::new(crate::speech::SpeechCache::default()),
            background: Mutex::new(Vec::new()),
            shutting_down: false.into(),
        });
        let pipeline = Pipeline {
            inner: Arc::new(Inner {
                models: Models::new(shared.clone()),
                shared: shared.clone(),
                queue: Mutex::new(VecDeque::new()),
                signal: Condvar::new(),
                stop: Arc::new(false.into()),
            }),
        };
        pipeline.resume(meeting.id);
        pipeline.resume(meeting.id);
        assert_eq!(pipeline.inner.queue.lock().len(), 1);
        let job = pipeline.inner.queue.lock().pop_front().unwrap();
        assert!(!job.transcribe && job.summarize && !job.user_initiated);
        assert_eq!(job.attempts, 1);
        assert!(matches!(
            pipeline.inner.process(&job).unwrap(),
            Outcome::WaitingForModels
        ));
        let transcript = shared.library.transcript(&meeting).unwrap().unwrap();
        assert_eq!(transcript.local_translation.unwrap().pending.len(), 1);
        assert_eq!(
            shared.library.summary(&meeting).unwrap().as_deref(),
            Some("existing summary")
        );
        assert_eq!(shared.library.job(meeting.id).unwrap().unwrap().attempts, 1);
        // Waiting on a missing text model is not a lost/failed ASR job.
        assert_eq!(shared.library.pending_jobs().unwrap().len(), 1);
    }

    #[test]
    fn background_inference_waits_for_recording_and_resumes_or_stops() {
        for shutdown in [false, true] {
            let capture = Arc::new(AtomicBool::new(true));
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            let capture_worker = capture.clone();
            let stop_worker = stop.clone();
            let worker = std::thread::spawn(move || {
                tx.send("ready").unwrap();
                wait_for_capture(&capture_worker, &stop_worker);
                tx.send("finished").unwrap();
            });
            assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), "ready");
            assert!(matches!(
                rx.recv_timeout(Duration::from_millis(50)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            if shutdown {
                stop.store(true, Ordering::Relaxed);
            } else {
                capture.store(false, Ordering::Relaxed);
            }
            assert_eq!(rx.recv_timeout(Duration::from_secs(1)).unwrap(), "finished");
            worker.join().unwrap();
        }
    }

    #[test]
    fn only_exhausted_jobs_are_reported_as_failed() {
        assert_eq!(
            retry_status(MAX_AUTO_ATTEMPTS - 1, "retrying".into()),
            Stage::Queued
        );
        assert_eq!(
            retry_status(MAX_AUTO_ATTEMPTS, "terminal".into()),
            Stage::Failed("terminal".into())
        );
    }
}
