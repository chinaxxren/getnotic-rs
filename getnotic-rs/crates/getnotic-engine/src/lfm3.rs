use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use getnotic_ai::{
    catalog::ModelEntry,
    download::{self, DownloadSpec},
    runtime::{self, Role},
};
use getnotic_core::LibraryPaths;
use getnotic_speech::{RawSegment, StreamingUpdate};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

pub const MODEL: &str = "LFM3-Audio-2B";
pub const ID: &str = "lfm3-audio-2b-llama-cpp";
const REPO: &str = "LiquidAI/LFM3-Audio-2B-GGUF";
const REV: &str = "39670cb5c42e9c4bfe046519ba7ffbe47f9552ad";
const MODEL_FILE: &str = "LFM3-Audio-2B-Q4_K_M.gguf";
const MODEL_SIZE: u64 = 1_099_626_016;
const MODEL_SHA256: &str = "9a773289bd321ed879cd3a76545f6aca506e403851a45fb315420aee45625be2";
const MMPROJ_FILE: &str = "mmproj-LFM3-Audio-2B-Q8_0.gguf";
const MMPROJ_SIZE: u64 = 303_811_840;
const MMPROJ_SHA256: &str = "2b6648b1fd48af16aa0877b0592b144d15070783673e038a379fdbc51d40e365";
const AUDIO_RATE: u32 = 16_000;
const FORCED_LANGUAGE_CHUNK_FRAMES: usize = 2 * AUDIO_RATE as usize;

static MODEL_ENTRY: ModelEntry = ModelEntry {
    id: ID,
    display_name: MODEL,
    repo: REPO,
    revision: REV,
    file: "lfm3-audio-2b-llama-cpp/LFM3-Audio-2B-Q4_K_M.gguf",
    quant: "Q4_K_M",
    size_bytes: MODEL_SIZE,
    sha256: MODEL_SHA256,
    blurb: "Local real-time speech recognition with llama.cpp.",
    kind: getnotic_ai::ModelKind::Text,
    think: false,
    license: Some("lfm1.0"),
    request_overrides: &[],
    no_reasoning_control: true,
};

pub fn available() -> bool {
    !runtime::assets().is_empty()
}

pub fn size_bytes() -> u64 {
    MODEL_SIZE + MMPROJ_SIZE
}

fn model_path(paths: &LibraryPaths) -> std::path::PathBuf {
    getnotic_ai::catalog::model_path(paths, &MODEL_ENTRY)
}

fn mmproj_path(paths: &LibraryPaths) -> std::path::PathBuf {
    model_path(paths).parent().unwrap().join(MMPROJ_FILE)
}

pub(crate) fn path(paths: &LibraryPaths) -> std::path::PathBuf {
    paths.models_dir().join(ID)
}

pub(crate) fn installed(paths: &LibraryPaths) -> bool {
    let mmproj = mmproj_path(paths);
    getnotic_ai::catalog::is_downloaded(paths, &MODEL_ENTRY)
        && mmproj
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == MMPROJ_SIZE)
        && download::read_sidecar(&mmproj).as_deref() == Some(MMPROJ_SHA256)
}

