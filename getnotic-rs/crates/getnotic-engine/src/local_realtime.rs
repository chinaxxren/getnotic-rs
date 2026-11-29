//! Rust loopback endpoint implementing the same protocol as the official service.
//! Capture, transport, segment reduction and rendering are owned by the shared client.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use anyhow::Context as _;
use anyhow::{Result, bail, ensure};
use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use getnotic_core::model::{
    AttributionSource, ChunkMetadata, LocalTranslation, PendingTranslation, Segment,
    TurnTranslation,
};
use getnotic_core::{Meeting, Settings, Transcript};
use getnotic_speech::{RawSegment, StreamingUpdate};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};

#[cfg(test)]
use crate::local_translation::Translate;
use crate::local_translation::{self, PrepareTranslation};
use crate::{Shared, models::Models};

const RATE: usize = 16_000;
const MAX_FRAME: usize = getnotic_audio::REALTIME_CHUNK_FRAMES * 2;
const POLL: Duration = Duration::from_millis(20);
type Recognize = Box<dyn FnMut(&[f32]) -> Result<Vec<RawSegment>> + Send>;
type PrepareRecognition = Box<dyn FnOnce() -> Result<Recognizer> + Send>;
enum Recognizer {
    Groq {
        client: crate::groq::Client,
        english: bool,
    },
    Deepgram {
        base: String,
        model: String,
        key: String,
        stream: Option<crate::deepgram::Stream>,
        offset: usize,
        speaker_base: u64,
        next_speaker_base: u64,
    },
    Batch(Recognize),
    Streaming(Box<dyn FnMut(&[f32], bool) -> Result<Option<StreamingUpdate>> + Send>),
    #[cfg(target_os = "macos")]
    Apple(AppleRecognizer),
}
const AUDIO_CAPACITY: usize = 30 * RATE;
const TRANSLATION_DRAIN: Duration = Duration::from_secs(2);

/// Only numeric telemetry; never audio, transcript text, or credentials.
#[derive(Default, Debug)]
struct Metrics {
    first_audio: Option<Instant>,
    queued_frames: usize,
    peak_queued_frames: usize,
    audio_frames: usize,
    asr_calls: usize,
    asr_seconds: f64,
    recent_asr_seconds: std::collections::VecDeque<f64>,
    peak_pending_translation: usize,
}
impl Metrics {
    fn decoded(&mut self, elapsed: Duration) {
        self.asr_calls += 1;
        self.asr_seconds += elapsed.as_secs_f64();
        self.recent_asr_seconds.push_back(elapsed.as_secs_f64());
        if self.recent_asr_seconds.len() > 256 {
            self.recent_asr_seconds.pop_front();
        }
    }
    fn report(&self) -> Value {
        let mut calls: Vec<_> = self.recent_asr_seconds.iter().copied().collect();
        calls.sort_by(f64::total_cmp);
        let p95 = calls
            .get((calls.len() * 95).div_ceil(100).saturating_sub(1))
            .copied();
        let audio_seconds = self.audio_frames as f64 / RATE as f64;
        json!({"audio_seconds":audio_seconds, "session_elapsed_seconds":self.first_audio.map(|t| t.elapsed().as_secs_f64()), "asr_calls":self.asr_calls,
            "asr_seconds":self.asr_seconds, "asr_rtf":(audio_seconds > 0.0).then(|| self.asr_seconds / audio_seconds),
            "recent_asr_call_p95_seconds":p95, "peak_audio_queue_seconds":self.peak_queued_frames as f64 / RATE as f64,
            "peak_pending_translation":self.peak_pending_translation})
    }
}

type SaveCheckpoint = Box<dyn Fn(&Transcript) -> Result<()> + Send + Sync>;
struct Journal {
    transcript: Mutex<Transcript>,
    closed: AtomicBool,
    save: Option<SaveCheckpoint>,
}
impl Journal {
    fn new(model: &str, options: Option<LocalTranslation>, save: Option<SaveCheckpoint>) -> Self {
        Self {
            transcript: Mutex::new(Transcript {
                engine: "websocket-realtime".into(),
                local_asr_model: Some(model.into()),
                local_translation: options,
                ..Default::default()
            }),
            closed: false.into(),
            save,
        }
    }
    fn update(&self, apply: impl FnOnce(&mut Transcript)) -> Result<()> {
        let mut transcript = self.transcript.lock();
        ensure!(!self.closed.load(Ordering::Relaxed), "Local session closed");
        apply(&mut transcript);
        if let Some(save) = &self.save {
            save(&transcript)?;
        }
        Ok(())
    }
    fn pending(&self) -> Option<PendingTranslation> {
        self.transcript
            .lock()
            .local_translation
            .as_ref()?
            .pending
            .first()
            .cloned()
    }
    fn close(&self) -> Transcript {
        let transcript = self.transcript.lock();
        self.closed.store(true, Ordering::Relaxed);
        transcript.clone()
    }
}

pub(super) struct LocalServer {
    pub url: String,
    pub token: String,
    cancelled: Arc<AtomicBool>,
    translation_cancel: Arc<AtomicBool>,
    journal: Arc<Journal>,
    metrics: Arc<Mutex<Metrics>>,
}

impl LocalServer {
    pub fn start(shared: Arc<Shared>, settings: &Settings, meeting: &Meeting) -> Result<Self> {
        use getnotic_core::settings::{RemoteTranscriptionProvider, TranscriptionProviderConfig};
        if let TranscriptionProviderConfig::Remote {
            provider,
            model,
            base_url,
        } = &settings.transcription_config.default
        {
            let groq = *provider == RemoteTranscriptionProvider::GroqLive;
            if groq {
                crate::groq::validate_settings(base_url, model)?;
            } else {
                ensure!(
                    *provider == RemoteTranscriptionProvider::DeepgramLive,
                    "Save live transcription settings to enable streaming"
                );
                crate::deepgram::validate_settings(base_url, model)?;
            }
            let key = crate::secrets::live_provider_key(*provider, base_url).ok_or_else(|| {
                anyhow::anyhow!("Enter your live transcription API key in Settings → Models")
            })?;
            let english = crate::groq::translates_live(settings);
            let options = if english {
                None
            } else {
                local_translation::options(settings)
            };
            let translate = options.as_ref().map(|options| {
                local_translation::prepare(shared.clone(), settings.clone(), options)
            });
            let meeting = meeting.clone();
            let journal = Arc::new(Journal::new(
                model,
                options,
                Some(Box::new(move |transcript| {
                    shared.library.checkpoint_transcript(&meeting, transcript)
                })),
            ));
            journal.transcript.lock().local_asr_model = None;
            journal.transcript.lock().engine = if groq {
                crate::groq::ENGINE
            } else {
                crate::deepgram::ENGINE
            }
            .into();
            let base = base_url.clone();
            let speech_model = model.clone();
            return Self::start_prepared(
                Box::new(move || {
                    if groq {
                        return Ok(Recognizer::Groq {
                            client: crate::groq::Client::new(&base, &speech_model, key)?,
                            english,
                        });
                    }
                    Ok(Recognizer::Deepgram {
                        base,
                        model: speech_model,
                        key,
                        stream: None,
                        offset: 0,
                        speaker_base: 0,
                        next_speaker_base: 0,
                    })
                }),
                translate,
                model.clone(),
                settings.live_source_language.clone(),
                settings.live_target_language.clone(),
                Arc::new(AtomicBool::new(false)),
                journal,
            );
        }
        let models = Models::new(shared.clone());
        ensure!(
            models
                .missing(&models.transcription_requirements())
                .is_empty(),
            "Install the local speech model in Settings → Models"
        );
        let getnotic_core::settings::TranscriptionProviderConfig::Local { model, .. } =
            &settings.transcription_config.default
        else {
            bail!("Local live transcription requires a local model");
        };
        let r2t2 = settings.r2t2_live_transcription;
        let lfm3 = settings.lfm3_live_transcription;
        let apple = settings.apple_live_transcription;
        let model = if lfm3 {
            crate::lfm3::ID.into()
        } else if r2t2 {
            crate::r2t2::local::ID.into()
        } else if apple {
            crate::APPLE_SPEECH.into()
        } else {
            model.clone()
        };
        let language = settings.live_source_language.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let options = local_translation::options(settings);
        let translate = options
            .as_ref()
            .map(|options| local_translation::prepare(shared.clone(), settings.clone(), options));
        let speech_shared = shared.clone();
        let speech_model = model.clone();
        let speech_language = Some(language.clone()).filter(|s| !s.is_empty() && s != "auto");
        let vocabulary = settings.transcription_prompt.clone();
        let cancel = cancelled.clone();
        let saved_meeting = meeting.clone();
        let save_shared = shared.clone();
        let journal = Arc::new(Journal::new(
            &model,
            options,
            Some(Box::new(move |transcript| {
                save_shared
                    .library
                    .checkpoint_transcript(&saved_meeting, transcript)
            })),
        ));
        if r2t2 || lfm3 {
            journal.transcript.lock().local_asr_model =
                getnotic_speech::models::find(&settings.transcription_model)
                    .map(|model| model.id.into());
        }
        shared
            .library
            .save_transcript(meeting, &journal.transcript.lock())?;
        // Persist recovery intent before capture; an app crash still has the WAV fallback.
        shared
            .library
            .enqueue_job(meeting.id, true, settings.auto_summarize, false)?;
        Self::start_prepared(
            Box::new(move || {
                if lfm3 {
                    let mut session = crate::lfm3::Session::start(
                        speech_shared.library.paths(),
                        &speech_shared.runtime,
                        speech_language.as_deref(),
                        &cancel,
                    )?;
                    return Ok(Recognizer::Streaming(Box::new(move |samples, flush| {
                        session.accept(samples, flush, &cancel)
                    })));
                }
                if r2t2 {
                    let mut session = crate::r2t2::local::Session::start(
                        speech_shared.library.paths(),
                        &speech_shared.runtime,
                        speech_language.as_deref(),
                        &cancel,
                    )?;
                    return Ok(Recognizer::Streaming(Box::new(move |samples, flush| {
                        session.accept(samples, flush, &cancel)
                    })));
                }
                #[cfg(target_os = "macos")]
                if apple {
                    let language =
                        speech_language.context("Select a spoken language for Apple Speech.")?;
                    let stream = getnotic_platform::apple_language::SpeechStream::new(
                        &language,
                        &vocabulary,
                    )?;
                    return Ok(Recognizer::Apple(AppleRecognizer {
                        language,
                        vocabulary,
                        cancel,
                        stream: Some(stream),
                        frames: 0,
                        offset: 0.0,
                    }));
                }
                let lease = speech_shared
                    .speech
                    .lease_live(speech_shared.library.paths(), &speech_model)?;
                ensure!(!cancel.load(Ordering::Relaxed), "Local session cancelled");
                lease.lock().prepare_live(speech_language.as_deref())?;
                let stream = lease.lock().streaming_session(speech_language.as_deref());
                if let Some(mut stream) = stream {
                    Ok(Recognizer::Streaming(Box::new(move |samples, flush| {
                        let _guard = lease.lock();
                        ensure!(!cancel.load(Ordering::Relaxed), "Local session cancelled");
                        stream.accept(samples, flush)
                    })))
                } else {
                    Ok(Recognizer::Batch(Box::new(move |samples| {
                        ensure!(!cancel.load(Ordering::Relaxed), "Local session cancelled");
                        lease.lock().transcribe_samples_with_prompt(
                            samples,
                            speech_language.as_deref(),
                            Some(&vocabulary),
                        )
                    })))
                }
            }),
            translate,
            model,
            language,
            settings.live_target_language.clone(),
            cancelled,
            journal,
        )
    }

