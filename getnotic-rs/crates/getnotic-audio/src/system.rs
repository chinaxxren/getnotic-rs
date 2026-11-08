//! System audio ("Them"): what the computer plays, captured from the default
//! output device and followed when the user switches outputs.
//!
//! - Linux: the default sink's monitor through the PulseAudio protocol (works
//!   with PulseAudio and PipeWire's pipewire-pulse), asking the server for
//!   16 kHz mono float. Falls back to `parec`, then `pw-record`.
//! - Windows: WASAPI loopback of the default render endpoint.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;

use crate::capture::StreamFlags;
use crate::track::ChunkSink;

#[cfg(target_os = "macos")]
const SYSTEM_AUDIO_BACKEND: &str = "ScreenCaptureKit";
#[cfg(target_os = "windows")]
const SYSTEM_AUDIO_BACKEND: &str = "WASAPI loopback";
#[cfg(target_os = "linux")]
const SYSTEM_AUDIO_BACKEND: &str = "PulseAudio/PipeWire monitor";
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
const SYSTEM_AUDIO_BACKEND: &str = "unavailable";

/// How often the default output device is checked for a change.
const DEVICE_POLL: Duration = Duration::from_secs(2);

pub(crate) struct SystemCapture {
    inner: platform::Capture,
    sink: ChunkSink,
    flags: Arc<StreamFlags>,
    last_poll: Instant,
}

/// Opens the system-audio source briefly and discards every captured sample.
pub fn probe_system_audio() -> Result<String> {
    let flags = Arc::new(StreamFlags::default());
    let capture = platform::Capture::start(crate::capture::probe_sink(), Arc::clone(&flags))?;
    let device = capture.device_name();
    std::thread::sleep(Duration::from_millis(100));
    drop(capture);
    if flags.failed() {
        anyhow::bail!(
            "{}",
            flags
                .last_error()
                .unwrap_or_else(|| "system audio stream failed".into())
        );
    }
    Ok(device)
}

impl SystemCapture {
    pub fn start(sink: ChunkSink, flags: Arc<StreamFlags>) -> Result<Self> {
        log::info!("audio: starting system capture backend={SYSTEM_AUDIO_BACKEND}");
        let inner = platform::Capture::start(sink.clone(), Arc::clone(&flags))?;
        log::info!(
            "audio: system capture started backend={SYSTEM_AUDIO_BACKEND} device={}",
            inner.device_name()
        );
        Ok(Self {
            inner,
            sink,
            flags,
            last_poll: Instant::now(),
        })
    }

    pub fn flags(&self) -> &Arc<StreamFlags> {
        &self.flags
    }

    /// Restarts capture on the new default output when it changed. Returns a
    /// note for the log when it switched.
    pub fn follow_default_device(&mut self) -> Option<String> {
        if self.last_poll.elapsed() < DEVICE_POLL {
            return None;
        }
        self.last_poll = Instant::now();
        if !self.inner.default_device_changed() {
            return None;
        }
        self.restart("default output device changed")
            .ok()
            .map(|()| format!("System audio now follows {}", self.inner.device_name()))
    }