pub(crate) fn install(
    paths: &LibraryPaths,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<()> {
    let model_file = model_path(paths);
    let root = model_file
        .parent()
        .context("LFM3 model has no parent folder")?;
    std::fs::create_dir_all(root)?;
    let files = [
        DownloadSpec {
            url: format!("https://huggingface.co/{REPO}/resolve/{REV}/{MODEL_FILE}"),
            sha256: MODEL_SHA256.into(),
            size: MODEL_SIZE,
            dest: model_file,
        },
        DownloadSpec {
            url: format!("https://huggingface.co/{REPO}/resolve/{REV}/{MMPROJ_FILE}"),
            sha256: MMPROJ_SHA256.into(),
            size: MMPROJ_SIZE,
            dest: mmproj_path(paths),
        },
    ];
    let mut completed = 0;
    for spec in files {
        let base = completed;
        download::download(&spec, cancel, &mut |done, _| {
            progress(base + done, size_bytes())
        })?;
        completed += spec.size;
    }
    Ok(())
}

type Socket = WebSocket<TcpStream>;

pub(crate) struct Session {
    _lease: runtime::Lease,
    socket: Socket,
    frames: usize,
    segment_start: usize,
    language: Option<String>,
    live_asr: bool,
    uncommitted_frames: usize,
    current: String,
    published: String,
}

impl Session {
    pub(crate) fn start(
        paths: &LibraryPaths,
        runtime: &runtime::RuntimeManager,
        language: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        anyhow::ensure!(
            installed(paths),
            "Download LFM3-Audio-2B in Settings → Models"
        );
        anyhow::ensure!(!cancel.load(Ordering::Relaxed), "LFM3 setup cancelled");
        let entry = &MODEL_ENTRY;
        let lease = runtime.lease(Role::Lfm3, entry)?;
        let language = language
            .filter(|value| !value.is_empty() && *value != "auto")
            .map(ToOwned::to_owned);
        let live_asr = language.is_none();
        let address = ("127.0.0.1", lease.port())
            .to_socket_addrs()?
            .next()
            .context("could not resolve the local llama.cpp server")?;
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(3))
            .context("could not connect to the local llama.cpp server")?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let url = realtime_url(lease.port(), live_asr);
        let mut request = url.into_client_request()?;
        request.headers_mut().insert(
            tungstenite::http::header::AUTHORIZATION,
            format!("Bearer {}", lease.token()).parse()?,
        );
        let (socket, _) = tungstenite::client(request, stream)
            .map_err(|e| anyhow!("connecting to llama.cpp realtime transcription: {e}"))?;
        let mut session = Self {
            _lease: lease,
            socket,
            frames: 0,
            segment_start: 0,
            language,
            live_asr,
            uncommitted_frames: 0,
            current: String::new(),
            published: String::new(),
        };
        session.wait_for("session.created", Duration::from_secs(10))?;
        session.send(&session_update(session.language.as_deref()))?;
        let updated = session.wait_for("session.updated", Duration::from_secs(10))?;
        let applied_language = validate_session_update(&updated, session.language.as_deref())?;
        log::info!(
            "LFM3 realtime session configured source_language={}",
            applied_language.as_deref().unwrap_or("auto")
        );
        session
            .socket
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(40)))?;
        Ok(session)
    }

    fn send(&mut self, event: &Value) -> Result<()> {
        self.socket
            .send(Message::Text(serde_json::to_string(event)?.into()))
            .context("sending LFM3 realtime event")
    }

    fn read_event(&mut self) -> Result<Option<Value>> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => return Ok(Some(serde_json::from_str(&text)?)),
                Ok(Message::Binary(bytes)) => return Ok(Some(serde_json::from_slice(&bytes)?)),
                Ok(Message::Ping(payload)) => self.socket.send(Message::Pong(payload))?,
                Ok(Message::Close(frame)) => bail!("llama.cpp realtime socket closed: {frame:?}"),
                Ok(_) => continue,
                Err(tungstenite::Error::Io(error))
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error).context("reading LFM3 realtime event"),
            }
        }
    }

    fn wait_for(&mut self, event_type: &str, timeout: Duration) -> Result<Value> {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Some(event) = self.read_event()? {
                if event["type"] == "error" {
                    bail!(
                        "llama.cpp realtime error: {}",
                        event
                            .pointer("/error/message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown error")
                    );
                }
                if event["type"] == event_type {
                    return Ok(event);
                }
            }
        }
        bail!("timed out waiting for llama.cpp {event_type}")
    }

    fn publish_event(&mut self, event: Value) -> Result<Option<StreamingUpdate>> {
        if let Some((transcript, is_final)) = transcript_event(&event, &mut self.current)? {
            if is_final {
                let update = (!transcript.trim().is_empty()).then(|| self.update(transcript, true));
                self.segment_start = self.frames;
                self.current.clear();
                self.published.clear();
                return Ok(update);
            }
            if transcript != self.published {
                self.published.clone_from(&transcript);
                return Ok(Some(self.update(transcript, false)));
            }
        }
        Ok(None)
    }

    fn update(&self, text: String, is_final: bool) -> StreamingUpdate {
        StreamingUpdate {
            segment: RawSegment {
                start: self.segment_start as f64 / AUDIO_RATE as f64,
                end: self.frames as f64 / AUDIO_RATE as f64,
                text,
            },
            is_final,
        }
    }

    pub(crate) fn accept(
        &mut self,
        samples: &[f32],
        flush: bool,
        cancel: &AtomicBool,
    ) -> Result<Option<StreamingUpdate>> {
        anyhow::ensure!(
            !cancel.load(Ordering::Relaxed),
            "LFM3 transcription cancelled"
        );
        self.frames += samples.len();
        self.uncommitted_frames += samples.len();
        if !samples.is_empty() {
            self.send(&json!({
                "type": "input_audio_buffer.append",
                "audio": encode_pcm16(samples)
            }))?;
        }
        // Forced-language LFM3 uses the conversation transcription path, which
        // produces text on commit instead of streaming the language-agnostic ASR prompt.
        let commit =
            flush || (!self.live_asr && self.uncommitted_frames >= FORCED_LANGUAGE_CHUNK_FRAMES);
        if commit {
            self.send(&json!({"type":"input_audio_buffer.commit"}))?;
            self.uncommitted_frames = 0;
        }

        let deadline = Instant::now()
            + if commit {
                Duration::from_secs(10)
            } else {
                Duration::from_millis(40)
            };
        let mut latest = None;
        let mut completed = false;
        while Instant::now() < deadline {
            if let Some(event) = self.read_event()? {
                if event["type"] == "conversation.item.input_audio_transcription.completed" {
                    completed = true;
                }
                if let Some(update) = self.publish_event(event)? {
                    latest = Some(update);
                }
                if commit && completed {
                    break;
                }
            } else if !commit {
                break;
            }
        }
        if commit && !completed {
            bail!("LFM3 did not finish the committed audio before timeout");
        }
        Ok(latest)
    }
}

