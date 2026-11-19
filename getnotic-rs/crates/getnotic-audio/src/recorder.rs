//! Meeting recording: `mic.wav` ("Me") and `system.wav` ("Them") on one timeline.
//!
//! Streams live on a control thread (cpal streams are not `Send` everywhere),
//! which also reconnects a lost microphone and follows the default output
//! device. Each track has its own writer thread. `Recorder` itself only holds
//! channels and counters, so it is `Send` and can sit behind a mutex.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use parking_lot::Mutex;

use crate::capture::{StreamFlags, open_stream, resolve_input_device};
use crate::system::SystemCapture;
use crate::track::{ChunkSink, RealtimeMixInput, TrackState, TrackWriter};

pub const MIC_FILE: &str = "mic.wav";
pub const SYSTEM_FILE: &str = "system.wav";

/// A source counts as recently active within this window (`RecordingMemoryHealthSnapshot.isRecent`).
const RECENT_MS: u64 = 10_000;
/// A microphone that delivers nothing for this long is reopened.
const MIC_STALL_MS: u64 = 3_000;
/// The Linux monitor delivers silence continuously; nothing for this long means it broke.
const SYSTEM_STALL_MS: u64 = 5_000;
const CONTROL_TICK: Duration = Duration::from_millis(250);
const START_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, Default)]
pub struct RecorderOptions {
    /// Stored microphone id (see [`crate::AudioDevice::id`]) or name; `None` or
    /// empty records from the system default input.
    pub mic_device: Option<String>,
    /// Record what the computer plays (`settings.recordSystemAudio`).
    pub capture_system: bool,
    pub capture_microphone: bool,
    pub realtime_tx: Option<Sender<(Vec<f32>, u32)>>,
    /// Shared pause gate for remote live transcription. Capture stays paused
    /// until the server confirms that a session has resumed.
    pub pause_gate: Option<Arc<AtomicBool>>,
}

/// Current loudness, 0–1, for the 20-segment meters.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    pub mic: f32,
    pub system: f32,
}

/// One source in the recording health strip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrackHealth {
    ReceivingAudio,
    WaitingForAudio,
    NoRecentAudio,
    /// System audio arrives but is silent.
    Silent,
    /// System audio is off or could not be captured.
    NotAttached,
    Stopped,
    /// Reconnecting the microphone; `attempt` starts at 1.
    Recovering {
        attempt: u32,
    },
    Degraded(String),
}

impl TrackHealth {
    /// The macOS health strip wording (without the attempt number or detail).
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReceivingAudio => "Receiving audio",
            Self::WaitingForAudio => "Waiting for audio",
            Self::NoRecentAudio => "No recent audio",
            Self::Silent => "Silent",
            Self::NotAttached => "Not attached",
            Self::Stopped => "Stopped",
            Self::Recovering { .. } => "Recovering",
            Self::Degraded(_) => "Degraded",
        }
    }

    pub fn is_good(&self) -> bool {
        matches!(self, Self::ReceivingAudio)
    }
}