    #[cfg(test)]
    fn start_with(
        recognize: Recognize,
        translate: Option<Translate>,
        model: String,
        language: String,
        target: String,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        let options = translate.as_ref().map(|_| LocalTranslation {
            source_language: language.clone(),
            target_language: target.clone(),
            ..Default::default()
        });
        let journal = Arc::new(Journal::new(&model, options, None));
        Self::start_prepared(
            Box::new(move || Ok(Recognizer::Batch(recognize))),
            translate.map(|t| Box::new(move |_| Ok(t)) as PrepareTranslation),
            model,
            language,
            target,
            cancelled,
            journal,
        )
    }

    fn start_prepared(
        recognize: PrepareRecognition,
        translate: Option<PrepareTranslation>,
        model: String,
        language: String,
        target: String,
        cancelled: Arc<AtomicBool>,
        journal: Arc<Journal>,
    ) -> Result<Self> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("ws://{}/ws/transcription", listener.local_addr()?);
        let token = uuid::Uuid::new_v4().to_string();
        let metrics = Arc::new(Mutex::new(Metrics::default()));
        let translation_cancel = Arc::new(AtomicBool::new(false));
        let server = Self {
            url,
            token: token.clone(),
            cancelled: cancelled.clone(),
            translation_cancel: translation_cancel.clone(),
            journal: journal.clone(),
            metrics: metrics.clone(),
        };
        let session = uuid::Uuid::new_v4().to_string();
        // Audio is sample-bounded below; ordered controls can always enter this queue.
        let (jobs, audio) = unbounded();
        let (output, events) = bounded(128);
        let processing_cancel = cancelled.clone();
        let worker_session = session.clone();
        let worker_metrics = metrics.clone();
        std::thread::Builder::new()
            .name("getnotic-local-asr".into())
            .spawn(move || {
                let result = process(
                    audio,
                    &output,
                    recognize,
                    translate,
                    &model,
                    &language,
                    &target,
                    &worker_session,
                    processing_cancel.clone(),
                    journal,
                    worker_metrics.clone(),
                    translation_cancel.clone(),
                );
                translation_cancel.store(true, Ordering::Relaxed);
                log::info!("local realtime metrics: {}", worker_metrics.lock().report());
                if let Err(err) = result {
                    let _ = emit(
                        &output,
                        json!({"type":"error", "error":err.to_string()}),
                        &processing_cancel,
                    );
                }
            })?;
        let server_cancel = cancelled.clone();
        let bearer = format!("Bearer {token}");
        std::thread::Builder::new()
            .name("getnotic-local-endpoint".into())
            .spawn(move || {
                let mut state = Session {
                    uuid: session,
                    started: false,
                    paused: false,
                    stopped: false,
                    stopping: false,
                };
                while !server_cancel.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let mut method = [0; 4];
                            if stream.peek(&mut method).is_ok() && &method == b"POST" {
                                let _ = http_stop(&mut stream, &bearer, &mut state, &jobs);
                            } else {
                                let auth = bearer.clone();
                                let upgrade = tungstenite::accept_hdr_with_config(
                                    stream,
                                    move |request: &tungstenite::handshake::server::Request,
                                          response| {
                                        if request.uri().path() == "/ws/transcription"
                                            && !request.headers().contains_key("origin")
                                            && request
                                                .headers()
                                                .get("authorization")
                                                .and_then(|s| s.to_str().ok())
                                                == Some(auth.as_str())
                                        {
                                            Ok(response)
                                        } else {
                                            Err(tungstenite::http::Response::builder()
                                                .status(403)
                                                .body(Some("Forbidden".into()))
                                                .expect("valid response"))
                                        }
                                    },
                                    Some(WebSocketConfig {
                                        max_message_size: Some(MAX_FRAME.max(8192)),
                                        max_frame_size: Some(MAX_FRAME.max(8192)),
                                        ..Default::default()
                                    }),
                                );
                                if let Ok(mut socket) = upgrade {
                                    let _ = socket.get_ref().set_read_timeout(Some(POLL));
                                    if let Err(err) = serve(
                                        &mut socket,
                                        &mut state,
                                        &jobs,
                                        &events,
                                        &server_cancel,
                                        &metrics,
                                    ) {
                                        let _ = send(
                                            &mut socket,
                                            &json!({"type":"error", "error":err.to_string()}),
                                        );
                                    }
                                }
                            }
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(POLL)
                        }
                        Err(_) => break,
                    }
                }
            })?;
        Ok(server)
    }

    pub fn finish(&self) -> Transcript {
        self.cancelled.store(true, Ordering::Relaxed);
        self.translation_cancel.store(true, Ordering::Relaxed);
        log::info!(
            "local realtime final metrics: {}",
            self.metrics.lock().report()
        );
        self.journal.close()
    }
}

impl Drop for LocalServer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.translation_cancel.store(true, Ordering::Relaxed);
        let _guard = self.journal.transcript.lock();
        self.journal.closed.store(true, Ordering::Relaxed);
    }
}

