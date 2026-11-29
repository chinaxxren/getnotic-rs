use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, bounded};
use parking_lot::Mutex;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use getnotic_ai::getnotic_realtime::{GetNoticConfig, GetNoticSession};
use getnotic_ai::getnotic_realtime::{ServerEvent, Transcription};
use getnotic_audio::PcmChunker;

/// Owns the network side of real-time transcription. Audio capture only uses
/// `try_send`, so a slow network cannot block or stop recording.
pub struct RealtimeTranscriber {
    tx: Sender<AudioInput>,
    control: Sender<Control>,
    thread: Option<JoinHandle<Result<bool>>>,
}

type AudioInput = (Vec<f32>, u32);

enum Control {
    Pause,
    Resume,
    Stop,
}

#[derive(Clone, Debug)]
pub enum RealtimeEvent {
    Interim(Transcription),
    Final(Transcription),
    Started,
    SessionUuidReceived,
    Resumed,
    /// The server's meeting id, from `started` (or `stopped`).
    ServerMeeting(String),
    Error(String),
    Warning(String),
    SlowConnection(bool),
}

/// Shared transport latency: first sent audio to result callback, not UI paint time.
#[derive(Default, serde::Serialize)]
struct Latency {
    #[serde(skip)]
    first_audio: Option<Instant>,
    first_visible_ms: Option<f64>,
    first_committed_ms: Option<f64>,
    first_translation_ms: Option<f64>,
}
impl Latency {
    fn observe(&mut self, event: &RealtimeEvent) {
        let Some(started) = self.first_audio else {
            return;
        };
        if let RealtimeEvent::Interim(text) | RealtimeEvent::Final(text) = event {
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            if text.translation_status == "translation" && !text.text.is_empty() {
                self.first_translation_ms.get_or_insert(elapsed);
            } else if text.translation_status != "translation" {
                if !text.text.is_empty() || !text.temp.is_empty() {
                    self.first_visible_ms.get_or_insert(elapsed);
                }
                if !text.text.is_empty() {
                    self.first_committed_ms.get_or_insert(elapsed);
                }
            }
        }
    }
}

impl RealtimeTranscriber {
    pub fn start(
        config: GetNoticConfig,
        meeting_id: u64,
        monitor_connection: bool,
        events: impl Fn(RealtimeEvent) + Send + Sync + 'static,
    ) -> Result<Self> {
        // Keep a few seconds of audio during short network/WebSocket stalls;
        // capture remains non-blocking and the queue still has a fixed bound.
        let (tx, rx) = bounded::<AudioInput>(256);
        let (control, control_rx) = bounded(4);
        let thread = std::thread::Builder::new()
            .name("getnotic-realtime-transcriber".into())
            .spawn({
                move || {
                    let latency = Arc::new(Mutex::new(Latency::default()));
                    let observed = latency.clone();
                    let events: Arc<dyn Fn(RealtimeEvent) + Send + Sync> = Arc::new(move |event| {
                        observed.lock().observe(&event);
                        events(event);
                    });
                    let result = run(
                        config,
                        meeting_id,
                        monitor_connection,
                        rx,
                        control_rx,
                        events.clone(),
                        latency.clone(),
                    );
                    log::info!(
                        "realtime client latency: {}",
                        serde_json::to_string(&*latency.lock()).unwrap_or_default()
                    );
                    if let Err(error) = &result {
                        log::error!("realtime transcriber thread exited: {error:#}");
                        events(RealtimeEvent::Error(error.to_string()));
                    }
                    result
                }
            })
            .context("starting GetNotic real-time transcriber")?;
        Ok(Self {
            tx,
            control,
            thread: Some(thread),
        })
    }

    pub fn sender(&self) -> Sender<AudioInput> {
        self.tx.clone()
    }

    pub fn stop(mut self) -> Result<bool> {
        log::info!("realtime transcriber: stop requested");
        let _ = self.control.send(Control::Stop);
        if let Some(thread) = self.thread.take() {
            return thread
                .join()
                .map_err(|_| anyhow::anyhow!("Realtime transcriber panicked"))?;
        }
        Ok(false)
    }

    pub fn pause(&self) {
        log::info!("realtime transcriber: pause requested");
        if let Err(error) = self.control.send(Control::Pause) {
            log::error!("realtime transcriber: could not queue pause: {error}");
        }
    }

    pub fn resume(&self) {
        log::info!("realtime transcriber: resume requested");
        if let Err(error) = self.control.send(Control::Resume) {
            log::error!("realtime transcriber: could not queue resume: {error}");
        }
    }
}

impl Drop for RealtimeTranscriber {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.control.try_send(Control::Stop);
        }
    }
}