impl fmt::Display for TrackHealth {
    /// Full wording: "Recovering (attempt 2)", "Degraded: …".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recovering { attempt } => write!(f, "Recovering (attempt {attempt})"),
            Self::Degraded(detail) => write!(f, "Degraded: {detail}"),
            other => f.write_str(other.label()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackStatus {
    pub mic: TrackHealth,
    pub system: TrackHealth,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordingResult {
    pub mic: Option<PathBuf>,
    pub system: Option<PathBuf>,
    pub mic_seconds: f64,
    pub system_seconds: f64,
    pub has_system_audio: bool,
    pub warnings: Vec<String>,
}

impl RecordingResult {
    fn normalize_tracks(&mut self, dir: &Path) {
        if let (Some(mic), Some(system)) = (self.mic.clone(), self.system.clone()) {
            match merge_tracks_to_single(&mic, &system) {
                Ok(()) => {
                    self.mic = Some(mic);
                    self.system = None;
                    self.mic_seconds = self.mic_seconds.max(self.system_seconds);
                    self.system_seconds = 0.0;
                    self.has_system_audio = false;
                }
                Err(error) => {
                    self.mic = Some(mic);
                    self.system = Some(system);
                    self.warnings
                        .push(format!("Could not merge audio tracks: {error:#}"));
                }
            }
        } else if self.mic.is_none() {
            if let Some(system) = self.system.take() {
                let mic = dir.join(MIC_FILE);
                if std::fs::rename(&system, &mic).is_ok() {
                    self.mic = Some(mic);
                    self.mic_seconds = self.system_seconds;
                    self.system_seconds = 0.0;
                } else {
                    self.system = Some(system);
                }
            }
        }
        self.has_system_audio = self.system.is_some();
    }

    /// The longer track (`meeting.recordedDuration`).
    pub fn duration_seconds(&self) -> f64 {
        self.mic_seconds.max(self.system_seconds)
    }
}

enum Control {
    Stop,
}

struct StartReport {
    mic: Option<Result<(), String>>,
    system: Option<Result<(), String>>,
    warnings: Vec<String>,
}

pub struct Recorder {
    dir: PathBuf,
    origin: Instant,
    mic: Option<TrackWriter>,
    system: Option<TrackWriter>,
    mic_state: Arc<TrackState>,
    system_state: Option<Arc<TrackState>>,
    control_tx: Sender<Control>,
    control: Option<JoinHandle<()>>,
    warnings: Arc<Mutex<Vec<String>>>,
    has_system_audio: bool,
    capture_microphone: bool,
    realtime_mixer: Option<JoinHandle<()>>,
    paused: Arc<AtomicBool>,
    paused_since: Mutex<Option<Instant>>,
    paused_total: Mutex<Duration>,
    realtime_dropped_buffers: Arc<AtomicU64>,
}

impl Recorder {
    /// Starts recording into `dir` (created if needed). The microphone must
    /// open unless system audio does; a system-audio failure records the
    /// microphone alone with a warning, as on macOS.
    pub fn start(dir: &Path, options: RecorderOptions) -> Result<Recorder> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("could not create {}", dir.display()))?;
        let origin = Instant::now();
        let mic =
            TrackWriter::create(&dir.join(MIC_FILE), origin).context("could not create mic.wav")?;
        let system = if options.capture_system {
            Some(
                TrackWriter::create(&dir.join(SYSTEM_FILE), origin)
                    .context("could not create system.wav")?,
            )
        } else {
            None
        };
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let paused = options.pause_gate.clone().unwrap_or_default();
        let (control_tx, control_rx) = crossbeam_channel::unbounded();
        let (report_tx, report_rx) = crossbeam_channel::bounded(1);
        let mut realtime_mixer = None;
        let realtime_dropped_buffers = Arc::new(AtomicU64::new(0));
        let mix_tx = if options.capture_microphone && options.capture_system {
            let (mix_tx, mix_rx) = crossbeam_channel::bounded(256);
            let realtime_tx = options.realtime_tx.clone();
            let mixer_origin = origin;
            let mixer_paused = paused.clone();
            let mixer_dropped = realtime_dropped_buffers.clone();
            realtime_mixer = realtime_tx.map(|tx| {
                std::thread::spawn(move || {
                    run_realtime_mixer(mix_rx, tx, mixer_origin, mixer_paused, mixer_dropped)
                })
            });
            realtime_mixer.as_ref().map(|_| mix_tx)
        } else {
            None
        };
        let mic_sink = if options.capture_microphone {
            if let Some(tx) = &mix_tx {
                Some(mic.realtime_mix_sink(tx.clone(), false, paused.clone()))
            } else {
                Some(match &options.realtime_tx {
                    Some(tx) => mic.realtime_sink(tx.clone(), paused.clone()),
                    None => mic.sink(paused.clone()),
                })
            }
        } else {
            None
        };
        let system_sink =
            system.as_ref().map(
                |track| match (&options.realtime_tx, options.capture_microphone) {
                    (_, true) if mix_tx.is_some() => {
                        track.realtime_mix_sink(mix_tx.clone().unwrap(), true, paused.clone())
                    }
                    (Some(tx), false) => track.realtime_sink(tx.clone(), paused.clone()),
                    _ => track.sink(paused.clone()),
                },
            );
        let thread_warnings = Arc::clone(&warnings);
        let mic_device = options.mic_device.clone();
        let control = std::thread::Builder::new()
            .name("getnotic-recorder".into())
            .spawn(move || {
                run_control(
                    mic_device,
                    mic_sink,
                    system_sink,
                    control_rx,
                    report_tx,
                    thread_warnings,
                )
            })
            .context("could not start the recorder thread")?;

        let report: StartReport = match report_rx.recv_timeout(START_TIMEOUT) {
            Ok(report) => report,
            Err(_) => StartReport {
                mic: options
                    .capture_microphone
                    .then(|| Err("the audio system did not respond".into())),
                system: system
                    .as_ref()
                    .map(|_| Err("the audio system did not respond".into())),
                warnings: Vec::new(),
            },
        };
        let mic_state = Arc::clone(&mic.state);
        let system_state = system.as_ref().map(|s| Arc::clone(&s.state));
        let mut recorder = Recorder {
            dir: dir.to_path_buf(),
            origin,
            mic: Some(mic),
            system,
            mic_state,
            system_state,
            control_tx,
            control: Some(control),
            warnings,
            has_system_audio: false,
            capture_microphone: options.capture_microphone,
            realtime_mixer,
            paused,
            paused_since: Mutex::new(None),
            paused_total: Mutex::new(Duration::ZERO),
            realtime_dropped_buffers,
        };
        recorder.warnings.lock().extend(report.warnings);
        let system_ok = match &report.system {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                let message =
                    format!("System audio capture failed ({error}) — recording mic only.");
                log::warn!("audio: {message}");
                recorder.warnings.lock().push(message);
                recorder.drop_system_track();
                false
            }
            None => false,
        };
        recorder.has_system_audio = system_ok;
        if let Some(Err(error)) = &report.mic {
            if !system_ok {
                recorder.shutdown(Instant::now());
                let _ = std::fs::remove_file(dir.join(MIC_FILE));
                return Err(anyhow!("Could not start the microphone: {error}"));
            }
            let message =
                format!("Microphone capture failed ({error}) — recording system audio only.");
            log::warn!("audio: {message}");
            recorder.warnings.lock().push(message);
            if let Some(mic) = recorder.mic.take() {
                let _ = mic.finish(Instant::now());
            }
            let _ = std::fs::remove_file(dir.join(MIC_FILE));
        }
        if options.capture_system && !system_ok && !options.capture_microphone {
            let error = report
                .system
                .as_ref()
                .and_then(|r| r.as_ref().err())
                .cloned()
                .unwrap_or_else(|| "system audio capture did not start".into());
            recorder.shutdown(Instant::now());
            let _ = std::fs::remove_file(dir.join(MIC_FILE));
            let _ = std::fs::remove_file(dir.join(SYSTEM_FILE));
            return Err(anyhow!(error)).context("opening system audio capture");
        }
        Ok(recorder)
    }