struct Session {
    uuid: String,
    started: bool,
    paused: bool,
    stopped: bool,
    stopping: bool,
}
enum Input {
    Audio(Vec<u8>),
    Flush,
    Stop,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Command {
    Start {
        audio_format: String,
        sample_rate: u32,
        num_channels: u8,
    },
    Resume {
        session_uuid: String,
    },
    Pause,
    Stop,
    Keepalive,
}

fn send(socket: &mut WebSocket<TcpStream>, event: &Value) -> Result<()> {
    socket.send(Message::Text(serde_json::to_string(event)?))?;
    Ok(())
}

fn serve(
    socket: &mut WebSocket<TcpStream>,
    state: &mut Session,
    jobs: &Sender<Input>,
    events: &Receiver<Value>,
    cancel: &AtomicBool,
    metrics: &Mutex<Metrics>,
) -> Result<()> {
    send(socket, &json!({"type":"connected"}))?;
    let mut attached = false;
    while !cancel.load(Ordering::Relaxed) {
        if attached {
            for event in events.try_iter() {
                if event["type"] == "stopped" {
                    state.stopped = true;
                }
                send(socket, &event)?;
            }
        }
        match socket.read() {
            Ok(Message::Binary(bytes)) => {
                ensure!(
                    attached && !state.paused && !state.stopping,
                    "Session is not accepting audio"
                );
                ensure!(
                    !bytes.is_empty() && bytes.len() <= MAX_FRAME && bytes.len() % 2 == 0,
                    "Invalid PCM frame"
                );
                queue_audio(jobs, bytes, metrics)?;
            }
            Ok(Message::Text(json)) => match serde_json::from_str(&json)? {
                Command::Start {
                    audio_format,
                    sample_rate,
                    num_channels,
                } => {
                    ensure!(!state.started && !state.stopped, "Session already started");
                    ensure!(
                        audio_format == "pcm_s16le"
                            && sample_rate == RATE as u32
                            && num_channels == 1,
                        "Expected 16 kHz mono pcm_s16le"
                    );
                    state.started = true;
                    attached = true;
                    send(
                        socket,
                        &json!({"type":"started", "session_uuid":state.uuid}),
                    )?;
                }
                Command::Resume { session_uuid } => {
                    ensure!(
                        state.started
                            && !state.stopped
                            && !state.stopping
                            && session_uuid == state.uuid,
                        "Invalid session UUID"
                    );
                    state.paused = false;
                    attached = true;
                    send(
                        socket,
                        &json!({"type":"resumed", "session_uuid":state.uuid}),
                    )?;
                }
                Command::Pause => {
                    ensure!(attached && !state.stopped, "Session has not started");
                    if !state.paused && !state.stopping {
                        jobs.send(Input::Flush)?;
                    }
                    state.paused = true;
                }
                Command::Stop => {
                    ensure!(attached, "Session has not started");
                    state.paused = false;
                    if !state.stopping {
                        jobs.send(Input::Stop)?;
                        state.stopping = true;
                    }
                }
                Command::Keepalive => {}
            },
            Ok(Message::Close(_)) => {
                let _ = socket.flush();
                return Ok(());
            }
            Ok(Message::Ping(_) | Message::Pong(_)) => {
                socket.flush()?;
            }
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

/// The common client's existing HTTP fallback. This never creates a remote meeting.
fn http_stop(
    stream: &mut TcpStream,
    bearer: &str,
    state: &mut Session,
    jobs: &Sender<Input>,
) -> Result<()> {
    let mut bytes = Vec::new();
    let mut byte = [0; 1];
    while !bytes.ends_with(b"\r\n\r\n") {
        ensure!(bytes.len() < 8192, "HTTP headers too large");
        stream.read_exact(&mut byte)?;
        bytes.push(byte[0]);
    }
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);
    request.parse(&bytes)?;
    let header = |name: &str| {
        request
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(name))
            .map(|h| h.value)
    };
    let allowed = request.method == Some("POST")
        && request.path == Some("/ws/stop")
        && header("authorization") == Some(bearer.as_bytes())
        && header("origin").is_none()
        && header("transfer-encoding").is_none();
    if !allowed {
        stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(());
    }
    let length: usize = std::str::from_utf8(header("content-length").unwrap_or(b"0"))?.parse()?;
    ensure!(length > 0 && length <= 1024, "Invalid stop body length");
    let mut body = vec![0; length];
    stream.read_exact(&mut body)?;
    let body: Value = serde_json::from_slice(&body)?;
    let success = state.started && body["session_uuid"].as_str() == Some(&state.uuid);
    if success && !state.stopping {
        jobs.send(Input::Stop)?;
        state.stopping = true;
    }
    let body = json!({"success":success}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(())
}

fn emit(output: &Sender<Value>, mut event: Value, cancel: &AtomicBool) -> Result<()> {
    while !cancel.load(Ordering::Relaxed) {
        match output.send_timeout(event, POLL) {
            Ok(()) => return Ok(()),
            Err(crossbeam_channel::SendTimeoutError::Timeout(pending)) => event = pending,
            Err(_) => bail!("Local client disconnected"),
        }
    }
    bail!("Local session cancelled")
}

fn queue_audio(jobs: &Sender<Input>, bytes: Vec<u8>, metrics: &Mutex<Metrics>) -> Result<()> {
    let count = bytes.len() / 2;
    let mut metrics = metrics.lock();
    ensure!(
        metrics.queued_frames + count <= AUDIO_CAPACITY,
        "Local speech queue is full; use the saved recording"
    );
    jobs.send(Input::Audio(bytes))?;
    metrics.queued_frames += count;
    metrics.audio_frames += count;
    metrics.peak_queued_frames = metrics.peak_queued_frames.max(metrics.queued_frames);
    metrics.first_audio.get_or_insert_with(Instant::now);
    Ok(())
}

fn publish(
    output: &Sender<Value>,
    journal: &Journal,
    metrics: &Mutex<Metrics>,
    event: Value,
    segment: &RawSegment,
    final_result: bool,
    cancel: &AtomicBool,
) -> Result<()> {
    if !final_result {
        return emit(output, event, cancel);
    }
    // Keep the lock through publishing: a fast translation must not overtake its original.
    let mut transcript = journal.transcript.lock();
    ensure!(
        !journal.closed.load(Ordering::Relaxed),
        "Local session closed"
    );
    transcript.segments.push(Segment {
        start: segment.start,
        end: segment.end,
        text: segment.text.clone(),
        speaker: event["speaker"].as_str().unwrap_or("unknown").into(),
        confidence: None,
        timing_precision: None,
        attribution: None,
    });
    transcript.chunks.push(ChunkMetadata {
        id: event["utterance_id"].as_str().unwrap_or_default().into(),
        start_ms: (segment.start * 1000.0) as u64,
        end_ms: (segment.end * 1000.0) as u64,
        source: AttributionSource::Unknown,
        provider: event["provider"].as_str().unwrap_or("local").into(),
        model: event["model"].as_str().unwrap_or_default().into(),
        attempts: 1,
        ..Default::default()
    });
    if let Some(options) = transcript.local_translation.as_mut() {
        options.pending.push(PendingTranslation {
            id: event["utterance_id"].as_str().unwrap_or_default().into(),
            start: segment.start,
            end: segment.end,
            text: segment.text.clone(),
            speaker: event["speaker"].as_str().unwrap_or("unknown").into(),
        });
        let mut metrics = metrics.lock();
        metrics.peak_pending_translation =
            metrics.peak_pending_translation.max(options.pending.len());
    }
    if let Some(save) = &journal.save {
        save(&transcript)?;
    }
    emit(output, event, cancel)
}

fn translation_worker(
    prepare: PrepareTranslation,
    output: Sender<Value>,
    journal: Arc<Journal>,
    wake: Receiver<()>,
    target: String,
    cancel: Arc<AtomicBool>,
) -> Result<()> {
    let mut translate = prepare(cancel.clone())?;
    while !cancel.load(Ordering::Relaxed) {
        if let Some(task) = journal.pending() {
            let text = translate(&task.text)?;
            ensure!(
                !cancel.load(Ordering::Relaxed),
                "Local translation cancelled"
            );
            journal.update(|transcript| {
                local_translation::complete(transcript, &task, text.clone())
            })?;
            emit_translation(&output, &task, &text, &target, &cancel)?;
        } else {
            match wake.recv_timeout(POLL) {
                Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(_) => return Ok(()),
            }
        }
    }
    Ok(())
}

fn emit_translation(
    output: &Sender<Value>,
    task: &PendingTranslation,
    text: &str,
    target: &str,
    cancel: &AtomicBool,
) -> Result<()> {
    emit(
        output,
        json!({"type":"transcription", "text":text, "is_final":true,
        "start_time":task.start, "end_time":task.end, "speaker":task.speaker,
        "utterance_id":task.id, "translation_status":"translation", "language":target}),
        cancel,
    )
}

fn process(
    audio: Receiver<Input>,
    output: &Sender<Value>,
    prepare: PrepareRecognition,
    translate: Option<PrepareTranslation>,
    model: &str,
    language: &str,
    target: &str,
    session: &str,
    cancel: Arc<AtomicBool>,
    journal: Arc<Journal>,
    metrics: Arc<Mutex<Metrics>>,
    translation_cancel: Arc<AtomicBool>,
) -> Result<()> {
    let translation = translate.map(|prepare| {
        let (tx, wake) = bounded(1);
        let (done, finished) = bounded(1);
        let output = output.clone();
        let cancel = translation_cancel.clone();
        let target = target.to_string();
        let journal = journal.clone();
        std::thread::Builder::new().name("getnotic-local-translation".into()).spawn(move || {
            if let Err(err) = translation_worker(prepare, output.clone(), journal, wake, target, cancel.clone()) {
                if !cancel.load(Ordering::Relaxed) {
                    log::warn!("local realtime translation failed: {err:#}");
                    let message = getnotic_i18n::format(
                        "Local translation: {error}. Unfinished text is saved for retry.",
                        &[("error", err.to_string())],
                    );
                    let _ = emit(&output, json!({"type":"error", "error":message, "data":{"recoverable":true}}), &cancel);
                }
            }
            let _ = done.send(());
        })?;
        Ok::<_, anyhow::Error>((tx, finished))
    }).transpose()?;
    let mut recognize = prepare()?;
    let provider = match recognize {
        Recognizer::Deepgram { .. } => "deepgram",
        Recognizer::Groq { .. } => "groq",
        _ => "local",
    };
    let mut samples = Vec::new();
    let mut groq_buffer = Vec::new();
    let mut frames = 0usize;
    let mut sequence = 1u64;
    while !cancel.load(Ordering::Relaxed) {
        let input = match audio.recv_timeout(POLL) {
            Ok(input) => Some(input),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if provider == "deepgram" {
                    None
                } else {
                    #[cfg(target_os = "macos")]
                    if matches!(recognize, Recognizer::Apple(_)) {
                        None
                    } else {
                        continue;
                    }
                    #[cfg(not(target_os = "macos"))]
                    continue;
                }
            }
            Err(_) => break,
        };
        let flush = matches!(input, Some(Input::Flush | Input::Stop));
        let stop = matches!(input, Some(Input::Stop));
        let bytes = if let Some(Input::Audio(bytes)) = input {
            metrics.lock().queued_frames -= bytes.len() / 2;
            if provider == "local" {
                samples.extend(
                    bytes
                        .chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0),
                );
            }
            bytes
        } else {
            Vec::new()
        };
        let mut updates = Vec::new();
        let mut remote_updates = Vec::new();
        let mut exchange = Ok(());
        let mut groq_clip = None;
        match &mut recognize {
            Recognizer::Groq { client, .. } => {
                groq_buffer.extend(bytes);
                // shortcut: fixed clips can split words; use pause-aware cuts if this affects accuracy.
                if !groq_buffer.is_empty()
                    && (flush || groq_buffer.len() >= 2 * crate::groq::CLIP_FRAMES)
                {
                    let clip = std::mem::take(&mut groq_buffer);
                    let start = frames as f64 / RATE as f64;
                    frames += clip.len() / 2;
                    if clip.iter().any(|byte| *byte != 0) && !cancel.load(Ordering::Relaxed) {
                        let started = Instant::now();
                        let text = client.request(&clip, language, false)?;
                        metrics.lock().decoded(started.elapsed());
                        updates.push(StreamingUpdate {
                            segment: RawSegment {
                                start,
                                end: frames as f64 / RATE as f64,
                                text,
                            },
                            is_final: true,
                        });
                        groq_clip = Some(clip);
                    }
                }
            }
            Recognizer::Deepgram {
                base,
                model,
                key,
                stream,
                offset,
                speaker_base,
                next_speaker_base,
            } => {
                if stream.is_none() && !bytes.is_empty() {
                    *stream = Some(crate::deepgram::Stream::connect(
                        base, model, language, key,
                    )?);
                }
                if let Some(socket) = stream {
                    frames += bytes.len() / 2;
                    exchange = socket.exchange(bytes, flush, &cancel, |value| {
                        remote_updates.extend(
                            crate::deepgram::updates(value, *offset as f64 / RATE as f64)
                                .into_iter()
                                .map(|(update, speaker)| {
                                    let speaker = speaker.map(|speaker| {
                                        speaker.saturating_add(*speaker_base).saturating_add(1)
                                    });
                                    if let Some(speaker) = speaker {
                                        *next_speaker_base = (*next_speaker_base).max(speaker);
                                    }
                                    (update, speaker)
                                }),
                        );
                        Ok(())
                    });
                    if flush {
                        *stream = None;
                        *offset = frames;
                        *speaker_base = *next_speaker_base;
                    }
                }
            }
            #[cfg(target_os = "macos")]
            Recognizer::Apple(recognize) => {
                let started = Instant::now();
                updates = recognize.accept(&samples, flush)?;
                if !samples.is_empty() || flush {
                    metrics.lock().decoded(started.elapsed());
                }
                samples.clear();
            }
            Recognizer::Streaming(recognize) => {
                let started = Instant::now();
                if let Some(update) = recognize(&samples, flush)? {
                    updates.push(update);
                }
                metrics.lock().decoded(started.elapsed());
                samples.clear();
            }
            Recognizer::Batch(recognize) => {
                while let Some(count) = chunk_len(&samples, flush) {
                    let chunk: Vec<_> = samples.drain(..count).collect();
                    let start = frames as f64 / RATE as f64;
                    frames += count;
                    let started = Instant::now();
                    let segments = recognize(&chunk)?;
                    metrics.lock().decoded(started.elapsed());
                    updates.extend(segments.into_iter().map(|mut segment| {
                        segment.start += start;
                        segment.end += start;
                        StreamingUpdate {
                            segment,
                            is_final: true,
                        }
                    }));
                }
            }
        }
        for (
            StreamingUpdate {
                mut segment,
                is_final,
            },
            speaker,
        ) in updates
            .into_iter()
            .map(|update| (update, None))
            .chain(remote_updates)
        {
            segment.text = getnotic_core::Transcript::display_text(&segment.text);
            if provider == "local" {
                segment.text = normalize_local_transcript(&segment.text);
            }
            if segment.text.is_empty() {
                continue;
            }
            let id = format!("{session}:{sequence}");
            let speaker = speaker.map_or_else(|| "unknown".into(), |n| n.to_string());
            let event = json!({"type":"transcription", "text":if is_final { &segment.text } else { "" }, "temp":if is_final { "" } else { &segment.text }, "is_final":is_final,
                "start_time":segment.start, "end_time":segment.end, "speaker":speaker, "source":"mixed", "provider":provider, "model":model,
                "language":language, "utterance_id":id});
            publish(
                output, &journal, &metrics, event, &segment, is_final, &cancel,
            )?;
            if let (
                Recognizer::Groq {
                    client,
                    english: true,
                },
                Some(clip),
            ) = (&recognize, groq_clip.take())
                && !cancel.load(Ordering::Relaxed)
            {
                let task = PendingTranslation {
                    id,
                    start: segment.start,
                    end: segment.end,
                    speaker,
                    text: segment.text,
                };
                match client.request(&clip, language, true) {
                    Ok(text) if !text.trim().is_empty() && !cancel.load(Ordering::Relaxed) => {
                        journal.update(|transcript| {
                            transcript.translations.push(TurnTranslation {
                                start: task.start,
                                speaker: task.speaker.clone(),
                                text: text.clone(),
                                language: "en".into(),
                            })
                        })?;
                        emit_translation(output, &task, &text, "en", &cancel)?;
                    }
                    Err(error) => emit(
                        output,
                        json!({"type":"error", "error":error.to_string(), "data":{"recoverable":true}}),
                        &cancel,
                    )?,
                    _ => {}
                }
            }
            if is_final {
                sequence += 1;
                if let Some((wake, _)) = &translation {
                    let _ = wake.try_send(());
                }
            }
        }
        exchange?;
        if stop {
            if let Some((wake, finished)) = translation {
                drop(wake);
                let deadline = Instant::now() + TRANSLATION_DRAIN;
                while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
                    match finished.recv_timeout(POLL) {
                        Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    }
                }
                translation_cancel.store(true, Ordering::Relaxed);
            }
            emit(
                output,
                json!({"type":"stopped", "session_uuid":session}),
                &cancel,
            )?;
            return Ok(());
        }
    }
    translation_cancel.store(true, Ordering::Relaxed);
    Ok(())
}