fn run(
    config: GetNoticConfig,
    meeting_id: u64,
    monitor_connection: bool,
    rx: Receiver<AudioInput>,
    control: Receiver<Control>,
    events: Arc<dyn Fn(RealtimeEvent) + Send + Sync>,
    latency: Arc<Mutex<Latency>>,
) -> Result<bool> {
    let mut session_config = config;
    let mut session = GetNoticSession::connect_with_retry(&session_config, 3)
        .context("connecting GetNotic real-time transcription")?;
    log::info!("realtime transcriber: websocket connected");
    session.start(&session_config, meeting_id)?;
    log::info!("realtime transcriber: start sent meeting_id={meeting_id}");
    session.set_read_timeout(std::time::Duration::from_millis(20))?;
    session.set_write_timeout(std::time::Duration::from_secs(5))?;
    let mut chunker = PcmChunker::new();
    let mut paused = false;
    let mut slow = false;
    if let (_, Some(uuid), _, _) = drain_events(&mut session, &events)? {
        session_config.session_uuid = Some(uuid);
    }
    loop {
        while let Ok(command) = control.try_recv() {
            match command {
                Control::Stop => {
                    log::info!("realtime transcriber: processing stop");
                    if paused {
                        let _ = session.close();
                        // Resume on the same protocol before stopping so delayed final
                        // text and translations are drained even after a pause.
                        session = reconnect(&session_config, &events)?;
                    }
                    while let Ok((samples, rate)) = rx.try_recv() {
                        send_samples(&mut session, &mut chunker, samples, rate, &latency)?;
                        let (_, uuid, _, _) = drain_events(&mut session, &events)?;
                        if let Some(uuid) = uuid {
                            session_config.session_uuid = Some(uuid);
                        }
                    }
                    if let Some(tail) = chunker.finish() {
                        session.send_audio(tail)?;
                    }
                    let stop_sent = match session.stop() {
                        Ok(()) => true,
                        Err(error) => {
                            log::warn!("realtime transcriber: websocket stop failed: {error:#}");
                            false
                        }
                    };
                    let mut stopped = false;
                    if stop_sent {
                        let deadline =
                            std::time::Instant::now() + std::time::Duration::from_secs(60);
                        while !stopped && std::time::Instant::now() < deadline {
                            let (_, uuid, _, server_stopped) = drain_events(&mut session, &events)?;
                            if let Some(uuid) = uuid {
                                session_config.session_uuid = Some(uuid);
                            }
                            stopped = server_stopped;
                            if !stopped {
                                std::thread::sleep(std::time::Duration::from_millis(20));
                            }
                        }
                    }
                    if !stopped {
                        // Release a sequential endpoint before its HTTP compatibility request.
                        let _ = session.close();
                        if session_config.session_uuid.is_some() {
                            log::warn!(
                                "realtime transcriber: websocket stop unconfirmed; using HTTP stop"
                            );
                            stop_via_http(&session_config)?;
                        } else {
                            log::warn!(
                                "realtime transcriber: websocket stop unconfirmed and no session UUID; skipping HTTP stop"
                            );
                        }
                    }
                    let _ = session.close();
                    return Ok(stopped);
                }
                Control::Pause if !paused => {
                    log::info!(
                        "realtime transcriber: processing pause session_uuid_present={}",
                        session_config.session_uuid.is_some()
                    );
                    // Capture a queued `started` event before closing the socket;
                    // otherwise an immediate pause cannot be resumed by UUID.
                    let (_, uuid, _, _) = drain_events(&mut session, &events)?;
                    if let Some(uuid) = uuid {
                        session_config.session_uuid = Some(uuid);
                    }
                    while let Ok((samples, rate)) = rx.try_recv() {
                        send_samples(&mut session, &mut chunker, samples, rate, &latency)?;
                    }
                    if let Some(tail) = chunker.finish() {
                        session.send_audio(tail)?;
                    }
                    session.pause().context("pausing realtime transcription")?;
                    log::info!("realtime transcriber: websocket pause sent");
                    // Keep draining in-flight results until resume reconnects.
                    paused = true;
                    while rx.try_recv().is_ok() {}
                    chunker = PcmChunker::new();
                }
                Control::Resume if paused => {
                    log::info!(
                        "realtime transcriber: processing resume session_uuid_present={}",
                        session_config.session_uuid.is_some()
                    );
                    while rx.try_recv().is_ok() {}
                    chunker = PcmChunker::new();
                    let _ = session.close();
                    session = reconnect(&session_config, &events)?;
                    paused = false;
                }
                _ => {}
            }
        }
        if paused {
            if let Ok((_, Some(uuid), _, _)) = drain_events(&mut session, &events) {
                session_config.session_uuid = Some(uuid);
            }
            if monitor_connection {
                update_connection_health(&mut session, &mut slow, &events)?;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        let (_, uuid, _, _) = drain_events(&mut session, &events)?;
        if let Some(uuid) = uuid {
            session_config.session_uuid = Some(uuid);
        }
        if monitor_connection {
            update_connection_health(&mut session, &mut slow, &events)?;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            // Microphones usually capture at 44.1 or 48 kHz; the server expects
            // 16 kHz mono PCM, so other rates are resampled instead of dropped.
            Ok((samples, rate)) if rate > 0 => {
                if send_samples(&mut session, &mut chunker, samples, rate, &latency)? {
                    let (_, uuid, _, _) = drain_events(&mut session, &events)?;
                    if let Some(uuid) = uuid {
                        session_config.session_uuid = Some(uuid);
                    }
                }
            }
            Ok(_) => {}
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(tail) = chunker.finish() {
        session.send_audio(tail)?;
    }
    session.stop()?;
    for _ in 0..20 {
        if !drain_events(&mut session, &events)?.0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(false)
}

fn update_connection_health(
    session: &mut GetNoticSession,
    slow: &mut bool,
    events: &Arc<dyn Fn(RealtimeEvent) + Send + Sync>,
) -> Result<()> {
    let current = session.probe_connection()?;
    if current != *slow {
        *slow = current;
        events(RealtimeEvent::SlowConnection(current));
    }
    Ok(())
}

fn send_samples(
    session: &mut GetNoticSession,
    chunker: &mut PcmChunker,
    samples: Vec<f32>,
    rate: u32,
    latency: &Mutex<Latency>,
) -> Result<bool> {
    if rate == 0 {
        return Ok(false);
    }
    if !samples.is_empty() {
        latency.lock().first_audio.get_or_insert_with(Instant::now);
    }
    let samples = if rate == 16_000 {
        samples
    } else {
        getnotic_audio::resample(&samples, rate, 16_000)
    };
    let chunks = chunker.push(&samples);
    let sent = !chunks.is_empty();
    for chunk in chunks {
        session.send_audio(chunk)?;
    }
    Ok(sent)
}

fn reconnect(
    config: &GetNoticConfig,
    events: &Arc<dyn Fn(RealtimeEvent) + Send + Sync>,
) -> Result<GetNoticSession> {
    let uuid = config
        .session_uuid
        .as_deref()
        .ok_or_else(|| anyhow!("Cannot resume without session UUID"))?;
    let mut session = GetNoticSession::connect_with_retry(config, 3)?;
    session.set_read_timeout(std::time::Duration::from_millis(20))?;
    session.set_write_timeout(std::time::Duration::from_secs(5))?;
    session.resume(uuid)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if drain_events(&mut session, events)?.2 {
            return Ok(session);
        }
    }
    bail!("Timed out waiting for resumed event")
}

fn stop_via_http(config: &GetNoticConfig) -> Result<()> {
    let (endpoint, session_uuid) = http_stop_request(config)?;
    log::info!("realtime transcriber: calling HTTP stop with session UUID");
    let mut builder =
        ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(15)));
    if getnotic_core::access::is_loopback_url(&endpoint) {
        builder = builder.proxy(None);
    }
    let agent = ureq::Agent::new_with_config(builder.build());
    let response: serde_json::Value = agent
        .post(&endpoint)
        .header("Authorization", &format!("Bearer {}", config.bearer_token))
        .send_json(serde_json::json!({ "session_uuid": session_uuid }))
        .context("sending GetNotic HTTP stop")?
        .body_mut()
        .read_json()
        .context("reading GetNotic HTTP stop response")?;
    if response.get("success").and_then(serde_json::Value::as_bool) != Some(true) {
        bail!("GetNotic HTTP stop was not confirmed");
    }
    log::info!("realtime transcriber: HTTP stop confirmed");
    Ok(())
}

fn http_stop_request(config: &GetNoticConfig) -> Result<(String, &str)> {
    let session_uuid = config
        .session_uuid
        .as_deref()
        .filter(|uuid| !uuid.trim().is_empty())
        .ok_or_else(|| anyhow!("cannot stop GetNotic session without session UUID"))?;
    let endpoint = config
        .websocket_url
        .split("/ws")
        .next()
        .and_then(|origin| {
            origin
                .strip_prefix("wss://")
                .map(|rest| format!("https://{rest}"))
                .or_else(|| {
                    origin
                        .strip_prefix("ws://")
                        .map(|rest| format!("http://{rest}"))
                })
        })
        .ok_or_else(|| anyhow!("cannot derive GetNotic HTTP stop endpoint"))?;
    Ok((format!("{endpoint}/ws/stop"), session_uuid))
}

fn drain_events(
    session: &mut GetNoticSession,
    events: &Arc<dyn Fn(RealtimeEvent) + Send + Sync>,
) -> Result<(bool, Option<String>, bool, bool)> {
    let mut received = false;
    let mut uuid = None;
    let mut resumed = false;
    let mut stopped = false;
    while let Some(event) = session.recv_nonblocking()? {
        received = true;
        match event {
            ServerEvent::Transcription { data } if data.is_final => {
                events(RealtimeEvent::Final(data))
            }
            ServerEvent::Transcription { data } => events(RealtimeEvent::Interim(data)),
            ServerEvent::Started { data } => {
                let session_uuid = getnotic_ai::getnotic_realtime::session_uuid(&data);
                log::info!(
                    "realtime transcriber: server event started session_uuid_present={} meeting_id_present={}",
                    getnotic_ai::getnotic_realtime::session_uuid(&data).is_some(),
                    getnotic_ai::getnotic_realtime::server_meeting_id(&data).is_some()
                );
                events(RealtimeEvent::Started);
                if let Some(value) = session_uuid {
                    events(RealtimeEvent::SessionUuidReceived);
                    uuid = Some(value.clone());
                }
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(RealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Resumed { data } => {
                log::info!(
                    "realtime transcriber: server event resumed session_uuid_present={} meeting_id_present={}",
                    getnotic_ai::getnotic_realtime::session_uuid(&data).is_some(),
                    getnotic_ai::getnotic_realtime::server_meeting_id(&data).is_some()
                );
                resumed = true;
                events(RealtimeEvent::Resumed);
                if let Some(value) = getnotic_ai::getnotic_realtime::session_uuid(&data) {
                    uuid = Some(value.clone());
                }
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(RealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Stopped { data } => {
                stopped = true;
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(RealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Error { error, data } => {
                let recoverable = data.as_ref().is_some_and(|d| d["recoverable"] == true);
                let message = error
                    .or_else(|| data.map(|value| value.to_string()))
                    .unwrap_or_else(|| "unknown error".into());
                log::error!("realtime transcriber: server error {message}");
                if recoverable {
                    events(RealtimeEvent::Warning(message));
                } else {
                    bail!(message);
                }
            }
            _ => {}
        }
        if stopped {
            break;
        }
    }
    Ok((received, uuid, resumed, stopped))
}

#[cfg(test)]
mod tests {
    use super::{Latency, RealtimeEvent, http_stop_request};
    use getnotic_ai::getnotic_realtime::GetNoticConfig;

    fn config(websocket_url: &str, session_uuid: Option<&str>) -> GetNoticConfig {
        GetNoticConfig {
            websocket_url: websocket_url.into(),
            bearer_token: "token".into(),
            user_id: "user".into(),
            language: None,
            target_language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: session_uuid.map(str::to_owned),
        }
    }

    #[test]
    fn latency_tracks_provisional_committed_and_translated_results_separately() {
        let mut metrics = Latency {
            first_audio: Some(std::time::Instant::now()),
            ..Default::default()
        };
        let mut text: getnotic_ai::getnotic_realtime::Transcription =
            serde_json::from_value(serde_json::json!({"temp":"draft"})).unwrap();
        metrics.observe(&RealtimeEvent::Interim(text.clone()));
        assert!(metrics.first_visible_ms.is_some());
        assert!(metrics.first_committed_ms.is_none());
        text.temp.clear();
        text.text = "final".into();
        metrics.observe(&RealtimeEvent::Final(text.clone()));
        assert!(metrics.first_committed_ms.is_some());
        assert!(metrics.first_translation_ms.is_none());
        text.translation_status = "translation".into();
        metrics.observe(&RealtimeEvent::Final(text));
        assert!(metrics.first_translation_ms.is_some());
        let json = serde_json::to_string(&metrics).unwrap();
        assert!(!json.contains("draft") && !json.contains("final"));
    }

    #[test]
    fn http_stop_requires_session_uuid_and_uses_http_scheme() {
        assert!(http_stop_request(&config("wss://example.test/ws/transcription", None)).is_err());
        assert_eq!(
            http_stop_request(&config(
                "wss://example.test/ws/transcription",
                Some("session-1")
            ))
            .unwrap(),
            ("https://example.test/ws/stop".into(), "session-1")
        );
        assert_eq!(
            http_stop_request(&config(
                "ws://192.168.1.106:3000/ws/transcription",
                Some("s")
            ))
            .unwrap()
            .0,
            "http://192.168.1.106:3000/ws/stop"
        );
    }
}