    fn drop_system_track(&mut self) {
        if let Some(system) = self.system.take() {
            let path = system.path.clone();
            let _ = system.finish(Instant::now());
            let _ = std::fs::remove_file(path);
        }
        self.system_state = None;
    }

    /// True when system capture attached at start; false means a mic-only recording.
    pub fn has_system_audio(&self) -> bool {
        self.has_system_audio
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn elapsed(&self) -> Duration {
        let now = Instant::now();
        let paused_total = *self.paused_total.lock();
        let current_pause = self
            .paused_since
            .lock()
            .as_ref()
            .map(|started| now.saturating_duration_since(*started))
            .unwrap_or_default();
        now.saturating_duration_since(self.origin)
            .saturating_sub(paused_total)
            .saturating_sub(current_pause)
    }

    pub fn levels(&self) -> Levels {
        Levels {
            mic: if self.capture_microphone {
                self.mic_state.level()
            } else {
                0.0
            },
            system: self.system_state.as_ref().map_or(0.0, |s| s.level()),
        }
    }

    pub fn status(&self) -> TrackStatus {
        TrackStatus {
            mic: if self.capture_microphone {
                mic_health(&self.mic_state)
            } else {
                TrackHealth::Stopped
            },
            system: match &self.system_state {
                Some(state) => system_health(state),
                None => TrackHealth::NotAttached,
            },
        }
    }

    /// Warnings so far (system capture failure, microphone fallback).
    pub fn warnings(&self) -> Vec<String> {
        self.warnings.lock().clone()
    }

    pub fn pause(&self) {
        if !self.paused.swap(true, Ordering::AcqRel) {
            *self.paused_since.lock() = Some(Instant::now());
        }
    }

    pub fn resume(&self) {
        if self.paused.swap(false, Ordering::AcqRel)
            && let Some(started) = self.paused_since.lock().take()
        {
            *self.paused_total.lock() += started.elapsed();
        }
    }

    /// Stops both tracks at the same instant and closes the files.
    pub fn stop(mut self) -> Result<RecordingResult> {
        let end = Instant::now();
        self.shutdown_control();
        let mut result = RecordingResult {
            has_system_audio: self.has_system_audio,
            ..Default::default()
        };
        let mut first_error = None;
        if let Some(mic) = self.mic.take() {
            let path = mic.path.clone();
            match mic.finish(end) {
                Ok(frames) => {
                    if self.capture_microphone {
                        result.mic_seconds = frames as f64 / crate::wav::SAMPLE_RATE as f64;
                        result.mic = Some(path);
                    } else {
                        let _ = std::fs::remove_file(path);
                    }
                }
                Err(error) => {
                    first_error = Some(anyhow!(error).context("could not finish mic.wav"))
                }
            }
        }
        if let Some(system) = self.system.take() {
            let path = system.path.clone();
            match system.finish(end) {
                Ok(frames) => {
                    result.system_seconds = frames as f64 / crate::wav::SAMPLE_RATE as f64;
                    result.system = Some(path);
                }
                Err(error) => {
                    first_error
                        .get_or_insert(anyhow!(error).context("could not finish system.wav"));
                }
            }
        }
        result.normalize_tracks(&self.dir);
        result.warnings.extend(self.warnings.lock().clone());
        for (name, state) in [
            ("mic", self.capture_microphone.then_some(&self.mic_state)),
            ("system", self.system_state.as_ref()),
        ] {
            if let Some(dropped) = state.map(|s| s.dropped_buffers()).filter(|n| *n > 0) {
                let warning = format!(
                    "Recording audio dropped {dropped} {name} buffers (writer fell behind)"
                );
                result.warnings.push(warning.clone());
                log::warn!("audio: {warning}");
            }
            if let Some(dropped) = state
                .map(|s| s.realtime_direct_dropped_buffers())
                .filter(|n| *n > 0)
            {
                result.warnings.push(format!(
                    "Real-time transcription queue dropped {dropped} direct {name} audio buffers"
                ));
                log::warn!(
                    "audio: real-time transcription direct queue dropped {dropped} {name} buffers"
                );
            }
            if let Some(dropped) = state
                .map(|s| s.realtime_mix_dropped_buffers())
                .filter(|n| *n > 0)
            {
                result.warnings.push(format!(
                    "Real-time mixer input queue dropped {dropped} {name} audio buffers"
                ));
                log::warn!("audio: real-time mixer input queue dropped {dropped} {name} buffers");
            }
        }
        let realtime_dropped = self.realtime_dropped_buffers.load(Ordering::Relaxed);
        if realtime_dropped > 0 {
            result.warnings.push(format!(
                "Real-time transcription output dropped {realtime_dropped} audio buffers"
            ));
            log::warn!("audio: real-time transcription output dropped {realtime_dropped} buffers");
        }
        match first_error {
            Some(error) if result.mic.is_none() && result.system.is_none() => Err(error),
            Some(error) => {
                result.warnings.push(format!("{error:#}"));
                Ok(result)
            }
            None => Ok(result),
        }
    }

    fn shutdown_control(&mut self) {
        let _ = self.control_tx.send(Control::Stop);
        if let Some(control) = self.control.take() {
            let _ = control.join();
        }
        if let Some(mixer) = self.realtime_mixer.take() {
            let _ = mixer.join();
        }
    }

    fn shutdown(&mut self, end: Instant) {
        self.shutdown_control();
        if let Some(mic) = self.mic.take() {
            let _ = mic.finish(end);
        }
        if let Some(system) = self.system.take() {
            let _ = system.finish(end);
        }
    }
}

fn merge_tracks_to_single(mic: &Path, system: &Path) -> Result<()> {
    let temp = mic.with_extension("mixed.wav");
    mix_recording_tracks(mic, system, &temp)?;
    std::fs::copy(&temp, mic)?;
    std::fs::remove_file(temp)?;
    std::fs::remove_file(system)?;
    Ok(())
}

/// Mix simultaneous 16 kHz tracks to a separate mono WAV without changing the inputs.
pub fn mix_recording_tracks(mic: &Path, system: &Path, output: &Path) -> Result<()> {
    let mut mic_reader = crate::TrackReader::open(mic)?;
    let mut system_reader = crate::TrackReader::open(system)?;
    anyhow::ensure!(
        mic_reader.sample_rate() == crate::SAMPLE_RATE
            && system_reader.sample_rate() == crate::SAMPLE_RATE,
        "Recording tracks must be 16 kHz before mixing"
    );
    let mut writer = crate::WavWriter::create(output)?;
    let mut mic_samples = Vec::with_capacity(16_000);
    let mut system_samples = Vec::with_capacity(16_000);
    loop {
        mic_samples.clear();
        system_samples.clear();
        mic_reader.read_mono(16_000, &mut mic_samples)?;
        system_reader.read_mono(16_000, &mut system_samples)?;
        let len = mic_samples.len().max(system_samples.len());
        if len == 0 {
            break;
        }
        mic_samples.resize(len, 0.0);
        system_samples.resize(len, 0.0);
        for (mic_sample, system_sample) in mic_samples.iter_mut().zip(&system_samples) {
            *mic_sample = ((*mic_sample + *system_sample) * 0.5).clamp(-1.0, 1.0);
        }
        writer.write_samples(&mic_samples)?;
    }
    writer.finish()?;
    Ok(())
}

fn run_realtime_mixer(
    rx: Receiver<RealtimeMixInput>,
    tx: Sender<(Vec<f32>, u32)>,
    mut origin: Instant,
    paused: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
) {
    const MIX_LATENCY: Duration = Duration::from_millis(150);
    let mut mic = RealtimeMixTrack::default();
    let mut system = RealtimeMixTrack::default();
    let mut base_frame = 0u64;
    let mut frames = VecDeque::<RealtimeMixFrame>::new();
    let mut paused_at = None;
    loop {
        let now = Instant::now();
        if paused.load(Ordering::Acquire) {
            paused_at.get_or_insert(now);
            if matches!(
                rx.recv_timeout(Duration::from_millis(20)),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected)
            ) {
                finish_realtime_mix(
                    &mut mic,
                    &mut system,
                    &tx,
                    &mut base_frame,
                    &mut frames,
                    &dropped,
                );
                break;
            }
            continue;
        }
        if let Some(started) = paused_at.take() {
            origin += started.elapsed();
        }
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(input) => {
                let track = if input.system { &mut system } else { &mut mic };
                insert_realtime_mix_input(input, track, origin, &mut base_frame, &mut frames);
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                finish_realtime_mix(
                    &mut mic,
                    &mut system,
                    &tx,
                    &mut base_frame,
                    &mut frames,
                    &dropped,
                );
                break;
            }
        }
        let elapsed = Instant::now().saturating_duration_since(origin);
        let safe = elapsed
            .saturating_sub(MIX_LATENCY)
            .as_secs_f64()
            .mul_add(crate::SAMPLE_RATE as f64, 0.0)
            .floor() as u64;
        if emit_realtime_mix(safe, &tx, &mut base_frame, &mut frames, &dropped).is_err() {
            break;
        }
    }
}

