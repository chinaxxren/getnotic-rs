//! Starting and stopping meeting recordings (`RecordingController.swift`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context as _, Result};
use parking_lot::Mutex;

use crate::events::AudioSource;
use chrono::{DateTime, Utc};
use getnotic_audio::{Recorder, RecorderOptions};
use getnotic_core::model::{AttributionSource, ChunkMetadata, Segment, Transcript};
use getnotic_core::settings::{ModelSource, TranscriptionProviderConfig};
use getnotic_core::{Library, Meeting, Settings};
use uuid::Uuid;

use crate::pipeline::Pipeline;
use crate::realtime::{RealtimeEvent, RealtimeTranscriber};
use crate::{EngineEvent, LiveLine, LivePreview, LivePreviewState, RecordingUpdate, Shared};

pub struct Recording {
    shared: Arc<Shared>,
    pipeline: Pipeline,
    active: Arc<Mutex<Option<Active>>>,
}

struct Active {
    meeting: Meeting,
    recorder: Recorder,
    ticker_stop: Arc<AtomicBool>,
    ticker: Option<JoinHandle<()>>,
    realtime: Option<RealtimeTranscriber>,
    local_server: Option<crate::local_realtime::LocalServer>,
    remote_live: bool,
    realtime_segments: Arc<Mutex<Vec<getnotic_ai::getnotic_realtime::Transcription>>>,
    realtime_turns: Arc<Mutex<Vec<crate::live_segments::LiveSegment>>>,
    realtime_server_meeting: Arc<Mutex<Option<String>>>,
    realtime_session_uuid_received: Arc<AtomicBool>,
    realtime_paused: Arc<AtomicBool>,
    realtime_preview: Arc<Mutex<LivePreview>>,
}

/// What a recording is for (`MeetingDetectionContext`).
#[derive(Clone, Debug, Default)]
pub struct RecordingStart {
    pub title: Option<String>,
    pub app_name: Option<String>,
    pub audio_source: AudioSource,
}

impl Recording {
    pub fn new(shared: Arc<Shared>, pipeline: Pipeline) -> Self {
        Self {
            shared,
            pipeline,
            active: Arc::new(Mutex::new(None)),
        }
    }

    pub fn start(&self, request: RecordingStart) {
        if self.active.lock().is_some() {
            self.shared.message("GetNotic is already recording.");
            return;
        }
        if let Err(err) = self.try_start(request) {
            log::error!("could not start recording: {err:#}");
            self.shared
                .emit(EngineEvent::Recording(RecordingUpdate::Failed {
                    message: format!("Recording could not start: {err:#}"),
                }));
        }
    }