fn normalize_local_transcript(text: &str) -> String {
    let text = strip_asr_metadata(text);
    let cjk = text.chars().filter(|c| is_cjk(*c)).count();
    let commas = text.chars().filter(|c| matches!(c, ',' | '，')).count();
    if cjk >= 12 && commas >= 4 && commas * 8 >= cjk {
        text.chars().filter(|c| !matches!(c, ',' | '，')).collect()
    } else {
        text.to_string()
    }
}

fn strip_asr_metadata(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("language "))
        && let Some(tag) = trimmed.find("<asr")
        && let Some(end) = trimmed[tag..].find('>')
    {
        return trimmed[tag + end + 1..].trim();
    }
    trimmed
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
    )
}

#[cfg(target_os = "macos")]
struct AppleRecognizer {
    language: String,
    vocabulary: String,
    cancel: Arc<AtomicBool>,
    stream: Option<getnotic_platform::apple_language::SpeechStream>,
    frames: usize,
    offset: f64,
}

#[cfg(target_os = "macos")]
impl AppleRecognizer {
    fn accept(&mut self, samples: &[f32], flush: bool) -> Result<Vec<StreamingUpdate>> {
        if !samples.is_empty() {
            if self.stream.is_none() {
                self.offset = self.frames as f64 / RATE as f64;
                self.stream = Some(getnotic_platform::apple_language::SpeechStream::new(
                    &self.language,
                    &self.vocabulary,
                )?);
            }
            self.stream.as_ref().unwrap().feed(samples)?;
            self.frames += samples.len();
        }
        let updates = if flush {
            self.stream.take().map(|stream| stream.finish(&self.cancel))
        } else {
            self.stream.as_ref().map(|stream| stream.poll())
        };
        Ok(updates
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .map(|update| StreamingUpdate {
                segment: RawSegment {
                    start: update.start + self.offset,
                    end: update.end + self.offset,
                    text: update.text,
                },
                is_final: update.is_final,
            })
            .collect())
    }
}