fn finish_realtime_mix(
    mic: &mut RealtimeMixTrack,
    system: &mut RealtimeMixTrack,
    tx: &Sender<(Vec<f32>, u32)>,
    base_frame: &mut u64,
    frames: &mut VecDeque<RealtimeMixFrame>,
    dropped: &AtomicU64,
) {
    flush_realtime_mix_track(mic, false, base_frame, frames);
    flush_realtime_mix_track(system, true, base_frame, frames);
    let end = mic.end_frame.max(system.end_frame);
    let _ = emit_realtime_mix(end, tx, base_frame, frames, dropped);
}

#[derive(Default)]
struct RealtimeMixFrame {
    mic: f32,
    system: f32,
    mic_count: u8,
    system_count: u8,
}

impl RealtimeMixFrame {
    fn sample(&self) -> f32 {
        let mic = if self.mic_count == 0 {
            0.0
        } else {
            self.mic / self.mic_count as f32
        };
        let system = if self.system_count == 0 {
            0.0
        } else {
            self.system / self.system_count as f32
        };
        match (self.mic_count > 0, self.system_count > 0) {
            (true, true) => (mic + system) * 0.5,
            (true, false) => mic,
            (false, true) => system,
            (false, false) => 0.0,
        }
        .clamp(-1.0, 1.0)
    }
}

