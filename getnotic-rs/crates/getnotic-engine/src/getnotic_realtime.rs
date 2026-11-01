use std::sync::Arc;
use std::thread::JoinHandle;
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender, bounded};

use getnotic_ai::getnotic_realtime::{GetNoticConfig, GetNoticSession};
use getnotic_ai::getnotic_realtime::{ServerEvent, Transcription};
use getnotic_audio::PcmChunker;

/// Owns the network side of real-time transcription. Audio capture only uses
/// `try_send`, so a slow network cannot block or stop recording.
pub struct GetNoticRealtimeTranscriber {
    tx: Sender<AudioInput>,
    stop: Sender<()>,
    thread: Option<JoinHandle<Result<()>>>,
}

type AudioInput = (Vec<f32>, u32);

#[derive(Clone, Debug)]
pub enum GetNoticRealtimeEvent {
    Interim(Transcription),
    Final(Transcription),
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
        let (stop, stop_rx) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("getnotic-realtime-transcriber".into())
            .spawn({
                move || run(config, meeting_id, rx, stop_rx, Arc::new(events))
            })
            .context("starting GetNotic real-time transcriber")?;
        Ok(Self { tx, stop, thread: Some(thread) })
    }

    pub fn sender(&self) -> Sender<AudioInput> { self.tx.clone() }

    pub fn stop(mut self) -> Result<()> {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            thread.join().map_err(|_| anyhow::anyhow!("GetNotic transcriber panicked"))??;
        }
        Ok(())
    }
}

fn run(
    config: GetNoticConfig,
    meeting_id: u64,
    rx: Receiver<AudioInput>,
    stop: Receiver<()>,
    events: Arc<dyn Fn(GetNoticRealtimeEvent) + Send + Sync>,
) -> Result<()> {
    let mut session = GetNoticSession::connect_with_retry(&config, 3)
        .context("connecting GetNotic real-time transcription")?;
    session.start(&config, meeting_id)?;
    session.set_read_timeout(std::time::Duration::from_millis(20))?;
    let mut chunker = PcmChunker::new();
    loop {
        if stop.try_recv().is_ok() { break; }
        drain_events(&mut session, &events)?;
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
                    drain_events(&mut session, &events)?;
                }
            }
            Ok(_) => {}
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
    if let Some(tail) = chunker.finish() { session.send_audio(tail)?; }
    session.stop()?;
    for _ in 0..20 {
        if matches!(drain_events(&mut session, &events)?, false) { break; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

fn drain_events(
    session: &mut GetNoticSession,
    events: &Arc<dyn Fn(GetNoticRealtimeEvent) + Send + Sync>,
) -> Result<bool> {
    let mut received = false;
    while let Some(event) = session.recv_nonblocking()? {
        received = true;
        match event {
            ServerEvent::Transcription { data } if data.is_final => events(GetNoticRealtimeEvent::Final(data)),
            ServerEvent::Transcription { data } => events(GetNoticRealtimeEvent::Interim(data)),
            ServerEvent::Started { data } | ServerEvent::Stopped { data } => {
                if let Some(id) = getnotic_ai::getnotic_realtime::server_meeting_id(&data) {
                    events(GetNoticRealtimeEvent::ServerMeeting(id));
                }
            }
            ServerEvent::Error { error, data } => events(GetNoticRealtimeEvent::Error(
                error.or_else(|| data.map(|value| value.to_string())).unwrap_or_else(|| "unknown error".into()),
            )),
            _ => {}
        }
    }
    Ok(received)
}