fn chunk_len(samples: &[f32], flush: bool) -> Option<usize> {
    const MIN_FRAMES: usize = 2 * RATE;
    const MAX_FRAMES: usize = 6 * RATE;
    if samples.is_empty() {
        return None;
    }
    if flush {
        return Some(samples.len().min(MAX_FRAMES));
    }
    if samples.len() < MIN_FRAMES {
        return None;
    }
    let end = samples.len().min(MAX_FRAMES);
    let tail = &samples[end - 6400..end];
    let rms =
        |values: &[f32]| (values.iter().map(|s| s * s).sum::<f32>() / values.len() as f32).sqrt();
    if samples.len() < MAX_FRAMES && rms(tail) >= (rms(&samples[..end]) * 0.2).max(0.003) {
        return None;
    }
    let start = end.saturating_sub(24_000).max(MIN_FRAMES - 3200);
    let cut = (start..=end.saturating_sub(3200))
        .step_by(800)
        .min_by(|&a, &b| rms(&samples[a..a + 3200]).total_cmp(&rms(&samples[b..b + 3200])))
        .map(|offset| offset + 1600)
        .unwrap_or(end);
    Some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::realtime::{RealtimeEvent, RealtimeTranscriber};
    use getnotic_ai::getnotic_realtime::{GetNoticConfig, GetNoticSession, ServerEvent};

    #[test]
    fn local_transcript_removes_asr_metadata_and_dense_word_commas() {
        assert_eq!(
            normalize_local_transcript(
                r#"language Chinese<asr="8.993">三，随，时准，备合法开除你，干了两三个月，公司突然以考，核不达标。"#
            ),
            "三随时准备合法开除你干了两三个月公司突然以考核不达标。"
        );
    }

    #[test]
    fn local_transcript_preserves_normal_sentence_commas() {
        assert_eq!(
            normalize_local_transcript("今天开会，讨论预算、进度和风险，最后确认负责人。"),
            "今天开会，讨论预算、进度和风险，最后确认负责人。"
        );
    }

    fn server(translate: Option<Translate>) -> LocalServer {
        LocalServer::start_with(
            Box::new(|samples| {
                Ok(vec![RawSegment {
                    start: 0.0,
                    end: samples.len() as f64 / RATE as f64,
                    text: "你好".into(),
                }])
            }),
            translate,
            "test-model".into(),
            "zh".into(),
            "en".into(),
            Arc::new(false.into()),
        )
        .unwrap()
    }

    fn config(server: &LocalServer) -> GetNoticConfig {
        GetNoticConfig {
            websocket_url: server.url.clone(),
            bearer_token: server.token.clone(),
            user_id: "local".into(),
            language: Some("zh".into()),
            target_language: Some("en".into()),
            sample_rate: RATE as u32,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
        }
    }

    fn wait_for(
        events: &Receiver<RealtimeEvent>,
        predicate: impl Fn(&RealtimeEvent) -> bool,
    ) -> RealtimeEvent {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            let event = events
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            if let RealtimeEvent::Error(message) = &event {
                panic!("unexpected protocol error: {message}");
            }
            if predicate(&event) {
                return event;
            }
        }
    }

    #[test]
    fn groq_clips_use_the_shared_websocket_for_original_and_translation() {
        use std::io::{BufRead, BufReader};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let fixture = std::thread::spawn(move || {
            for (route, text) in [("transcriptions", "Hola"), ("translations", "Hello")] {
                let (stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("POST /openai/v1/audio/{route} ")));
                let mut length = 0;
                let mut authorized = false;
                loop {
                    line.clear();
                    assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    let lower = line.trim().to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                    authorized |= lower == "authorization: bearer fixture-key";
                }
                assert!(authorized);
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                assert!(body.windows(4).any(|bytes| bytes == b"RIFF"));
                assert_eq!(
                    body.windows(15).any(|bytes| bytes == b"name=\"language\""),
                    route == "transcriptions"
                );
                let reply = json!({"text": text}).to_string();
                write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len()).unwrap();
            }
        });
        let journal = Arc::new(Journal::new("whisper-large-v3", None, None));
        let server = LocalServer::start_prepared(
            Box::new(move || {
                Ok(Recognizer::Groq {
                    client: crate::groq::Client::fixture(address),
                    english: true,
                })
            }),
            None,
            "whisper-large-v3".into(),
            "es".into(),
            "en".into(),
            Arc::new(false.into()),
            journal,
        )
        .unwrap();
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        let frame = getnotic_audio::REALTIME_CHUNK_FRAMES;
        let frames = crate::groq::CLIP_FRAMES.div_ceil(frame) * frame;
        client
            .sender()
            .send((vec![0.1; frames], RATE as u32))
            .unwrap();
        let RealtimeEvent::Final(original) = wait_for(
            &rx,
            |e| matches!(e, RealtimeEvent::Final(data) if data.text == "Hola"),
        ) else {
            unreachable!()
        };
        let RealtimeEvent::Final(translation) = wait_for(
            &rx,
            |e| matches!(e, RealtimeEvent::Final(data) if data.text == "Hello"),
        ) else {
            unreachable!()
        };
        assert_eq!(translation.utterance_id, original.utterance_id);
        assert_eq!(translation.translation_status, "translation");
        assert!(client.stop().unwrap());
        fixture.join().unwrap();
        let transcript = server.finish();
        assert_eq!(transcript.segments[0].text, "Hola");
        assert_eq!(transcript.translations[0].text, "Hello");
    }

    #[test]
    fn deepgram_stream_delivers_interim_final_and_local_translation() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let provider = std::thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut socket = tungstenite::accept(tcp).unwrap();
            assert!(matches!(socket.read().unwrap(), Message::Binary(bytes) if !bytes.is_empty()));
            let result = |is_final| {
                json!({"type":"Results", "is_final":is_final, "start":0.0, "duration":0.12,
                "channel":{"alternatives":[{"transcript":"你好", "words":[{"word":"你好","speaker":1}]}]}})
            };
            socket
                .send(Message::Text(result(false).to_string()))
                .unwrap();
            loop {
                match socket.read().unwrap() {
                    Message::Text(text) if text.contains("CloseStream") => break,
                    Message::Binary(_) => {}
                    other => panic!("Unexpected provider message: {other:?}"),
                }
            }
            socket
                .send(Message::Text(result(true).to_string()))
                .unwrap();
            socket
                .send(Message::Text(r#"{"type":"Metadata"}"#.into()))
                .unwrap();
        });
        let journal = Arc::new(Journal::new(
            "nova-3",
            Some(LocalTranslation {
                source_language: "zh".into(),
                target_language: "en".into(),
                vocabulary: String::new(),
                pending: Vec::new(),
            }),
            None,
        ));
        let server = LocalServer::start_prepared(
            Box::new(move || {
                Ok(Recognizer::Deepgram {
                    base: String::new(),
                    model: "nova-3".into(),
                    key: String::new(),
                    stream: Some(crate::deepgram::Stream::fixture(TcpStream::connect(
                        address,
                    )?)),
                    offset: 0,
                    speaker_base: 0,
                    next_speaker_base: 0,
                })
            }),
            Some(Box::new(|_| Ok(Box::new(|_| Ok("Hello".into()))))),
            "nova-3".into(),
            "zh".into(),
            "en".into(),
            Arc::new(false.into()),
            journal,
        )
        .unwrap();
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((vec![0.1; 1920], RATE as u32))
            .unwrap();
        wait_for(
            &rx,
            |e| matches!(e, RealtimeEvent::Interim(data) if data.speaker == "2"),
        );
        assert!(client.stop().unwrap());
        provider.join().unwrap();
        let transcript = server.finish();
        assert_eq!(transcript.segments[0].text, "你好");
        assert_eq!(transcript.segments[0].speaker, "2");
        assert_eq!(transcript.chunks[0].provider, "deepgram");
        assert_eq!(transcript.translations[0].text, "Hello");
        assert_eq!(transcript.translations[0].speaker, "2");
    }

    #[test]
    fn existing_client_stops_and_translates_short_tail_without_a_local_adapter() {
        let server = server(Some(Box::new(|_| Ok("Hello".into()))));
        let (tx, rx) = crossbeam_channel::unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((vec![0.1; 1600], RATE as u32))
            .unwrap();
        assert!(client.stop().unwrap());
        let events: Vec<_> = rx.try_iter().collect();
        let texts: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                RealtimeEvent::Final(data) => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].text, "你好");
        assert!((texts[0].end_time - 0.1).abs() < 0.0001);
        assert_eq!(texts[1].text, "Hello");
        assert_eq!(texts[1].translation_status, "translation");
        assert_eq!(texts[0].utterance_id, texts[1].utterance_id);
        assert_eq!(texts[1].language, "en");
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, RealtimeEvent::ServerMeeting(_)))
        );
        let mut turns = Vec::new();
        for data in texts {
            crate::live_segments::apply(
                &mut turns,
                &crate::live_segments::LiveMessage {
                    speaker: data.speaker.clone(),
                    text: data.text.clone(),
                    language: data.language.clone(),
                    translation_status: data.translation_status.clone(),
                    time: data.start_time,
                    utterance_id: data.utterance_id.clone(),
                    ..Default::default()
                },
            );
        }
        assert_eq!(turns[0].display_translation(), "Hello");
        assert_eq!(turns[0].translation_language, "en");
    }

    #[test]
    #[ignore = "requires GETNOTIC_MT_TEST_ROOT with the pinned translation model; prepares runtime; synthetic ASR, real translation"]
    fn installed_hy_mt_translates_both_directions_over_the_shared_socket() {
        installed_translation_over_the_shared_socket(getnotic_ai::catalog::DEFAULT_TRANSLATION_ID);
    }

    fn installed_translation_over_the_shared_socket(model_id: &str) {
        let _ = env_logger::builder().is_test(true).try_init();
        let root = std::env::var("GETNOTIC_MT_TEST_ROOT").unwrap();
        let library =
            getnotic_core::Library::open(getnotic_core::LibraryPaths::new(&root)).unwrap();
        let settings = Settings {
            model_source: getnotic_core::settings::ModelSource::Local,
            summarizer_backend: getnotic_core::settings::SummarizerBackend::OpenAICompatible,
            openai_base_url: "https://must-not-be-contacted.invalid/v1".into(),
            translation_model_id: model_id.into(),
            live_translation: true,
            ..Default::default()
        };
        let runtime = getnotic_ai::RuntimeManager::new(library.paths().clone(), &settings);
        runtime
            .ensure_runtime(&settings, &AtomicBool::new(false), &mut |_, _| {})
            .unwrap();
        let shared = Arc::new(Shared {
            library,
            settings: parking_lot::RwLock::new(settings.clone()),
            emit: Box::new(|_| {}),
            capture_active: false.into(),
            recording_active: false.into(),
            speech: Arc::new(crate::speech::SpeechCache::default()),
            runtime: runtime.clone(),
            background: parking_lot::Mutex::new(Vec::new()),
            shutting_down: false.into(),
        });
        for (source, target, text) in [
            ("en", "zh", "The meeting starts at nine tomorrow morning."),
            ("zh", "en", "请在周五之前发送报告。"),
        ] {
            let mut settings = settings.clone();
            settings.live_source_language = source.into();
            settings.live_target_language = target.into();
            let options = local_translation::options(&settings).unwrap();
            let translate = local_translation::prepare(shared.clone(), settings, &options);
            let journal = Arc::new(Journal::new("synthetic-asr", Some(options), None));
            let server = LocalServer::start_prepared(
                Box::new(move || {
                    Ok(Recognizer::Batch(Box::new(move |samples| {
                        Ok(vec![RawSegment {
                            start: 0.0,
                            end: samples.len() as f64 / RATE as f64,
                            text: text.into(),
                        }])
                    })))
                }),
                Some(translate),
                "synthetic-asr".into(),
                source.into(),
                target.into(),
                Arc::new(false.into()),
                journal,
            )
            .unwrap();
            let mut cfg = config(&server);
            cfg.language = Some(source.into());
            cfg.target_language = Some(target.into());
            let (tx, rx) = crossbeam_channel::unbounded();
            let client = RealtimeTranscriber::start(cfg, 1, false, move |event| {
                let _ = tx.send(event);
            })
            .unwrap();
            wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
            let started = std::time::Instant::now();
            client
                .sender()
                .send((vec![0.1; RATE * 12], RATE as u32))
                .unwrap();
            let deadline = started + Duration::from_secs(180);
            let mut original_id = None;
            let translated = loop {
                match rx
                    .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                    .unwrap()
                {
                    RealtimeEvent::Final(t) if t.translation_status == "translation" => break t,
                    RealtimeEvent::Final(t) => original_id = Some(t.utterance_id),
                    RealtimeEvent::Error(message) | RealtimeEvent::Warning(message) => {
                        panic!("{message}")
                    }
                    _ => {}
                }
            };
            eprintln!(
                "{model_id} {source}→{target}: {} ({:.2}s including model startup)",
                translated.text,
                started.elapsed().as_secs_f64()
            );
            assert_eq!(Some(translated.utterance_id), original_id);
            assert_eq!(translated.language, target);
            assert!(!translated.text.trim().is_empty());
            assert_ne!(translated.text, text);
            assert!(!translated.text.contains("hy_place"));
            if target == "en" {
                assert!(translated.text.to_lowercase().contains("report"));
            } else {
                assert!(translated.text.contains("会议"));
            }
            assert_eq!(
                runtime
                    .server(getnotic_ai::Role::Translation)
                    .status()
                    .running,
                true
            );
            assert!(!runtime.server(getnotic_ai::Role::Main).status().running);
            assert!(client.stop().unwrap());
        }
        runtime.shutdown();
    }

    #[test]
    fn same_client_preserves_audio_and_translations_across_pause_resume_and_paused_stop() {
        let server = server(Some(Box::new(|_| Ok("Hello".into()))));
        let (tx, rx) = crossbeam_channel::unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((vec![0.1; 1600], RATE as u32))
            .unwrap();
        client.pause();
        client.resume();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::Resumed));
        let first = wait_for(
            &rx,
            |e| matches!(e, RealtimeEvent::Final(t) if t.translation_status != "translation"),
        );
        assert!(matches!(first, RealtimeEvent::Final(t) if t.start_time == 0.0));
        client
            .sender()
            .send((vec![0.1; 1600], RATE as u32))
            .unwrap();
        client.pause();
        assert!(client.stop().unwrap());
        let events: Vec<_> = rx.try_iter().collect();
        assert!(events.iter().any(|e| matches!(e, RealtimeEvent::Final(t) if t.start_time >= 0.1 && t.translation_status != "translation")));
        assert_eq!(events.iter().filter(|e| matches!(e, RealtimeEvent::Final(t) if t.translation_status == "translation")).count(), 2);
    }

    #[test]
    fn translation_failures_are_warnings_and_do_not_fail_original_transcript() {
        let server = server(Some(Box::new(|_| bail!("test translator unavailable"))));
        let (tx, rx) = crossbeam_channel::unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((vec![0.1; 1600], RATE as u32))
            .unwrap();
        assert!(client.stop().unwrap());
        let events: Vec<_> = rx.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RealtimeEvent::Warning(_)))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RealtimeEvent::Final(t) if t.text == "你好"))
        );
        assert!(!events.iter().any(|e| matches!(e, RealtimeEvent::Error(_))));
    }

    #[test]
    fn ordinary_handshake_rejects_wrong_token_and_audio_format() {
        let server = server(None);
        let mut config = config(&server);
        config.bearer_token = "wrong".into();
        assert!(GetNoticSession::connect(&config).is_err());
        config.bearer_token = server.token.clone();
        config.sample_rate = 48_000;
        let mut client = GetNoticSession::connect(&config).unwrap();
        client.start(&config, 0).unwrap();
        assert_eq!(client.recv().unwrap(), ServerEvent::Connected);
        assert!(matches!(client.recv().unwrap(), ServerEvent::Error { .. }));
    }

    #[test]
    fn offline_live_pause_delivers_original_and_translation_before_stop() {
        let server = server(Some(Box::new(|_| Ok("Hello".into()))));
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        wait_for(&rx, |event| {
            matches!(event, RealtimeEvent::SessionUuidReceived)
        });
        let frame = getnotic_audio::REALTIME_CHUNK_FRAMES;
        let mut samples = vec![0.1; 15 * frame];
        samples.resize(20 * frame, 0.0);
        client.sender().send((samples, RATE as u32)).unwrap();
        let RealtimeEvent::Final(original) = wait_for(
            &rx,
            |event| matches!(event, RealtimeEvent::Final(result) if result.text == "你好"),
        ) else {
            unreachable!()
        };
        let RealtimeEvent::Final(translated) = wait_for(
            &rx,
            |event| matches!(event, RealtimeEvent::Final(result) if result.translation_status == "translation"),
        ) else {
            unreachable!()
        };
        assert_eq!(translated.text, "Hello");
        assert_eq!(translated.utterance_id, original.utterance_id);
        assert!(client.stop().unwrap());
    }

    #[test]
    fn chunking_waits_for_pause_caps_backlog_and_flushes_tail() {
        assert_eq!(chunk_len(&vec![0.1; RATE], false), None);
        assert_eq!(chunk_len(&vec![0.1; RATE], true), Some(RATE));
        assert_eq!(chunk_len(&vec![0.1; 6 * RATE - 1], false), None);
        let mut samples = vec![0.1; 9 * RATE / 5];
        samples.resize(12 * RATE / 5, 0.0);
        assert!(chunk_len(&samples, false).unwrap() >= 9 * RATE / 5);
        let forced = chunk_len(&vec![0.1; 6 * RATE], false).unwrap();
        assert!((9 * RATE / 2..=6 * RATE).contains(&forced));
        assert!(chunk_len(&vec![0.1; 16 * RATE], false).unwrap() <= 6 * RATE);
        assert_eq!(chunk_len(&vec![0.1; 7 * RATE], true), Some(6 * RATE));
        assert_eq!(chunk_len(&[], true), None);
    }

    #[test]
    fn local_translation_never_inherits_a_remote_summary_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings {
            summarizer_backend: getnotic_core::settings::SummarizerBackend::OpenAICompatible,
            openai_base_url: "https://must-not-be-contacted.invalid/v1".into(),
            live_translation: true,
            live_source_language: "zh".into(),
            live_target_language: "en".into(),
            ..Default::default()
        };
        let library =
            getnotic_core::Library::open(getnotic_core::LibraryPaths::new(dir.path())).unwrap();
        let runtime = getnotic_ai::runtime::RuntimeManager::new(library.paths().clone(), &settings);
        let shared = Arc::new(Shared {
            library,
            settings: parking_lot::RwLock::new(settings.clone()),
            emit: Box::new(|_| {}),
            capture_active: false.into(),
            recording_active: false.into(),
            speech: Arc::new(crate::speech::SpeechCache::default()),
            runtime,
            background: parking_lot::Mutex::new(Vec::new()),
            shutting_down: false.into(),
        });
        let options = local_translation::options(&settings).unwrap();
        let translate =
            local_translation::prepare(shared, settings, &options)(Arc::new(false.into()));
        assert_eq!(
            translate.err().unwrap().to_string(),
            getnotic_i18n::tr(
                "Download the selected model in Settings → Models → Translation model."
            )
        );
    }

    #[test]
    fn translation_backpressure_preserves_all_pending_without_stalling_originals() {
        let (release, wait) = bounded::<()>(1);
        let server = LocalServer::start_with(
            Box::new(|_| {
                Ok((0..20)
                    .map(|i| RawSegment {
                        start: i as f64 / 10.0,
                        end: (i + 1) as f64 / 10.0,
                        text: format!("line {i}"),
                    })
                    .collect())
            }),
            Some(Box::new(move |_| {
                let _ = wait.recv();
                Ok("translated".into())
            })),
            "test".into(),
            "en".into(),
            "zh".into(),
            Arc::new(false.into()),
        )
        .unwrap();
        let (tx, rx) = crossbeam_channel::unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        let mut samples = vec![0.1; 4 * RATE];
        samples.extend(vec![0.0; RATE]);
        client.sender().send((samples, RATE as u32)).unwrap();
        let mut originals = 0;
        while originals < 20 {
            wait_for(
                &rx,
                |e| matches!(e, RealtimeEvent::Final(t) if t.translation_status != "translation"),
            );
            originals += 1;
        }
        assert_eq!(
            server
                .journal
                .transcript
                .lock()
                .local_translation
                .as_ref()
                .unwrap()
                .pending
                .len(),
            20
        );
        drop(release);
        assert!(client.stop().unwrap());
        let transcript = server.finish();
        assert!(transcript.local_translation.unwrap().pending.is_empty());
        assert_eq!(transcript.translations.len(), transcript.segments.len());
    }

    #[test]
    fn rejects_browser_origin_even_with_a_valid_token() {
        use tungstenite::client::IntoClientRequest;
        let server = server(None);
        let mut request = server.url.as_str().into_client_request().unwrap();
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", server.token).parse().unwrap(),
        );
        request
            .headers_mut()
            .insert("origin", "https://example.com".parse().unwrap());
        assert!(tungstenite::connect(request).is_err());
    }

    #[test]
    fn http_stop_uses_the_same_token_and_session_uuid() {
        let server = server(None);
        let config = config(&server);
        let mut client = GetNoticSession::connect(&config).unwrap();
        client.start(&config, 0).unwrap();
        client.recv().unwrap();
        let ServerEvent::Started { data } = client.recv().unwrap() else {
            panic!("expected started")
        };
        let uuid = getnotic_ai::getnotic_realtime::session_uuid(&data).unwrap();
        client.close().unwrap();
        drop(client);
        let url = server
            .url
            .replace("ws://", "http://")
            .replace("/ws/transcription", "/ws/stop");
        assert!(
            ureq::post(&url)
                .header("Authorization", "Bearer wrong")
                .send_json(json!({"session_uuid":uuid}))
                .is_err()
        );
        let response: Value = ureq::post(&url)
            .header("Authorization", &format!("Bearer {}", server.token))
            .send_json(json!({"session_uuid":uuid}))
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        assert_eq!(response["success"], true);
    }

    #[test]
    fn full_audio_queue_still_accepts_ordered_pause_and_stop() {
        let (jobs, audio) = unbounded();
        let metrics = Mutex::new(Metrics::default());
        for _ in 0..250 {
            queue_audio(&jobs, vec![0; MAX_FRAME], &metrics).unwrap();
        }
        assert!(queue_audio(&jobs, vec![0; 2], &metrics).is_err());
        jobs.send(Input::Flush).unwrap();
        jobs.send(Input::Stop).unwrap();
        for _ in 0..250 {
            assert!(matches!(audio.recv().unwrap(), Input::Audio(_)));
        }
        assert!(matches!(audio.recv().unwrap(), Input::Flush));
        assert!(matches!(audio.recv().unwrap(), Input::Stop));
        assert_eq!(metrics.lock().report()["peak_audio_queue_seconds"], 30.0);
    }

    #[test]
    fn slow_translation_does_not_hold_stop_and_late_results_cannot_overwrite_checkpoint() {
        let (release, wait) = bounded::<()>(1);
        let server = server(Some(Box::new(move |_| {
            let _ = wait.recv();
            Ok("late".into())
        })));
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((vec![0.1; 1600], RATE as u32))
            .unwrap();
        let started = Instant::now();
        assert!(client.stop().unwrap());
        assert!(started.elapsed() < Duration::from_secs(5));
        let transcript = server.finish();
        assert_eq!(
            transcript.local_translation.as_ref().unwrap().pending.len(),
            1
        );
        assert_eq!(transcript.segments.len(), 1);
        assert!(transcript.translations.is_empty());
        assert!(server.journal.update(|t| t.segments.clear()).is_err());
        drop(release);
        assert_eq!(server.journal.transcript.lock().segments.len(), 1);
    }

    #[test]
    fn streaming_replay_revises_provisional_text_and_commits_once_on_same_socket() {
        let mut frames = 0usize;
        let journal = Arc::new(Journal::new("streaming-test", None, None));
        let server = LocalServer::start_prepared(
            Box::new(move || {
                Ok(Recognizer::Streaming(Box::new(move |samples, flush| {
                    frames += samples.len();
                    Ok(Some(StreamingUpdate {
                        segment: RawSegment {
                            start: 0.0,
                            end: frames as f64 / RATE as f64,
                            text: if flush {
                                "corrected final"
                            } else {
                                "draft hypothesis"
                            }
                            .into(),
                        },
                        is_final: flush,
                    }))
                })))
            }),
            None,
            "streaming-test".into(),
            "en".into(),
            "zh".into(),
            Arc::new(false.into()),
            journal,
        )
        .unwrap();
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        client
            .sender()
            .send((
                vec![0.1; getnotic_audio::REALTIME_CHUNK_FRAMES],
                RATE as u32,
            ))
            .unwrap();
        let RealtimeEvent::Interim(partial) =
            wait_for(&rx, |e| matches!(e, RealtimeEvent::Interim(_)))
        else {
            unreachable!()
        };
        assert!(partial.text.is_empty());
        assert_eq!(partial.temp, "draft hypothesis");
        assert!(server.journal.transcript.lock().segments.is_empty());
        assert!(client.stop().unwrap());
        let finals: Vec<_> = rx
            .try_iter()
            .filter_map(|e| {
                if let RealtimeEvent::Final(t) = e {
                    Some(t)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(finals.len(), 1);
        assert_eq!(partial.utterance_id, finals[0].utterance_id);
        let mut turns = Vec::new();
        for t in [&partial, &finals[0]] {
            crate::live_segments::apply(
                &mut turns,
                &crate::live_segments::LiveMessage {
                    speaker: t.speaker.clone(),
                    text: t.text.clone(),
                    temp: t.temp.clone(),
                    utterance_id: t.utterance_id.clone(),
                    is_final: t.is_final,
                    ..Default::default()
                },
            );
        }
        assert_eq!(turns[0].display_text(), "corrected final");
        assert_eq!(server.finish().segments.len(), 1);
    }

    #[test]
    fn metrics_distinguish_decode_time_audio_time_and_queue_depth() {
        let mut metrics = Metrics {
            audio_frames: RATE * 10,
            peak_queued_frames: RATE * 3,
            ..Default::default()
        };
        for _ in 0..300 {
            metrics.decoded(Duration::from_millis(10));
        }
        assert_eq!(metrics.recent_asr_seconds.len(), 256);
        let report = metrics.report();
        assert!((report["asr_rtf"].as_f64().unwrap() - 0.3).abs() < 0.00001);
        assert_eq!(report["recent_asr_call_p95_seconds"], 0.01);
        assert_eq!(report["peak_audio_queue_seconds"], 3.0);
    }

    /// Replays English speech through Apple Speech and the same socket as other models.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires installed Apple Speech resources and GETNOTIC_REPLAY_WAV"]
    fn replay_apple_speech_over_shared_websocket() {
        let _ = env_logger::builder().is_test(true).try_init();
        let wav = std::env::var("GETNOTIC_REPLAY_WAV").unwrap();
        let samples = getnotic_audio::read_mono_16k(std::path::Path::new(&wav)).unwrap();
        let cancel: Arc<AtomicBool> = Arc::new(false.into());
        let asr_cancel = cancel.clone();
        let server = LocalServer::start_prepared(
            Box::new(move || {
                Ok(Recognizer::Apple(AppleRecognizer {
                    language: "en".into(),
                    vocabulary: String::new(),
                    cancel: asr_cancel,
                    stream: Some(getnotic_platform::apple_language::SpeechStream::new(
                        "en", "",
                    )?),
                    frames: 0,
                    offset: 0.0,
                }))
            }),
            None,
            crate::APPLE_SPEECH.into(),
            "en".into(),
            "zh".into(),
            cancel,
            Arc::new(Journal::new(crate::APPLE_SPEECH, None, None)),
        )
        .unwrap();
        let (tx, rx) = unbounded();
        let mut config = config(&server);
        config.language = Some("en".into());
        config.target_language = None;
        let client = RealtimeTranscriber::start(config, 1, false, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        wait_for(&rx, |event| {
            matches!(event, RealtimeEvent::SessionUuidReceived)
        });
        let chunk_frames = getnotic_audio::REALTIME_CHUNK_FRAMES;
        let started = Instant::now();
        for (index, chunk) in samples.chunks(chunk_frames).enumerate() {
            let due =
                started + Duration::from_secs_f64((index * chunk_frames) as f64 / RATE as f64);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            assert!(
                client.sender().send((chunk.to_vec(), RATE as u32)).is_ok(),
                "{:?}",
                rx.try_iter().collect::<Vec<_>>()
            );
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let event = rx.recv_deadline(deadline).unwrap();
            match event {
                RealtimeEvent::Interim(ref t) if !t.temp.is_empty() => {
                    eprintln!(
                        "Apple Speech interim at {:.2}s: {}",
                        started.elapsed().as_secs_f64(),
                        t.temp
                    );
                    break;
                }
                RealtimeEvent::Error(error) => panic!("{error}"),
                _ => {}
            }
        }
        assert!(client.stop().unwrap());
        let transcript = server.finish();
        assert!(
            transcript
                .segments
                .iter()
                .any(|segment| segment.text.to_lowercase().contains("meeting"))
        );
        assert!(
            rx.try_iter()
                .any(|event| matches!(event, RealtimeEvent::Final(t) if !t.text.is_empty()))
        );
    }

    /// Replays an explicitly supplied fixture through the production socket/client.
    #[test]
    #[ignore = "requires GETNOTIC_REPLAY_ROOT, GETNOTIC_REPLAY_MODEL and GETNOTIC_REPLAY_WAV"]
    fn replay_installed_model_over_websocket() {
        let _ = env_logger::builder().is_test(true).try_init();
        let root = std::env::var("GETNOTIC_REPLAY_ROOT").unwrap();
        let model = std::env::var("GETNOTIC_REPLAY_MODEL").unwrap();
        let wav = std::env::var("GETNOTIC_REPLAY_WAV").unwrap();
        let samples = getnotic_audio::read_mono_16k(std::path::Path::new(&wav)).unwrap();
        assert!(!samples.is_empty(), "provide a nonempty speech fixture");
        let load_model = model.clone();
        let journal = Arc::new(Journal::new(&model, None, None));
        let server = LocalServer::start_prepared(
            Box::new(move || {
                let transcriber = getnotic_speech::Transcriber::load(
                    &getnotic_core::LibraryPaths::new(root),
                    &load_model,
                    4,
                )?;
                if let Some(mut stream) = transcriber.streaming_session(None) {
                    Ok(Recognizer::Streaming(Box::new(move |samples, flush| {
                        let _pin = &transcriber;
                        stream.accept(samples, flush)
                    })))
                } else {
                    Ok(Recognizer::Batch(Box::new(move |samples| {
                        transcriber.transcribe_samples(samples, None)
                    })))
                }
            }),
            None,
            model,
            "auto".into(),
            "en".into(),
            Arc::new(false.into()),
            journal,
        )
        .unwrap();
        let (tx, rx) = unbounded();
        let client = RealtimeTranscriber::start(config(&server), 1, false, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        wait_for(&rx, |e| matches!(e, RealtimeEvent::SessionUuidReceived));
        let started = Instant::now();
        let sender = client.sender();
        for (index, chunk) in samples
            .chunks(getnotic_audio::REALTIME_CHUNK_FRAMES)
            .enumerate()
        {
            let due = started + Duration::from_secs_f64(index as f64 * 0.12);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            sender.send((chunk.to_vec(), RATE as u32)).unwrap();
        }
        assert!(client.stop().unwrap());
        assert!(
            !server.finish().segments.is_empty(),
            "speech fixture produced no text"
        );
        eprintln!("{}", server.metrics.lock().report());
    }
}