#[derive(Default)]
struct RealtimeMixTrack {
    rate: u32,
    start_frame: i64,
    input_frames: u64,
    output_frames: u64,
    end_frame: u64,
    resampler: Option<crate::Resampler>,
}

fn insert_realtime_mix_input(
    input: RealtimeMixInput,
    track: &mut RealtimeMixTrack,
    origin: Instant,
    base_frame: &mut u64,
    frames: &mut VecDeque<RealtimeMixFrame>,
) {
    if input.samples.is_empty() || input.rate == 0 {
        return;
    }
    let duration = Duration::from_secs_f64(input.samples.len() as f64 / input.rate as f64);
    let start = input
        .received
        .saturating_duration_since(origin)
        .as_secs_f64()
        - duration.as_secs_f64();
    let start_frame = (start * crate::SAMPLE_RATE as f64).round() as i64;
    let expected = track.start_frame
        + (track.input_frames as f64 * crate::SAMPLE_RATE as f64 / track.rate.max(1) as f64).round()
            as i64;
    let discontinuity = track.resampler.is_some()
        && (track.rate != input.rate
            || (start_frame - expected).abs() > crate::SAMPLE_RATE as i64 / 25);
    if discontinuity {
        flush_realtime_mix_track(track, input.system, base_frame, frames);
    }
    if track.resampler.is_none() {
        track.rate = input.rate;
        track.start_frame = start_frame;
        track.input_frames = 0;
        track.output_frames = 0;
        track.resampler = Some(crate::Resampler::new(input.rate, crate::SAMPLE_RATE));
    }
    let mut output = Vec::new();
    track
        .resampler
        .as_mut()
        .unwrap()
        .process(&input.samples, &mut output);
    let output_start = track.start_frame + track.output_frames as i64;
    track.input_frames += input.samples.len() as u64;
    track.output_frames += output.len() as u64;
    track.end_frame = (track.start_frame + track.output_frames as i64).max(0) as u64;
    insert_realtime_mix_samples(output_start, &output, input.system, base_frame, frames);
}

fn flush_realtime_mix_track(
    track: &mut RealtimeMixTrack,
    system: bool,
    base_frame: &mut u64,
    frames: &mut VecDeque<RealtimeMixFrame>,
) {
    if let Some(mut resampler) = track.resampler.take() {
        let mut output = Vec::new();
        resampler.flush(&mut output);
        let start = track.start_frame + track.output_frames as i64;
        track.output_frames += output.len() as u64;
        track.end_frame = (track.start_frame + track.output_frames as i64).max(0) as u64;
        insert_realtime_mix_samples(start, &output, system, base_frame, frames);
    }
}