fn transcript_event(event: &Value, current: &mut String) -> Result<Option<(String, bool)>> {
    match event["type"].as_str() {
        Some("conversation.item.input_audio_transcription.delta") => {
            if let Some(delta) = event["delta"].as_str() {
                current.push_str(delta);
                Ok(Some((current.clone(), false)))
            } else {
                Ok(None)
            }
        }
        Some("conversation.item.input_audio_transcription.completed") => {
            let transcript = event["transcript"]
                .as_str()
                .unwrap_or(current)
                .trim()
                .to_string();
            *current = transcript.clone();
            Ok(Some((transcript, true)))
        }
        Some("error") => bail!(
            "llama.cpp realtime error: {}",
            event
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
        ),
        _ => Ok(None),
    }
}

fn encode_pcm16(samples: &[f32]) -> String {
    let mut pcm16 = Vec::with_capacity(samples.len() * 2);
    for sample in samples {
        let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        pcm16.extend_from_slice(&pcm.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(pcm16)
}

fn session_update(language: Option<&str>) -> Value {
    let mut event = json!({
        "type": "session.update",
        "session": {
            "type": "transcription",
            "audio": { "input": { "format": { "type": "audio/pcm", "rate": AUDIO_RATE } } }
        }
    });
    if let Some(language) = language {
        event["session"]["audio"]["input"]["transcription"]["language"] =
            Value::String(language.to_string());
    }
    event
}

fn realtime_url(port: u16, live_asr: bool) -> String {
    let suffix = if live_asr {
        "?intent=transcription"
    } else {
        ""
    };
    format!("ws://127.0.0.1:{port}/v1/realtime{suffix}")
}

fn validate_session_update(updated: &Value, requested: Option<&str>) -> Result<Option<String>> {
    anyhow::ensure!(
        updated.pointer("/session/type").and_then(Value::as_str) == Some("transcription"),
        "llama.cpp did not enter LFM3 transcription mode"
    );
    let applied = updated
        .pointer("/session/audio/input/transcription/language")
        .and_then(Value::as_str);
    anyhow::ensure!(
        applied == requested,
        "llama.cpp did not apply the requested LFM3 transcription language (requested {}, applied {})",
        requested.unwrap_or("auto"),
        applied.unwrap_or("auto")
    );
    Ok(applied.map(ToOwned::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloaded_pair_is_pinned_and_size_is_reported() {
        assert_eq!(size_bytes(), 1_403_437_856);
        assert_eq!(MODEL_ENTRY.license, Some("lfm1.0"));
        assert_eq!(MODEL_SHA256.len(), 64);
        assert_eq!(MMPROJ_SHA256.len(), 64);
        assert_eq!(REV.len(), 40);
    }

    #[test]
    fn websocket_audio_is_base64_pcm16_mono() {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encode_pcm16(&[0.0, 1.0, -1.0]))
            .unwrap();
        assert_eq!(
            [
                i16::from_le_bytes(bytes[0..2].try_into().unwrap()),
                i16::from_le_bytes(bytes[2..4].try_into().unwrap()),
                i16::from_le_bytes(bytes[4..6].try_into().unwrap()),
            ],
            [0, i16::MAX, -i16::MAX]
        );
    }

    #[test]
    fn transcription_delta_is_cumulative_and_completion_is_final() {
        let mut current = String::new();
        assert_eq!(
            transcript_event(
                &json!({"type":"conversation.item.input_audio_transcription.delta","delta":"hello "}),
                &mut current
            )
            .unwrap(),
            Some(("hello ".into(), false))
        );
        assert_eq!(
            transcript_event(
                &json!({"type":"conversation.item.input_audio_transcription.delta","delta":"world"}),
                &mut current
            )
            .unwrap(),
            Some(("hello world".into(), false))
        );
        assert_eq!(
            transcript_event(
                &json!({"type":"conversation.item.input_audio_transcription.completed","transcript":"hello world"}),
                &mut current
            )
            .unwrap(),
            Some(("hello world".into(), true))
        );
    }

    #[test]
    fn session_update_sets_pcm_rate_and_optional_language() {
        let event = session_update(Some("zh"));
        assert_eq!(event["session"]["type"], "transcription");
        assert_eq!(
            event["session"]["audio"]["input"]["format"]["rate"],
            AUDIO_RATE
        );
        assert_eq!(
            event["session"]["audio"]["input"]["transcription"]["language"],
            "zh"
        );
        assert!(session_update(None)["session"]["audio"]["input"]["transcription"].is_null());
    }

    #[test]
    fn session_update_acknowledgement_must_match_requested_language() {
        let response = json!({
            "session": {
                "type": "transcription",
                "audio": {
                    "input": {
                        "transcription": { "language": "zh" }
                    }
                }
            }
        });
        assert_eq!(
            validate_session_update(&response, Some("zh")).unwrap(),
            Some("zh".into())
        );
        assert!(validate_session_update(&response, Some("en")).is_err());
        assert!(validate_session_update(&response, None).is_err());
        assert!(validate_session_update(
            &json!({"session":{"type":"transcription","audio":{"input":{"transcription":{"language":null}}}}}),
            None
        )
        .is_ok());
    }

    #[test]
    fn forced_language_uses_configurable_transcription_session() {
        assert_eq!(
            realtime_url(17_876, true),
            "ws://127.0.0.1:17876/v1/realtime?intent=transcription"
        );
        assert_eq!(
            realtime_url(17_876, false),
            "ws://127.0.0.1:17876/v1/realtime"
        );
    }
}