    pub fn restart(&mut self, reason: &str) -> Result<()> {
        log::warn!(
            "audio: restarting system capture backend={SYSTEM_AUDIO_BACKEND} device={} reason={reason}",
            self.inner.device_name()
        );
        self.flags.reset();
        self.sink.state().reset_audio_observation();
        let replacement = match platform::Capture::start(self.sink.clone(), Arc::clone(&self.flags))
        {
            Ok(replacement) => replacement,
            Err(error) => {
                self.flags
                    .fail(format!("system capture restart failed: {error:#}"));
                return Err(error);
            }
        };
        self.inner = replacement;
        log::info!(
            "audio: system capture restarted backend={SYSTEM_AUDIO_BACKEND} device={}",
            self.inner.device_name()
        );
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::ffi::CString;
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use anyhow::{Context, Result, anyhow};
    use futures_executor::block_on;
    use pulseaudio::protocol;

    use crate::capture::StreamFlags;
    use crate::track::ChunkSink;
    use crate::wav::SAMPLE_RATE;

    const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
    /// 20 ms of 16 kHz mono f32.
    const FRAGMENT_BYTES: u32 = SAMPLE_RATE / 50 * 4;

    pub(super) enum Capture {
        Pulse(PulseCapture),
        Process(ProcessCapture),
    }

    impl Capture {
        pub fn start(sink: ChunkSink, flags: Arc<StreamFlags>) -> Result<Self> {
            let pulse_error = match PulseCapture::start(sink.clone(), Arc::clone(&flags)) {
                Ok(capture) => return Ok(Self::Pulse(capture)),
                Err(error) => error,
            };
            log::warn!("audio: PulseAudio monitor capture failed ({pulse_error:#}); trying parec");
            let parec = [
                "--device=@DEFAULT_MONITOR@",
                "--format=float32le",
                "--rate=16000",
                "--channels=1",
                "--raw",
                "--latency-msec=20",
                "--client-name=GetNotic",
                "--stream-name=System audio",
            ];
            match ProcessCapture::start("parec", &parec, sink.clone(), Arc::clone(&flags)) {
                Ok(capture) => return Ok(Self::Process(capture)),
                Err(error) => log::warn!("audio: parec failed ({error:#}); trying pw-record"),
            }
            let pw_record = [
                "--rate",
                "16000",
                "--channels",
                "1",
                "--format",
                "f32",
                "-P",
                "{ stream.capture.sink = true }",
                "-",
            ];
            ProcessCapture::start("pw-record", &pw_record, sink, flags)
                .map(Self::Process)
                .map_err(|_| pulse_error)
        }

        pub fn device_name(&self) -> String {
            match self {
                Self::Pulse(capture) => capture.sink_description.clone(),
                Self::Process(capture) => capture.program.to_string(),
            }
        }

        pub fn default_device_changed(&self) -> bool {
            match self {
                Self::Pulse(capture) => capture.default_sink_changed(),
                // The server resolves @DEFAULT_MONITOR@ once; restart to follow.
                Self::Process(_) => false,
            }
        }
    }

    pub(super) struct PulseCapture {
        client: pulseaudio::Client,
        _stream: pulseaudio::RecordStream,
        sink_name: CString,
        sink_description: String,
    }

    fn connect() -> Result<pulseaudio::Client> {
        // The handshake has no socket timeout; never let a hung server block recording.
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(pulseaudio::Client::from_env(c"GetNotic"));
        });
        rx.recv_timeout(CONNECT_TIMEOUT)
            .map_err(|_| anyhow!("the sound server did not answer"))?
            .context("could not connect to the sound server")
    }

    impl PulseCapture {
        fn start(sink: ChunkSink, flags: Arc<StreamFlags>) -> Result<Self> {
            let client = connect()?;
            let info = block_on(client.sink_info_by_name(protocol::DEFAULT_SINK.to_owned()))
                .context("no default output device")?;
            let monitor = info
                .monitor_source_index
                .ok_or_else(|| anyhow!("the output device has no monitor"))?;
            let params = protocol::RecordStreamParams {
                sample_spec: protocol::SampleSpec {
                    format: protocol::SampleFormat::Float32Le,
                    channels: 1,
                    sample_rate: SAMPLE_RATE,
                },
                channel_map: protocol::ChannelMap::mono(),
                source_index: Some(monitor),
                buffer_attr: protocol::stream::BufferAttr {
                    fragment_size: FRAGMENT_BYTES,
                    ..Default::default()
                },
                flags: protocol::stream::StreamFlags {
                    adjust_latency: true,
                    ..Default::default()
                },
                ..Default::default()
            };
            let stream = block_on(client.create_record_stream(params, move |bytes: &[u8]| {
                let samples = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect::<Vec<_>>();
                sink.push(samples, SAMPLE_RATE);
            }))
            .context("could not record the output device's monitor")?;
            let description = info
                .description
                .as_ref()
                .unwrap_or(&info.name)
                .to_string_lossy()
                .into_owned();
            log::info!("audio: capturing system audio from {description}");
            let _ = flags;
            Ok(Self {
                client,
                _stream: stream,
                sink_name: info.name,
                sink_description: description,
            })
        }

        fn default_sink_changed(&self) -> bool {
            match block_on(self.client.server_info()) {
                Ok(info) => info
                    .default_sink_name
                    .as_ref()
                    .is_some_and(|name| *name != self.sink_name),
                Err(error) => {
                    log::debug!("audio: server info failed: {error}");
                    false
                }
            }
        }
    }

    pub(super) struct ProcessCapture {
        child: Child,
        program: &'static str,
    }

    impl ProcessCapture {
        fn start(
            program: &'static str,
            args: &[&str],
            sink: ChunkSink,
            flags: Arc<StreamFlags>,
        ) -> Result<Self> {
            let mut child = Command::new(program)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("could not start {program}"))?;
            let mut stdout = child
                .stdout
                .take()
                .ok_or_else(|| anyhow!("{program} has no output"))?;
            // Fail fast when the tool exits at once (no server, unknown device).
            std::thread::sleep(Duration::from_millis(150));
            if let Ok(Some(status)) = child.try_wait() {
                return Err(anyhow!("{program} exited ({status})"));
            }
            std::thread::Builder::new()
                .name(format!("getnotic-{program}"))
                .spawn(move || {
                    let mut buffer = vec![0u8; FRAGMENT_BYTES as usize];
                    let mut carry = Vec::new();
                    loop {
                        match stdout.read(&mut buffer) {
                            Ok(0) => {
                                flags.fail(format!("{program} stopped"));
                                break;
                            }
                            Ok(n) => {
                                carry.extend_from_slice(&buffer[..n]);
                                let whole = carry.len() / 4 * 4;
                                let samples = carry[..whole]
                                    .as_chunks::<4>()
                                    .0
                                    .iter()
                                    .map(|b| f32::from_le_bytes(*b))
                                    .collect();
                                carry.drain(..whole);
                                sink.push(samples, SAMPLE_RATE);
                            }
                            Err(error) => {
                                flags.fail(format!("{program}: {error}"));
                                break;
                            }
                        }
                    }
                })?;
            log::info!("audio: capturing system audio with {program}");
            Ok(Self { child, program })
        }
    }

    impl Drop for ProcessCapture {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use std::time::Duration;

    use anyhow::{Result, anyhow};
    use cpal::traits::{DeviceTrait, HostTrait};

    use crate::capture::{StreamFlags, open_stream};
    use crate::track::ChunkSink;

    pub(super) struct Capture {
        _stream: cpal::Stream,
        key: String,
        name: String,
    }

    fn default_output() -> Option<(cpal::Device, String, String)> {
        let device = crate::capture::host().default_output_device()?;
        let name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_default();
        let id = device.id().map(|id| id.to_string()).unwrap_or_default();
        Some((device, format!("{id}|{name}"), name))
    }

    impl Capture {
        pub fn start(sink: ChunkSink, flags: Arc<StreamFlags>) -> Result<Self> {
            let (device, key, name) =
                default_output().ok_or_else(|| anyhow!("no output device"))?;
            // Loopback delivers nothing while nothing plays.
            sink.state()
                .silent_without_packets
                .store(true, Ordering::Relaxed);
            let stream = open_stream(&device, true, sink, flags)?;
            log::info!("audio: capturing system audio from {name}");
            Ok(Self {
                _stream: stream,
                key,
                name,
            })
        }

        pub fn device_name(&self) -> String {
            self.name.clone()
        }

        pub fn default_device_changed(&self) -> bool {
            default_output().is_some_and(|(_, key, _)| key != self.key)
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use anyhow::{Result, bail};

    use crate::capture::StreamFlags;
    use crate::track::ChunkSink;

    pub(super) struct Capture {
        ring: *mut std::ffi::c_void,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    // The Swift ring owns its storage and is only accessed through its C API.
    unsafe impl Send for Capture {}

    unsafe extern "C" {
        fn getnotic_macos_screen_recording_granted() -> bool;
        fn getnotic_macos_audio_ring_create() -> *mut std::ffi::c_void;
        fn getnotic_macos_audio_ring_destroy(handle: *mut std::ffi::c_void);
        fn getnotic_macos_audio_ring_read(
            handle: *mut std::ffi::c_void,
            output: *mut f32,
            capacity: usize,
        ) -> usize;
        fn getnotic_macos_start_audio_stream(handle: *mut std::ffi::c_void) -> bool;
        fn getnotic_macos_stop_audio_stream();
        fn getnotic_macos_audio_stream_running() -> bool;
    }

    impl Capture {
        pub fn start(sink: ChunkSink, _flags: Arc<StreamFlags>) -> Result<Self> {
            let permission_granted = unsafe { getnotic_macos_screen_recording_granted() };
            log::info!(
                "audio: backend=ScreenCaptureKit screen_recording_permission_granted={permission_granted}"
            );
            if !permission_granted {
                bail!("macOS system audio capture requires Screen Recording permission");
            }
            let ring = unsafe { getnotic_macos_audio_ring_create() };
            if ring.is_null() {
                log::error!("audio: ScreenCaptureKit ring creation failed");
                bail!("macOS ScreenCaptureKit could not create its audio ring");
            }
            if !unsafe { getnotic_macos_start_audio_stream(ring) } {
                log::error!("audio: ScreenCaptureKit stream start failed after permission check");
                if !ring.is_null() {
                    unsafe { getnotic_macos_audio_ring_destroy(ring) };
                }
                bail!("macOS ScreenCaptureKit could not start system audio capture");
            }
            sink.state()
                .silent_without_packets
                .store(true, Ordering::Relaxed);
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = Arc::clone(&stop);
            let ring_address = ring as usize;
            let thread = std::thread::Builder::new()
                .name("getnotic-macos-system-audio".into())
                .spawn(move || {
                    let mut samples = vec![0.0_f32; 48_000];
                    let mut restart_pending = false;
                    let mut restart_failure_logged = false;
                    while !thread_stop.load(Ordering::Acquire) {
                        if !unsafe { getnotic_macos_audio_stream_running() } {
                            if !restart_pending {
                                log::warn!("audio: ScreenCaptureKit stream stopped unexpectedly; attempting restart");
                            }
                            restart_pending = true;
                            let restarted = unsafe {
                                getnotic_macos_start_audio_stream(ring_address as *mut _)
                            };
                            if restarted {
                                if restart_failure_logged {
                                    log::info!("audio: ScreenCaptureKit stream restart recovered");
                                }
                                restart_failure_logged = false;
                            } else if !restart_failure_logged {
                                log::error!("audio: ScreenCaptureKit stream restart failed");
                                restart_failure_logged = true;
                            }
                            if !restarted {
                                std::thread::sleep(Duration::from_millis(250));
                                continue;
                            }
                        } else if restart_pending {
                            log::info!("audio: ScreenCaptureKit stream is running again");
                            restart_pending = false;
                            restart_failure_logged = false;
                        }
                        let count = unsafe {
                            getnotic_macos_audio_ring_read(
                                ring_address as *mut _,
                                samples.as_mut_ptr(),
                                samples.len(),
                            )
                        };
                        if count > 0 {
                            sink.push(samples[..count].to_vec(), 48_000);
                        } else {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                })?;
            Ok(Self {
                ring,
                stop,
                thread: Some(thread),
            })
        }

        pub fn device_name(&self) -> String {
            "ScreenCaptureKit system audio".into()
        }

        pub fn default_device_changed(&self) -> bool {
            false
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            log::debug!("audio: stopping ScreenCaptureKit capture stream");
            self.stop.store(true, Ordering::Release);
            unsafe {
                getnotic_macos_stop_audio_stream();
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            unsafe {
                getnotic_macos_audio_ring_destroy(self.ring);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod platform {
    use std::sync::Arc;

    use anyhow::{Result, bail};

    use crate::capture::StreamFlags;
    use crate::track::ChunkSink;

    pub(super) struct Capture;

    impl Capture {
        pub fn start(_sink: ChunkSink, _flags: Arc<StreamFlags>) -> Result<Self> {
            bail!("system audio capture is not available on this platform")
        }

        pub fn device_name(&self) -> String {
            String::new()
        }

        pub fn default_device_changed(&self) -> bool {
            false
        }
    }
}