fn insert_realtime_mix_samples(
    start: i64,
    samples: &[f32],
    system: bool,
    base_frame: &mut u64,
    frames: &mut VecDeque<RealtimeMixFrame>,
) {
    for (offset, sample) in samples.iter().copied().enumerate() {
        let index = start + offset as i64;
        if index < 0 || index < *base_frame as i64 {
            continue;
        }
        let index = index as u64;
        let needed = index.saturating_sub(*base_frame) as usize + 1;
        if frames.len() < needed {
            frames.resize_with(needed, RealtimeMixFrame::default);
        }
        let frame = &mut frames[needed - 1];
        if system {
            frame.system += sample;
            frame.system_count = frame.system_count.saturating_add(1);
        } else {
            frame.mic += sample;
            frame.mic_count = frame.mic_count.saturating_add(1);
        }
    }
}

fn emit_realtime_mix(
    end_frame: u64,
    tx: &Sender<(Vec<f32>, u32)>,
    base_frame: &mut u64,
    frames: &mut VecDeque<RealtimeMixFrame>,
    dropped: &AtomicU64,
) -> Result<()> {
    while *base_frame < end_frame {
        let count = (end_frame - *base_frame).min(crate::REALTIME_CHUNK_FRAMES as u64) as usize;
        if frames.len() < count {
            frames.resize_with(count, RealtimeMixFrame::default);
        }
        let mixed: Vec<f32> = frames
            .iter()
            .take(count)
            .map(RealtimeMixFrame::sample)
            .collect();
        match tx.try_send((mixed, crate::SAMPLE_RATE)) {
            Ok(()) => {}
            Err(crossbeam_channel::TrySendError::Full(_)) => {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(crossbeam_channel::TrySendError::Disconnected(_)) => {
                return Err(anyhow!("real-time transcription audio receiver closed"));
            }
        }
        frames.drain(..count);
        *base_frame += count as u64;
    }
    Ok(())
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown(Instant::now());
    }
}

fn mic_health(state: &TrackState) -> TrackHealth {
    if let Some(detail) = state.degraded.lock().clone() {
        return TrackHealth::Degraded(detail);
    }
    let attempt = state.recovering_attempt.load(Ordering::Relaxed);
    if attempt > 0 {
        return TrackHealth::Recovering { attempt };
    }
    if !state.running.load(Ordering::Relaxed) {
        return TrackHealth::Stopped;
    }
    match state.since_audio_ms() {
        None => TrackHealth::WaitingForAudio,
        Some(ms) if ms <= RECENT_MS => TrackHealth::ReceivingAudio,
        Some(_) => TrackHealth::NoRecentAudio,
    }
}

fn system_health(state: &TrackState) -> TrackHealth {
    if !state.attached.load(Ordering::Relaxed) {
        return TrackHealth::NotAttached;
    }
    let quiet_loopback = state.silent_without_packets.load(Ordering::Relaxed)
        && state.running.load(Ordering::Relaxed);
    match state.since_audio_ms() {
        None if quiet_loopback => TrackHealth::Silent,
        None => TrackHealth::WaitingForAudio,
        Some(ms) if ms > RECENT_MS && !quiet_loopback => TrackHealth::NoRecentAudio,
        Some(_) => match state.since_audible_ms() {
            Some(ms) if ms <= RECENT_MS => TrackHealth::ReceivingAudio,
            _ => TrackHealth::Silent,
        },
    }
}

/// Exponential backoff for reconnecting: 0.5 s, 1 s, 2 s, then every 4 s.
fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(match attempt {
        0 | 1 => 500,
        2 => 1_000,
        3 => 2_000,
        _ => 4_000,
    })
}

fn system_capture_stalled(silent_without_packets: bool, since_audio_ms: Option<u64>) -> bool {
    !silent_without_packets && since_audio_ms.is_some_and(|ms| ms > SYSTEM_STALL_MS)
}

struct MicSource {
    preferred: Option<String>,
    sink: ChunkSink,
    flags: Arc<StreamFlags>,
    stream: Option<cpal::Stream>,
    attempt: u32,
    next_retry: Option<Instant>,
}

