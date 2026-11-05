use anyhow::{Context, Result, anyhow};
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
        let (tx, rx) = bounded::<AudioInput>(32);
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
    if let (_, Some(uuid), _) = drain_events(&mut session, &events)? {
        session_config.session_uuid = Some(uuid);
    }
    loop {
        while let Ok(command) = control.try_recv() {
            match command {
                Control::Stop => {
                    log::info!("realtime transcriber: processing stop");
                    let _ = session.stop();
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
                    let (_, uuid, _) = drain_events(&mut session, &events)?;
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
                        let (_, uuid, confirmed) = drain_events(&mut resumed, &events)?;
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
        let (_, uuid, _) = drain_events(&mut session, &events)?;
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
                    let (_, uuid, _) = drain_events(&mut session, &events)?;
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

fn drain_events(
    session: &mut GetNoticSession,
    events: &Arc<dyn Fn(GetNoticRealtimeEvent) + Send + Sync>,
) -> Result<(bool, Option<String>, bool)> {
    let mut received = false;
    let mut uuid = None;
    let mut resumed = false;
    while let Some(event) = session.recv_nonblocking()? {
        received = true;
        match event {
            ServerEvent::Transcription { data } if data.is_final => {
                events(GetNoticRealtimeEvent::Final(data))
            }
            ServerEvent::Transcription { data } => events(GetNoticRealtimeEvent::Interim(data)),
            ServerEvent::Started { data } => {
                log::info!(
                    "realtime transcriber: server event started session_uuid_present={} meeting_id_present={}",
                    getnotic_ai::getnotic_realtime::session_uuid(&data).is_some(),
                    getnotic_ai::getnotic_realtime::server_meeting_id(&data).is_some()
                );
                events(GetNoticRealtimeEvent::Started);
                if let Some(value) = getnotic_ai::getnotic_realtime::session_uuid(&data) {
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
    Ok((received, uuid, resumed))
}
