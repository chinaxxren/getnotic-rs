use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, bounded};
use std::sync::Arc;
use std::thread::JoinHandle;

use getnotic_ai::getnotic_realtime::{GetNoticConfig, GetNoticSession};
use getnotic_ai::getnotic_realtime::{ServerEvent, Transcription};
use getnotic_audio::PcmChunker;

/// Owns the network side of real-time transcription. Audio capture only uses
/// `try_send`, so a slow network cannot block or stop recording.
pub struct GetNoticRealtimeTranscriber {
    tx: Sender<AudioInput>,
    control: Sender<Control>,
    thread: Option<JoinHandle<Result<()>>>,
}

type AudioInput = (Vec<f32>, u32);

enum Control {
    Pause,
    Resume,
    Stop,
}

#[derive(Clone, Debug)]
pub enum GetNoticRealtimeEvent {
    Interim(Transcription),
    Final(Transcription),
    Started,
    SessionUuidReceived,
    Resumed,
    /// The server's meeting id, from `started` (or `stopped`).
    ServerMeeting(String),
    Error(String),
}

impl GetNoticRealtimeTranscriber {
    pub fn start(
        config: GetNoticConfig,
        meeting_id: u64,
        events: impl Fn(GetNoticRealtimeEvent) + Send + Sync + 'static,
    ) -> Result<Self> {
        // Keep a few seconds of audio during short network/WebSocket stalls;
        // capture remains non-blocking and the queue still has a fixed bound.
        let (tx, rx) = bounded::<AudioInput>(256);
        let (control, control_rx) = bounded(4);
        let thread = std::thread::Builder::new()
            .name("getnotic-realtime-transcriber".into())
            .spawn({
                move || {
                    let result = run(config, meeting_id, rx, control_rx, Arc::new(events));
                    if let Err(error) = &result {
                        log::error!("realtime transcriber thread exited: {error:#}");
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

    pub fn stop(mut self) -> Result<()> {
        log::info!("realtime transcriber: stop requested");
        let _ = self.control.send(Control::Stop);
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("GetNotic transcriber panicked"))??;
        }
        Ok(())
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

fn run(
    config: GetNoticConfig,
    meeting_id: u64,
    rx: Receiver<AudioInput>,
    control: Receiver<Control>,
    events: Arc<dyn Fn(GetNoticRealtimeEvent) + Send + Sync>,
) -> Result<()> {
    let mut session_config = config;
    let mut session = GetNoticSession::connect_with_retry(&session_config, 3)
        .context("connecting GetNotic real-time transcription")?;
    log::info!("realtime transcriber: websocket connected");
    session.start(&session_config, meeting_id)?;
    log::info!("realtime transcriber: start sent meeting_id={meeting_id}");
    session.set_read_timeout(std::time::Duration::from_millis(20))?;
    let mut chunker = PcmChunker::new();
    let mut paused = false;
    if let (_, Some(uuid), _, _) = drain_events(&mut session, &events)? {
        session_config.session_uuid = Some(uuid);
    }
    loop {
        while let Ok(command) = control.try_recv() {
            match command {
                Control::Stop => {
                    log::info!("realtime transcriber: processing stop");
                    if paused {
                        if session_config.session_uuid.is_some() {
                            stop_via_http(&session_config)?;
                        } else {
                            log::warn!(
                                "realtime transcriber: paused stop has no session UUID; skipping HTTP stop"
                            );
                        }
                        let _ = session.close();
                        return Ok(());
                    }
                    while let Ok((samples, rate)) = rx.try_recv() {
                        if rate == 0 {
                            continue;
                        }
                        let samples = if rate == 16_000 {
                            samples
                        } else {
                            getnotic_audio::resample(&samples, rate, 16_000)
                        };
                        for chunk in chunker.push(&samples) {
                            session.send_audio(chunk)?;
                            let (_, uuid, _, _) = drain_events(&mut session, &events)?;
                            if let Some(uuid) = uuid {
                                session_config.session_uuid = Some(uuid);
                            }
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
                            std::time::Instant::now() + std::time::Duration::from_secs(5);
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
                    return Ok(());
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
                    session.pause().context("pausing realtime transcription")?;
                    log::info!("realtime transcriber: websocket pause sent");
                    let _ = session.close();
                    paused = true;
                    while rx.try_recv().is_ok() {}
                    chunker = PcmChunker::new();
                }
                Control::Resume if paused => {
                    log::info!(
                        "realtime transcriber: processing resume session_uuid_present={}",
                        session_config.session_uuid.is_some()
                    );
                    let Some(session_uuid) = session_config.session_uuid.clone() else {
                        return Err(anyhow!(
                            "cannot resume realtime transcription without session UUID"
                        ));
                    };
                    session_config.session_uuid = Some(session_uuid.clone());
                    let mut resumed = GetNoticSession::connect_with_retry(&session_config, 3)?;
                    resumed.set_read_timeout(std::time::Duration::from_millis(20))?;
                    resumed.resume(&session_uuid)?;
                    log::info!(
                        "realtime transcriber: websocket resume sent session_uuid_present=true"
                    );
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
                    loop {
                        let (_, uuid, confirmed, _) = drain_events(&mut resumed, &events)?;
                        if let Some(uuid) = uuid {
                            session_config.session_uuid = Some(uuid);
                        }
                        if confirmed {
                            log::info!("realtime transcriber: resume confirmed by server");
                            break;
                        }
                        if std::time::Instant::now() >= deadline {
                            anyhow::bail!("timed out waiting for server resumed event");
                        }
                        if matches!(
                            control.recv_timeout(std::time::Duration::from_millis(50)),
                            Ok(Control::Stop)
                        ) {
                            let _ = resumed.close();
                            return Ok(());
                        }
                    }
                    session = resumed;
                    paused = false;
                    while rx.try_recv().is_ok() {}
                    chunker = PcmChunker::new();
                }
                _ => {}
            }
        }
        if paused {
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        let (_, uuid, _, _) = drain_events(&mut session, &events)?;
        if let Some(uuid) = uuid {
            session_config.session_uuid = Some(uuid);
        }
        match rx.recv_timeout(std::time::Duration::from_millis(50)) {
            // Microphones usually capture at 44.1 or 48 kHz; the server expects
            // 16 kHz mono PCM, so other rates are resampled instead of dropped.
            Ok((samples, rate)) if rate > 0 => {
                let samples = if rate == 16_000 {
                    samples
                } else {
                    getnotic_audio::resample(&samples, rate, 16_000)
                };
                for chunk in chunker.push(&samples) {
                    session.send_audio(chunk)?;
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
    Ok(())
}

fn stop_via_http(config: &GetNoticConfig) -> Result<()> {
    let (endpoint, session_uuid) = http_stop_request(config)?;
    log::info!("realtime transcriber: calling HTTP stop with session UUID");
    let response: serde_json::Value = ureq::post(&endpoint)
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
    events: &Arc<dyn Fn(GetNoticRealtimeEvent) + Send + Sync>,
) -> Result<(bool, Option<String>, bool, bool)> {
    let mut received = false;
    let mut uuid = None;
    let mut resumed = false;
    let mut stopped = false;
    while let Some(event) = session.recv_nonblocking()? {
        received = true;
        match event {
            ServerEvent::Transcription { data } if data.is_final => {
                events(GetNoticRealtimeEvent::Final(data))
            }
            ServerEvent::Transcription { data } => events(GetNoticRealtimeEvent::Interim(data)),
            ServerEvent::Started { data } => {
                let session_uuid = getnotic_ai::getnotic_realtime::session_uuid(&data);
                log::info!(
                    "realtime transcriber: server event started session_uuid_present={} meeting_id_present={}",
                    getnotic_ai::getnotic_realtime::session_uuid(&data).is_some(),
                    getnotic_ai::getnotic_realtime::server_meeting_id(&data).is_some()
                );
                events(GetNoticRealtimeEvent::Started);
                if let Some(value) = session_uuid {
                    events(GetNoticRealtimeEvent::SessionUuidReceived);
                    uuid = Some(value.clone());
                }
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(GetNoticRealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Resumed { data } => {
                log::info!(
                    "realtime transcriber: server event resumed session_uuid_present={} meeting_id_present={}",
                    getnotic_ai::getnotic_realtime::session_uuid(&data).is_some(),
                    getnotic_ai::getnotic_realtime::server_meeting_id(&data).is_some()
                );
                resumed = true;
                events(GetNoticRealtimeEvent::Resumed);
                if let Some(value) = getnotic_ai::getnotic_realtime::session_uuid(&data) {
                    uuid = Some(value.clone());
                }
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(GetNoticRealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Stopped { data } => {
                stopped = true;
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(GetNoticRealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Error { error, data } => {
                let message = error
                    .or_else(|| data.map(|value| value.to_string()))
                    .unwrap_or_else(|| "unknown error".into());
                log::error!("realtime transcriber: server error {message}");
                events(GetNoticRealtimeEvent::Error(message));
            }
            _ => {}
        }
    }
    Ok((received, uuid, resumed, stopped))
}

#[cfg(test)]
mod tests {
    use super::http_stop_request;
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