impl MicSource {
    fn open(&mut self, warnings: &Mutex<Vec<String>>) -> Result<(), String> {
        self.stream = None;
        self.flags.reset();
        let (device, warning) =
            resolve_input_device(self.preferred.as_deref()).map_err(|e| e.to_string())?;
        let stream = open_stream(&device, false, self.sink.clone(), Arc::clone(&self.flags))
            .map_err(|e| format!("{e:#}"))?;
        if let Some(warning) = warning {
            let mut warnings = warnings.lock();
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        self.stream = Some(stream);
        let state = self.sink.state();
        state.running.store(true, Ordering::Relaxed);
        state.attached.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Reopens the microphone after an error or a stall.
    fn supervise(&mut self, warnings: &Mutex<Vec<String>>, opened_at: &mut Instant) {
        let state = Arc::clone(self.sink.state());
        let stalled = self.stream.is_some()
            && opened_at.elapsed() > Duration::from_millis(MIC_STALL_MS)
            && match state.since_audio_ms() {
                Some(ms) => ms > MIC_STALL_MS,
                None => true,
            };
        if self.stream.is_some() && !self.flags.failed() && !stalled {
            return;
        }
        if self.stream.is_some() {
            let reason = self
                .flags
                .last_error()
                .unwrap_or_else(|| "no audio from the microphone".into());
            log::warn!("audio: microphone lost ({reason}); reconnecting");
            self.stream = None;
            state.running.store(false, Ordering::Relaxed);
            self.next_retry = Some(Instant::now() + retry_delay(1));
            self.attempt = 1;
            state.recovering_attempt.store(1, Ordering::Relaxed);
            return;
        }
        let Some(next) = self.next_retry else { return };
        if Instant::now() < next {
            return;
        }
        state
            .recovering_attempt
            .store(self.attempt, Ordering::Relaxed);
        match self.open(warnings) {
            Ok(()) => {
                log::info!(
                    "audio: microphone reconnected after {} attempt(s)",
                    self.attempt
                );
                self.attempt = 0;
                self.next_retry = None;
                state.recovering_attempt.store(0, Ordering::Relaxed);
                *state.degraded.lock() = None;
                *opened_at = Instant::now();
            }
            Err(error) => {
                self.attempt += 1;
                self.next_retry = Some(Instant::now() + retry_delay(self.attempt));
                state
                    .recovering_attempt
                    .store(self.attempt, Ordering::Relaxed);
                if self.attempt > 10 {
                    *state.degraded.lock() = Some(error);
                }
            }
        }
    }
}

fn run_control(
    mic_device: Option<String>,
    mic_sink: Option<ChunkSink>,
    system_sink: Option<ChunkSink>,
    control_rx: Receiver<Control>,
    report_tx: Sender<StartReport>,
    warnings: Arc<Mutex<Vec<String>>>,
) {
    let mut mic = mic_sink.map(|sink| MicSource {
        preferred: mic_device,
        sink,
        flags: Arc::new(StreamFlags::default()),
        stream: None,
        attempt: 0,
        next_retry: None,
    });
    let mic_result = mic.as_mut().map(|mic| mic.open(&warnings));
    let mut mic_opened_at = Instant::now();
    let mut system = None;
    let system_result = system_sink.map(|sink| {
        let state = Arc::clone(sink.state());
        match SystemCapture::start(sink, Arc::new(StreamFlags::default())) {
            Ok(capture) => {
                state.running.store(true, Ordering::Relaxed);
                state.attached.store(true, Ordering::Relaxed);
                system = Some((capture, state));
                Ok(())
            }
            Err(error) => Err(format!("{error:#}")),
        }
    });
    let mic_failed = mic_result.as_ref().is_some_and(Result::is_err);
    let _ = report_tx.send(StartReport {
        mic: mic_result,
        system: system_result,
        warnings: Vec::new(),
    });
    if mic_failed {
        if let Some(mic) = mic.as_mut() {
            mic.stream = None;
        }
    }

    let mut system_retry: Option<(Instant, u32)> = None;
    loop {
        match control_rx.recv_timeout(CONTROL_TICK) {
            Ok(Control::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !mic_failed {
            if let Some(mic) = mic.as_mut() {
                mic.supervise(&warnings, &mut mic_opened_at);
            }
        }
        if let Some((capture, state)) = system.as_mut() {
            if let Some(note) = capture.follow_default_device() {
                log::info!("audio: {note}");
            }
            let stalled = system_capture_stalled(
                state.silent_without_packets.load(Ordering::Relaxed),
                state.since_audio_ms(),
            );
            if capture.flags().failed() || stalled {
                let due = system_retry.is_none_or(|(at, _)| Instant::now() >= at);
                if due {
                    let attempt = system_retry.map_or(1, |(_, n)| n + 1);
                    let reason = if capture.flags().failed() {
                        capture
                            .flags()
                            .last_error()
                            .unwrap_or_else(|| "capture stream error".into())
                    } else {
                        "no audio packets received before stall timeout".into()
                    };
                    match capture.restart(&reason) {
                        Ok(()) => {
                            log::info!("audio: system audio capture restarted");
                            system_retry = None;
                            state.running.store(true, Ordering::Relaxed);
                        }
                        Err(error) => {
                            log::warn!("audio: system audio restart failed: {error:#}");
                            state.running.store(false, Ordering::Relaxed);
                            system_retry = Some((Instant::now() + retry_delay(attempt), attempt));
                        }
                    }
                }
            }
        }
    }
    if let Some(mut mic) = mic {
        mic.stream = None;
        mic.sink.state().running.store(false, Ordering::Relaxed);
    }
    if let Some((capture, state)) = system.take() {
        drop(capture);
        state.running.store(false, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finalizing_tracks_keeps_single_sources_and_merges_both() {
        for (mic, system) in [(true, false), (false, true), (true, true)] {
            let dir = tempfile::tempdir().unwrap();
            let mic_path = dir.path().join(MIC_FILE);
            let system_path = dir.path().join(SYSTEM_FILE);
            for (enabled, path) in [(mic, &mic_path), (system, &system_path)] {
                if enabled {
                    crate::write_wav_16k(path, &vec![0.25; 1600]).unwrap();
                }
            }
            let mut result = RecordingResult {
                mic: mic.then(|| mic_path.clone()),
                system: system.then(|| system_path.clone()),
                mic_seconds: if mic { 0.1 } else { 0.0 },
                system_seconds: if system { 0.1 } else { 0.0 },
                ..Default::default()
            };
            result.normalize_tracks(dir.path());
            assert_eq!(result.mic.as_ref(), Some(&mic_path));
            assert!(result.system.is_none());
            assert!(!result.has_system_audio);
            assert!(result.warnings.is_empty());
            assert!(mic_path.is_file());
            assert!(!system_path.exists());
            assert!((result.duration_seconds() - 0.1).abs() < 0.001);
        }
    }

    #[test]
    fn reports_realtime_output_queue_overflow() {
        let (tx, _rx) = crossbeam_channel::bounded(0);
        let dropped = AtomicU64::new(0);
        let mut base_frame = 0;
        let mut frames = VecDeque::from([RealtimeMixFrame::default()]);

        emit_realtime_mix(1, &tx, &mut base_frame, &mut frames, &dropped).unwrap();

        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        assert_eq!(base_frame, 1);
        assert!(frames.is_empty());
    }

    #[test]
    fn idle_system_audio_does_not_trigger_capture_restart() {
        assert!(!system_capture_stalled(true, Some(SYSTEM_STALL_MS + 1)));
        assert!(system_capture_stalled(false, Some(SYSTEM_STALL_MS + 1)));
        assert!(!system_capture_stalled(false, None));
    }

    #[test]
    fn realtime_mixer_aligns_tracks_by_capture_time() {
        let origin = Instant::now();
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut mic = RealtimeMixTrack::default();
        let mut system = RealtimeMixTrack::default();
        let mut base_frame = 0;
        let mut frames = VecDeque::new();
        let dropped = AtomicU64::new(0);

        insert_realtime_mix_input(
            RealtimeMixInput {
                samples: vec![0.2; 320],
                rate: 16_000,
                received: origin + Duration::from_millis(20),
                system: false,
            },
            &mut mic,
            origin,
            &mut base_frame,
            &mut frames,
        );
        insert_realtime_mix_input(
            RealtimeMixInput {
                samples: vec![0.4; 160],
                rate: 16_000,
                received: origin + Duration::from_millis(20),
                system: true,
            },
            &mut system,
            origin,
            &mut base_frame,
            &mut frames,
        );

        emit_realtime_mix(320, &tx, &mut base_frame, &mut frames, &dropped).unwrap();

        let (mixed, rate) = rx.recv().unwrap();
        assert_eq!(rate, crate::SAMPLE_RATE);
        assert_eq!(mixed.len(), 320);
        assert!((mixed[0] - 0.2).abs() < 0.001);
        assert!((mixed[160] - 0.3).abs() < 0.001);
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn both_sources_are_saved_as_one_mixed_file() {
        let dir = tempfile::tempdir().unwrap();
        let mic = dir.path().join(MIC_FILE);
        let system = dir.path().join(SYSTEM_FILE);
        crate::write_wav_16k(&mic, &[0.2; 4]).unwrap();
        crate::write_wav_16k(&system, &[0.4; 4]).unwrap();

        merge_tracks_to_single(&mic, &system).unwrap();

        let mixed = crate::read_mono_16k(&mic).unwrap();
        assert_eq!(mixed.len(), 4);
        assert!((mixed[0] - 0.3).abs() < 0.001);
        assert!(!system.exists());
    }

    #[test]
    fn labels_match_the_health_strip() {
        assert_eq!(TrackHealth::ReceivingAudio.label(), "Receiving audio");
        assert_eq!(TrackHealth::NotAttached.to_string(), "Not attached");
        assert_eq!(
            TrackHealth::Recovering { attempt: 2 }.to_string(),
            "Recovering (attempt 2)"
        );
        assert_eq!(
            TrackHealth::Degraded("device lost".into()).to_string(),
            "Degraded: device lost"
        );
    }

    #[test]
    fn fresh_tracks_wait_for_audio() {
        let state = TrackState::new(Instant::now());
        state.running.store(true, Ordering::Relaxed);
        state.attached.store(true, Ordering::Relaxed);
        assert_eq!(mic_health(&state), TrackHealth::WaitingForAudio);
        assert_eq!(system_health(&state), TrackHealth::WaitingForAudio);
        state.silent_without_packets.store(true, Ordering::Relaxed);
        assert_eq!(system_health(&state), TrackHealth::Silent);
        let detached = TrackState::new(Instant::now());
        assert_eq!(system_health(&detached), TrackHealth::NotAttached);
        assert_eq!(mic_health(&detached), TrackHealth::Stopped);
    }

    #[test]
    fn recorder_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Recorder>();
    }
}