    fn try_start(&self, request: RecordingStart) -> Result<()> {
        let settings = self.shared.settings();
        let library = &self.shared.library;
        let title = request
            .title
            .clone()
            .unwrap_or_else(|| "New Note".to_string());
        let app_name = request.app_name.unwrap_or_else(|| "Recording".to_string());
        let meeting =
            library.create_meeting(&title, &app_name, getnotic_core::time::now_seconds())?;
        let realtime_preview = Arc::new(Mutex::new(LivePreview::default()));
        let realtime_segments = Arc::new(Mutex::new(Vec::new()));
        // Speaker turns built as the web client builds them
        // (`segmentState.ts`); the preview shows one line per turn and the
        // saved transcript keeps their translations.
        let realtime_turns = Arc::new(Mutex::new(Vec::<crate::live_segments::LiveSegment>::new()));
        // The server's meeting id, so the detail page can load its transcript.
        let realtime_server_meeting = Arc::new(Mutex::new(None::<String>));
        let realtime_session_uuid_received = Arc::new(AtomicBool::new(false));
        let realtime_paused = Arc::new(AtomicBool::new(false));
        // 选择模型 → 官方 streams to the GetNotic server; 本地 / 远程 never do.
        // Without a network (the system says so), skip the server and say why.
        let online = getnotic_platform::network::maybe_online();
        if settings.model_source.is_official() && !online {
            realtime_preview.lock().state =
                LivePreviewState::Failed("网络不可用，本次录音不会实时转录".into());
        }
        let login = (settings.model_source.is_official() && online)
            .then(crate::secrets::refresh_getnotic_login)
            .flatten();
        let remote_live = !settings.model_source.is_official()
            && matches!(
                settings.transcription_config.default,
                TranscriptionProviderConfig::Remote { .. }
            );
        let local_server = if crate::uses_local_realtime(&settings) || remote_live {
            match crate::local_realtime::LocalServer::start(
                self.shared.clone(),
                &settings,
                &meeting,
            ) {
                Ok(server) => Some(server),
                Err(err) => {
                    realtime_preview.lock().state = LivePreviewState::Failed(err.to_string());
                    None
                }
            }
        } else {
            None
        };
        // Endpoint selection is the only provider-specific client setup.
        let endpoint = login
            .map(|(token, user_id)| {
                (
                    getnotic_core::config::Config::global().websocket_url(),
                    token,
                    user_id,
                )
            })
            .or_else(|| {
                local_server
                    .as_ref()
                    .map(|server| (server.url.clone(), server.token.clone(), "local".into()))
            });
        let realtime = endpoint.and_then(|(websocket_url, token, user_id)| {
            let preview = realtime_preview.clone();
            let segments = realtime_segments.clone();
            let turns = realtime_turns.clone();
            let server_meeting = realtime_server_meeting.clone();
            let session_uuid_received_event = realtime_session_uuid_received.clone();
            let paused = realtime_paused.clone();
            let event_sink = self.shared.clone();
            let config = getnotic_ai::getnotic_realtime::GetNoticConfig {
                websocket_url,
                bearer_token: token,
                user_id,
                // The live page's language pair, as the web client sends
                // `language_hints`: the target only while translating.
                language: Some(settings.live_source_language.clone())
                    .filter(|v| !v.trim().is_empty())
                    .or_else(|| Some(settings.transcription_language.clone()).filter(|v| v != "auto" && !v.is_empty())),
                target_language: Some(settings.live_target_language.clone())
                    .filter(|v| settings.live_translation && !v.trim().is_empty()),
                sample_rate: 16_000,
                channels: 1,
                format: "pcm_s16le".into(),
                session_uuid: None,
            };
            // The web page times lines from when 开始 was pressed
            // (`sessionStartedAtMs = Date.now()`, `formatRelativeTimeLabel`).
            let started_ms = chrono::Utc::now().timestamp_millis() as f64;
            match RealtimeTranscriber::start(config, meeting.id.as_u128() as u64, settings.model_source.is_official(), move |event| {
                match event {
                    RealtimeEvent::Started => {
                        if paused.load(Ordering::Acquire) {
                            log::error!("live transcript protocol error: received started while resuming; expected resumed");
                            return;
                        }
                        paused.store(false, Ordering::Release);
                        let mut state = preview.lock();
                        state.state = LivePreviewState::Running;
                        state.status = None;
                        log::info!("live transcript state=Running after server start confirmation");
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    RealtimeEvent::Resumed => {
                        paused.store(false, Ordering::Release);
                        let mut state = preview.lock();
                        state.state = LivePreviewState::Running;
                        state.status = None;
                        log::info!("live transcript state=Running after server resume confirmation");
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    RealtimeEvent::ServerMeeting(id) => {
                        log::info!("live transcript server meeting id received");
                        *server_meeting.lock() = Some(id.clone());
                        let mut state = preview.lock();
                        state.server_meeting_id = Some(id);
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    RealtimeEvent::SessionUuidReceived => {
                        session_uuid_received_event.store(true, Ordering::Release);
                        return;
                    }
                    RealtimeEvent::Warning(message) => {
                        let mut state = preview.lock();
                        state.status = Some(message);
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    RealtimeEvent::SlowConnection(slow) => {
                        let mut state = preview.lock();
                        state.slow_connection = slow;
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    RealtimeEvent::Error(message) => {
                        log::error!("live transcript failed: {message}");
                        let mut state = preview.lock();
                        state.state = LivePreviewState::Failed(message);
                        event_sink.emit(EngineEvent::LivePreview(state.clone()));
                        return;
                    }
                    _ => {}
                }
                let mut state = preview.lock();
                match event {
                    RealtimeEvent::Interim(mut transcription)
                    | RealtimeEvent::Final(mut transcription) => {
                        // The server may leave `start_time` at 0 and send a
                        // wall-clock `timestamp` instead.
                        if transcription.start_time <= 0.0
                            && let Some(ms) = transcription.timestamp_ms()
                        {
                            transcription.start_time = ((ms - started_ms) / 1000.0).max(0.0);
                        }
                        // `text` is new settled text; keep it for the saved transcript.
                        if transcription.translation_status != "translation"
                            && !transcription.text.trim().is_empty()
                        {
                            segments.lock().push(transcription.clone());
                        }
                        let timestamp = transcription.timestamp_ms();
                        let mut turns = turns.lock();
                        let apply = if transcription.model == crate::r2t2::local::ID && transcription.provider == "local" && transcription.translation_status != "translation" {
                            crate::live_segments::apply_r2t2
                        } else {
                            crate::live_segments::apply
                        };
                        apply(
                            &mut turns,
                            &crate::live_segments::LiveMessage {
                                speaker: transcription.speaker,
                                text: transcription.text,
                                temp: transcription.temp,
                                language: transcription.language,
                                translation_status: transcription.translation_status,
                                time: transcription.start_time,
                                utterance_id: transcription.utterance_id,
                                timestamp,
                                is_final: transcription.is_final,
                            },
                        );
                        state.lines = turns
                            .iter()
                            .skip(turns.len().saturating_sub(400))
                            .map(|turn| LiveLine {
                                time: turn.time,
                                text: turn.display_text(),
                                speaker: turn.speaker.clone(),
                                translation: turn.display_translation(),
                                live: !turn.completed,
                            })
                            .collect();
                    }
                    RealtimeEvent::Started | RealtimeEvent::Resumed | RealtimeEvent::ServerMeeting(_) | RealtimeEvent::SessionUuidReceived | RealtimeEvent::Error(_) | RealtimeEvent::Warning(_) | RealtimeEvent::SlowConnection(_) => unreachable!(),
                }
                event_sink.emit(EngineEvent::LivePreview(state.clone()));
            }) {
                Ok(value) => Some(value),
                Err(err) => {
                    log::warn!("GetNotic real-time transcription unavailable: {err:#}");
                    None
                }
            }
        });
        let options = RecorderOptions {
            mic_device: Some(settings.microphone_device.clone()).filter(|d| !d.is_empty()),
            capture_system: matches!(
                request.audio_source,
                AudioSource::System | AudioSource::Both
            ),
            capture_microphone: !matches!(request.audio_source, AudioSource::System),
            realtime_tx: realtime.as_ref().map(|v| v.sender()),
            pause_gate: realtime.as_ref().map(|_| realtime_paused.clone()),
        };
        let recorder = match Recorder::start(&library.meeting_dir(&meeting), options) {
            Ok(recorder) => recorder,
            Err(err) => {
                let _ = library.delete_meeting(&meeting);
                return Err(err).context("opening the microphone");
            }
        };
        let has_system_audio = recorder.has_system_audio();
        let ticker_stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let active = self.active.clone();
            let shared = self.shared.clone();
            let stop = ticker_stop.clone();
            std::thread::Builder::new()
                .name("getnotic-recording-levels".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        if let Some(active) = active.lock().as_ref() {
                            let levels = active.recorder.levels();
                            let status = active.recorder.status();
                            shared.emit(EngineEvent::Recording(RecordingUpdate::Levels {
                                mic: levels.mic,
                                system: levels.system,
                                mic_status: status.mic.label().to_string(),
                                system_status: status.system.label().to_string(),
                                elapsed_seconds: active.recorder.elapsed().as_secs_f64(),
                            }));
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                })?
        };
        self.shared.capture_active.store(true, Ordering::Relaxed);
        self.shared.recording_active.store(true, Ordering::Relaxed);
        self.shared
            .emit(EngineEvent::Recording(RecordingUpdate::Started {
                meeting: meeting.clone(),
                has_system_audio,
            }));
        self.shared.emit(EngineEvent::LibraryChanged);
        *self.active.lock() = Some(Active {
            meeting,
            recorder,
            ticker_stop,
            ticker: Some(ticker),
            realtime,
            local_server,
            remote_live,
            realtime_segments,
            realtime_turns,
            realtime_server_meeting,
            realtime_session_uuid_received,
            realtime_paused,
            realtime_preview,
        });
        let initial_preview = self
            .active
            .lock()
            .as_ref()
            .map(|active| active.realtime_preview.lock().clone());
        if let Some(preview) = initial_preview {
            log::info!("live transcript session started");
            self.shared.emit(EngineEvent::LivePreview(preview));
        }
        Ok(())
    }

    pub fn stop(&self) {
        self.finish(true);
    }

    pub fn pause(&self) -> bool {
        if let Some(active) = self.active.lock().as_ref() {
            log::info!(
                "recording pause: meeting={} realtime_available={}",
                active.meeting.short_id(),
                active.realtime.is_some()
            );
            active.realtime_paused.store(true, Ordering::Release);
            if let Some(realtime) = &active.realtime {
                let mut preview = active.realtime_preview.lock();
                preview.state = LivePreviewState::Paused;
                preview.status = None;
                preview.working = false;
                self.shared.emit(EngineEvent::LivePreview(preview.clone()));
                log::info!("recording pause: UI state published as Paused");
                active.recorder.pause();
                realtime.pause();
                log::info!("recording pause: recorder gate closed and realtime pause queued");
                return true;
            }
            active.recorder.pause();
            return false;
        }
        false
    }

    pub fn resume(&self) -> bool {
        if let Some(active) = self.active.lock().as_ref() {
            log::info!(
                "recording resume: meeting={} realtime_available={}",
                active.meeting.short_id(),
                active.realtime.is_some()
            );
            if let Some(realtime) = &active.realtime {
                if !active.realtime_paused.load(Ordering::Acquire) {
                    log::info!("recording resume: ignored because live session is not paused");
                    return true;
                }
                realtime.resume();
                return true;
            }
            active.realtime_paused.store(false, Ordering::Release);
            active.recorder.resume();
            return false;
        }
        false
    }

    /// On quit: save what was recorded and leave processing for the next launch.
    pub fn stop_for_shutdown(&self) {
        self.finish(false);
    }

    fn finish(&self, process_now: bool) {
        let Some(mut active) = self.active.lock().take() else {
            return;
        };
        active.ticker_stop.store(true, Ordering::Relaxed);
        if let Some(ticker) = active.ticker.take() {
            let _ = ticker.join();
        }
        self.shared.recording_active.store(false, Ordering::Relaxed);
        self.shared.capture_active.store(false, Ordering::Relaxed);
        let recording_result = active.recorder.stop();
        let mut realtime_complete = false;
        if let Some(realtime) = active.realtime.take() {
            match realtime.stop() {
                Ok(confirmed) => realtime_complete = confirmed,
                Err(err) => log::warn!("Real-time transcription stop failed: {err:#}"),
            }
            *active.realtime_preview.lock() = crate::LivePreview::default();
            self.shared.emit(EngineEvent::LivePreview(
                active.realtime_preview.lock().clone(),
            ));
        }
        let local_transcript = active.local_server.as_ref().map(|server| server.finish());
        let mut meeting = active.meeting;
        let library = &self.shared.library;
        let realtime_segments = active.realtime_segments.lock().clone();
        let translations = turn_translations(&active.realtime_turns.lock());
        let warnings = match recording_result {
            Ok(result) => {
                meeting.has_system_track = result.has_system_audio && result.system.is_some();
                meeting.recorded_duration = Some(result.mic_seconds.max(result.system_seconds));
                result.warnings
            }
            Err(err) => vec![format!("Saving the recording reported an error: {err:#}")],
        };
        meeting.ended_at = Some(getnotic_core::time::now_seconds());
        if let Some(id) = active.realtime_server_meeting.lock().clone() {
            meeting.set_getnotic_meeting_id(&id);
        }
        let manual_notes = library.notes(&meeting).unwrap_or_default();
        if let (Some(server_id), Some(token)) = (
            meeting.getnotic_meeting_id(),
            crate::secrets::getnotic_token(),
        ) {
            let client = getnotic_ai::getnotic_api::GetNoticApi::new(
                getnotic_core::config::Config::global().base_url(),
                token,
            );
            if let Err(err) = client.save_manual_note(&server_id, &manual_notes) {
                log::warn!("could not sync manual notes to GetNotic meeting: {err:#}");
            }
        }
        log::info!(
            "recording finalized local={} official_meeting={} realtime_segments={}",
            meeting.short_id(),
            meeting.getnotic_meeting_id().is_some(),
            realtime_segments.len()
        );
        if let Err(err) = library.save_meeting(&meeting) {
            self.shared
                .error(format!("Could not save the recording details: {err:#}"));
        }
        if let Err(err) = library.reindex_meeting(&meeting) {
            log::warn!("indexing the new meeting failed: {err:#}");
        }
        let local_complete = realtime_complete
            && !warnings
                .iter()
                .any(|warning| warning.starts_with("Real-time"));
        // A saved live transcript is the transcript: re-transcribing would
        // replace it; only unfinished translation and summary work is queued.
        let mut realtime_saved = false;
        let local_session = active.local_server.is_some();
        let remote_has_text = local_transcript
            .as_ref()
            .is_some_and(|t| !t.segments.is_empty());
        let mut pending_translation = false;
        if let Some(transcript) = local_transcript {
            pending_translation = transcript
                .local_translation
                .as_ref()
                .is_some_and(|o| !o.pending.is_empty());
            match library.checkpoint_transcript(&meeting, &transcript) {
                Ok(()) => {
                    realtime_saved = local_complete;
                    if local_complete || (active.remote_live && remote_has_text) {
                        let _ = library.mark_transcription_completed(meeting.id);
                    }
                    let _ = library.reindex_meeting(&meeting);
                }
                Err(err) => self
                    .shared
                    .error(format!("Could not save the local transcript: {err:#}")),
            }
        }
        if !local_session && !realtime_segments.is_empty() {
            let chunks = realtime_segments
                .iter()
                .enumerate()
                .map(|(index, segment)| ChunkMetadata {
                    id: format!("realtime-{index}"),
                    source: AttributionSource::Unknown,
                    start_ms: (segment.start_time.max(0.0) * 1000.0) as u64,
                    end_ms: (segment.end_time.max(segment.start_time).max(0.0) * 1000.0) as u64,
                    provider: segment.provider.clone(),
                    model: segment.model.clone(),
                    detected_language: segment.detected_language.clone(),
                    attempts: 1,
                    last_error: None,
                })
                .collect();
            let transcript = Transcript {
                engine: "websocket-realtime".into(),
                chunks,
                segments: realtime_segments
                    .into_iter()
                    .map(|segment| Segment {
                        start: segment.start_time,
                        end: segment.end_time.max(segment.start_time),
                        speaker: if segment.speaker.trim().is_empty() {
                            "unknown".into()
                        } else {
                            segment.speaker
                        },
                        text: segment.text,
                        confidence: (segment.confidence > 0.0).then_some(segment.confidence),
                        timing_precision: None,
                        attribution: None,
                    })
                    .collect(),
                translations,
                ..Default::default()
            };
            if let Err(err) = library.save_transcript(&meeting, &transcript) {
                log::warn!("could not save GetNotic real-time transcript: {err:#}");
            } else {
                realtime_saved = true;
                let _ = library.mark_transcription_completed(meeting.id);
                let _ = library.reindex_meeting(&meeting);
            }
        }
        // Publish after transcript persistence and retention cleanup, so the UI
        // cannot open a player using an audio path we are about to remove.
        self.shared
            .emit(EngineEvent::Recording(RecordingUpdate::Stopped {
                meeting_id: meeting.id,
                session_uuid_received: active
                    .realtime_session_uuid_received
                    .load(Ordering::Acquire),
                warnings,
            }));
        self.shared.emit(EngineEvent::LibraryChanged);
        let settings = self.shared.settings();
        // The GetNotic server transcribes, summarizes and draws the mind map
        // of the meetings it recorded; the local pipeline leaves them alone.
        if meeting.getnotic_meeting_id().is_some() {
            return;
        }
        // A local socket failure or dropped capture buffer keeps the WAV fallback.
        let local_realtime = settings.model_source == ModelSource::Local
            && matches!(
                settings.transcription_config.default,
                TranscriptionProviderConfig::Local { .. }
            );
        let transcribe =
            !active.remote_live && (settings.auto_transcribe || local_realtime) && !realtime_saved;
        let summarize = settings.auto_summarize && (!active.remote_live || remote_has_text);
        if transcribe || summarize || pending_translation {
            if process_now {
                self.pipeline
                    .enqueue(meeting.id, transcribe, summarize, false);
            } else if let Err(err) = library.enqueue_job(meeting.id, transcribe, summarize, false) {
                log::warn!("could not queue the recording for the next launch: {err:#}");
            }
        } else if local_session {
            let _ = library.mark_job_completed(meeting.id);
        }
    }
}

/// Closes recordings a crash or power loss left open. Their `meta.json` has no
/// `endedAt`, so they would stay "recording" for good: processing skips live
/// meetings and the player refuses them. As the macOS app does when it loads
/// a library, each one ends at its audio's last write, or where its longest
/// track ends if that is later, once the WAV headers are repaired; then it is
/// queued the way a stopped recording is.
///
/// Call only while holding the library's single-instance lock and before the
/// engine starts, so a recording that is still running is never closed.
/// Returns the meetings it closed.
pub fn recover_unfinished_recordings(library: &Library, settings: &Settings) -> Vec<Uuid> {
    if library.is_read_only() {
        return Vec::new();
    }
    let meetings = match library.list_meetings() {
        Ok(meetings) => meetings,
        Err(err) => {
            log::warn!("could not look for unfinished recordings: {err:#}");
            return Vec::new();
        }
    };
    let mut recovered = Vec::new();
    for mut meeting in meetings.into_iter().filter(Meeting::is_live) {
        let audio = library.audio(&meeting);
        let mut last_write: Option<DateTime<Utc>> = None;
        let mut longest = 0.0f64;
        let mut system_seconds = 0.0f64;
        for (path, system) in [(audio.mic, false), (audio.system, true)] {
            let Some(path) = path else { continue };
            // Before the repair, which writes to the file.
            let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
                continue;
            };
            last_write = last_write.max(Some(DateTime::<Utc>::from(modified)));
            let wav = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
            if wav && let Err(err) = getnotic_audio::repair_wav(&path) {
                log::warn!("could not repair {}: {err}", path.display());
                continue;
            }
            let seconds = getnotic_audio::duration_seconds(&path).unwrap_or(0.0);
            longest = longest.max(seconds);
            if system {
                system_seconds = seconds;
            }
        }
        let audio_end =
            meeting.started_at + chrono::Duration::milliseconds((longest * 1000.0).round() as i64);
        meeting.ended_at = Some(
            last_write
                .map_or(audio_end, |write| write.max(audio_end))
                .max(meeting.started_at),
        );
        meeting.has_system_track = system_seconds > 0.0;
        if longest > 0.0 {
            meeting.recorded_duration = Some(longest);
        }
        if let Err(err) = library.save_meeting(&meeting) {
            log::warn!(
                "could not close the unfinished recording {}: {err:#}",
                meeting.id
            );
            continue;
        }
        if let Err(err) = library.reindex_meeting(&meeting) {
            log::warn!("indexing the recovered recording failed: {err:#}");
        }
        log::info!(
            "closed recording {} that an earlier run left open ({longest:.1} s of audio)",
            meeting.id
        );
        let checkpoint = library.transcript(&meeting).ok().flatten();
        let remote_live = checkpoint.as_ref().is_some_and(|t| {
            matches!(
                t.engine.as_str(),
                crate::deepgram::ENGINE | crate::groq::ENGINE
            )
        });
        let local_checkpoint = checkpoint
            .as_ref()
            .is_some_and(|t| t.local_asr_model.is_some());
        let pending = remote_live
            && checkpoint
                .as_ref()
                .and_then(|t| t.local_translation.as_ref())
                .is_some_and(|translation| !translation.pending.is_empty());
        let transcribe = !remote_live && (settings.auto_transcribe || local_checkpoint);
        if longest > 0.0
            && (transcribe || settings.auto_summarize || pending)
            && let Err(err) =
                library.enqueue_job(meeting.id, transcribe, settings.auto_summarize, false)
        {
            log::warn!("could not queue the recovered recording: {err:#}");
        }
        recovered.push(meeting.id);
    }
    recovered
}

/// The translations of the live speaker turns, for `transcript.json`.
fn turn_translations(
    turns: &[crate::live_segments::LiveSegment],
) -> Vec<getnotic_core::model::TurnTranslation> {
    turns
        .iter()
        .filter_map(|turn| {
            let text = turn.display_translation();
            let text = text.trim();
            (!text.is_empty()).then(|| getnotic_core::model::TurnTranslation {
                start: turn.time,
                speaker: if turn.speaker.trim().is_empty() {
                    "unknown".into()
                } else {
                    turn.speaker.clone()
                },
                text: text.to_string(),
                language: if turn.translation_language.is_empty() {
                    turn.language.clone()
                } else {
                    turn.translation_language.clone()
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use getnotic_core::LibraryPaths;

    #[test]
    fn only_translated_turns_are_saved() {
        let turns = vec![
            crate::live_segments::LiveSegment {
                speaker: "1".into(),
                time: 2.0,
                settled: "你好".into(),
                translation: "Hello".into(),
                language: "zh".into(),
                translation_language: "en".into(),
                ..Default::default()
            },
            crate::live_segments::LiveSegment {
                speaker: String::new(),
                time: 5.0,
                settled: "没有翻译".into(),
                ..Default::default()
            },
        ];
        let saved = turn_translations(&turns);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].start, 2.0);
        assert_eq!(saved[0].speaker, "1");
        assert_eq!(saved[0].text, "Hello");
        assert_eq!(saved[0].language, "en");
    }

    /// A meeting whose recording stopped without `finish`: no `endedAt`, and
    /// WAV headers that still say the files are empty, as after a crash.
    fn crashed_recording(library: &Library, seconds: f64, system: bool) -> Meeting {
        let started = getnotic_core::time::now_seconds() - chrono::Duration::seconds(600);
        let meeting = library
            .create_meeting("Manual recording", "Recording", started)
            .unwrap();
        let folder = library.meeting_dir(&meeting);
        let samples = vec![0.25f32; (seconds * 16_000.0) as usize];
        let mut tracks = vec![getnotic_audio::MIC_FILE];
        if system {
            tracks.push(getnotic_audio::SYSTEM_FILE);
        }
        for track in tracks {
            let path = folder.join(track);
            getnotic_audio::write_wav_16k(&path, &samples).unwrap();
            // The writer had not updated the RIFF and data sizes yet.
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[4..8].copy_from_slice(&36u32.to_le_bytes());
            bytes[40..44].copy_from_slice(&0u32.to_le_bytes());
            std::fs::write(&path, bytes).unwrap();
        }
        meeting
    }

    fn library() -> (tempfile::TempDir, Library) {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(dir.path())).unwrap();
        (dir, library)
    }

    #[test]
    fn crash_recovery_finishes_local_audio_even_when_auto_transcribe_is_off() {
        let (_dir, library) = library();
        let meeting = crashed_recording(&library, 1.0, false);
        library
            .save_transcript(
                &meeting,
                &Transcript {
                    local_asr_model: Some("local-model".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        library.enqueue_job(meeting.id, true, false, false).unwrap();
        let settings = Settings {
            auto_transcribe: false,
            auto_summarize: true,
            ..Default::default()
        };
        assert_eq!(
            recover_unfinished_recordings(&library, &settings),
            vec![meeting.id]
        );
        assert!(library.pending_jobs().unwrap()[0].transcribe);
    }

    #[test]
    fn crash_recovery_preserves_deepgram_transcript_without_retranscribing() {
        let (_dir, library) = library();
        let meeting = crashed_recording(&library, 1.0, false);
        let transcript = Transcript {
            engine: crate::deepgram::ENGINE.into(),
            ..Default::default()
        };
        library.save_transcript(&meeting, &transcript).unwrap();
        let settings = Settings {
            auto_transcribe: true,
            auto_summarize: true,
            ..Default::default()
        };
        assert_eq!(
            recover_unfinished_recordings(&library, &settings),
            vec![meeting.id]
        );
        let jobs = library.pending_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert!(!jobs[0].transcribe && jobs[0].summarize);
    }

    #[test]
    fn closes_a_recording_left_open_and_queues_it() {
        let (_dir, library) = library();
        let meeting = crashed_recording(&library, 2.5, true);
        let settings = Settings {
            auto_transcribe: true,
            auto_summarize: true,
            ..Settings::default()
        };

        assert_eq!(
            recover_unfinished_recordings(&library, &settings),
            vec![meeting.id]
        );

        let closed = library.meeting(meeting.id).unwrap().unwrap();
        assert!(!closed.is_live());
        // The files were written just now, long after the meeting started.
        let ended = closed.ended_at.unwrap();
        assert!(ended >= meeting.started_at + chrono::Duration::milliseconds(2_500));
        assert!(closed.has_system_track);
        assert_eq!(closed.recorded_duration, Some(2.5));
        let mic = library.meeting_dir(&meeting).join(getnotic_audio::MIC_FILE);
        assert_eq!(getnotic_audio::duration_seconds(&mic).unwrap(), 2.5);
        let jobs = library.pending_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].meeting_id, meeting.id);
        assert!(jobs[0].transcribe && jobs[0].summarize);

        // Nothing is left to close the next time.
        assert!(recover_unfinished_recordings(&library, &settings).is_empty());
        assert_eq!(library.pending_jobs().unwrap().len(), 1);
    }

    #[test]
    fn a_recording_without_audio_is_closed_but_not_queued() {
        let (_dir, library) = library();
        let started = getnotic_core::time::now_seconds() - chrono::Duration::seconds(60);
        let meeting = library
            .create_meeting("Manual recording", "Recording", started)
            .unwrap();
        let settings = Settings {
            auto_transcribe: true,
            ..Settings::default()
        };

        assert_eq!(
            recover_unfinished_recordings(&library, &settings),
            vec![meeting.id]
        );

        let closed = library.meeting(meeting.id).unwrap().unwrap();
        assert_eq!(closed.ended_at, Some(meeting.started_at));
        assert!(!closed.has_system_track);
        assert!(library.pending_jobs().unwrap().is_empty());
    }

    #[test]
    fn finished_meetings_are_left_alone() {
        let (_dir, library) = library();
        let mut meeting = crashed_recording(&library, 1.0, false);
        let ended = meeting.started_at + chrono::Duration::seconds(30);
        meeting.ended_at = Some(ended);
        library.save_meeting(&meeting).unwrap();

        assert!(recover_unfinished_recordings(&library, &Settings::default()).is_empty());
        assert_eq!(
            library.meeting(meeting.id).unwrap().unwrap().ended_at,
            Some(ended)
        );
    }
}
