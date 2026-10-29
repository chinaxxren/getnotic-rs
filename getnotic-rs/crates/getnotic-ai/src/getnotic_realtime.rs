//! Client for the getnotic real-time transcription WebSocket.
//!
//! The protocol is deliberately kept independent of the recorder so every
//! desktop target can use the same authenticated transport.

use std::net::TcpStream;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tungstenite::{Message, WebSocket, connect, stream::MaybeTlsStream};
use url::Url;

pub const DEFAULT_WEBSOCKET_URL: &str = "wss://getnotic.com/ws/transcription";

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Debug)]
pub struct GetNoticConfig {
    pub websocket_url: String,
    pub bearer_token: String,
    pub language: Option<String>,
    pub sample_rate: u32,
    pub channels: u8,
    pub format: String,
    pub session_uuid: Option<String>,
}

impl GetNoticConfig {
    pub fn from_env() -> Option<Self> {
        let websocket_url = std::env::var("GETNOTIC_TRANSCRIPTION_WS_URL")
            .unwrap_or_else(|_| DEFAULT_WEBSOCKET_URL.into());
        let bearer_token = std::env::var("GETNOTIC_TRANSCRIPTION_TOKEN").ok()?;
        Some(Self {
            websocket_url,
            bearer_token,
            language: std::env::var("GETNOTIC_TRANSCRIPTION_LANGUAGE")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
        })
    }

    pub fn validate(&self) -> Result<()> {
        let url = Url::parse(&self.websocket_url).context("invalid getnotic WebSocket URL")?;
        if !matches!(url.scheme(), "ws" | "wss") {
            bail!("getnotic URL must use ws or wss");
        }
        if self.bearer_token.trim().is_empty() {
            bail!("getnotic bearer token is empty");
        }
        if self.sample_rate == 0 || self.channels == 0 {
            bail!("getnotic audio format is invalid");
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
struct StartData<'a> {
    meeting_id: u64,
    config: StartConfig<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_uuid: Option<&'a str>,
}

#[derive(Debug, Serialize)]
struct StartConfig<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<&'a str>,
    audio_format: &'a str,
    sample_rate: u32,
    num_channels: u8,
}

#[derive(Debug, Serialize)]
struct Command<'a, T> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Transcription {
    pub text: String,
    #[serde(default, alias = "isFinal")]
    pub is_final: bool,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default, alias = "startTime")]
    pub start_time: f64,
    #[serde(default, alias = "endTime")]
    pub end_time: f64,
    #[serde(default)]
    pub speaker: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, alias = "detectedLanguage")]
    pub detected_language: Option<String>,
    /// Origin stream for timeline merging; older server events omit it.
    #[serde(default)]
    pub source: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum ServerEvent {
    #[serde(rename = "connected")]
    Connected,
    #[serde(rename = "started")]
    Started { data: serde_json::Value },
    #[serde(rename = "transcription")]
    Transcription { data: Transcription },
    #[serde(rename = "stopped")]
    Stopped { data: serde_json::Value },
    #[serde(rename = "error")]
    Error {
        error: Option<String>,
        data: Option<serde_json::Value>,
    },
    #[serde(other)]
    Other,
}

pub fn parse_server_event(bytes: &[u8]) -> Result<ServerEvent> {
    serde_json::from_slice(bytes).context("invalid getnotic server message")
}

pub struct GetNoticSession {
    socket: Socket,
}

impl GetNoticSession {
    pub fn connect(config: &GetNoticConfig) -> Result<Self> {
        config.validate()?;
        let request = tungstenite::http::Request::builder()
            .uri(&config.websocket_url)
            .header("Authorization", format!("Bearer {}", config.bearer_token))
            .body(())
            .context("build getnotic WebSocket request")?;
        let (socket, _) = connect(request).context("connect to getnotic transcription")?;
        Ok(Self { socket })
    }

    /// Allows a realtime loop to poll incoming events without blocking audio.
    pub fn set_read_timeout(&mut self, timeout: std::time::Duration) -> Result<()> {
        match self.socket.get_mut() {
            tungstenite::stream::MaybeTlsStream::Plain(stream) => stream.set_read_timeout(Some(timeout)),
            tungstenite::stream::MaybeTlsStream::NativeTls(stream) => stream.get_ref().set_read_timeout(Some(timeout)),
            _ => bail!("unsupported GetNotic WebSocket transport"),
        }.context("setting GetNotic read timeout")
    }

    /// Connects with bounded exponential backoff for transient network loss.
    pub fn connect_with_retry(config: &GetNoticConfig, attempts: usize) -> Result<Self> {
        let attempts = attempts.clamp(1, 5);
        let mut last_error = None;
        for attempt in 0..attempts {
            match Self::connect(config) {
                Ok(session) => return Ok(session),
                Err(err) => {
                    last_error = Some(err);
                    if attempt + 1 < attempts {
                        thread::sleep(Duration::from_millis(250 * (1u64 << attempt.min(3))));
                    }
                }
            }
        }
        Err(last_error.expect("at least one connection attempt"))
    }

    pub fn start(&mut self, config: &GetNoticConfig, meeting_id: u64) -> Result<()> {
        let data = StartData {
            meeting_id,
            config: StartConfig {
                language: config.language.as_deref(),
                audio_format: &config.format,
                sample_rate: config.sample_rate,
                num_channels: config.channels,
            },
            session_uuid: config.session_uuid.as_deref(),
        };
        self.send_json(&Command {
            kind: "start",
            data: Some(data),
        })
    }

    pub fn start_or_resume(&mut self, config: &GetNoticConfig, meeting_id: u64) -> Result<()> {
        if let Some(session_uuid) = config.session_uuid.as_deref().filter(|v| !v.trim().is_empty()) {
            self.resume(session_uuid)
        } else {
            self.start(config, meeting_id)
        }
    }

    pub fn resume(&mut self, session_uuid: &str) -> Result<()> {
        self.send_json(&Command {
            kind: "resume",
            data: Some(serde_json::json!({ "session_uuid": session_uuid })),
        })
    }

    pub fn pause(&mut self) -> Result<()> {
        self.send_json(&Command::<()> { kind: "pause", data: None })
    }

    pub fn keepalive(&mut self) -> Result<()> {
        self.send_json(&Command::<()> { kind: "keepalive", data: None })
    }

    pub fn send_audio(&mut self, audio: Vec<u8>) -> Result<()> {
        self.socket
            .send(Message::Binary(audio.into()))
            .context("send getnotic audio")
    }

    pub fn recv(&mut self) -> Result<ServerEvent> {
        loop {
            match self.socket.read().context("read getnotic message")? {
                Message::Text(text) => return parse_server_event(text.as_bytes()),
                Message::Binary(bytes) => return parse_server_event(&bytes),
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Close(frame) => bail!("getnotic WebSocket closed: {frame:?}"),
                _ => continue,
            }
        }
    }

    pub fn recv_nonblocking(&mut self) -> Result<Option<ServerEvent>> {
        match self.recv() {
            Ok(event) => Ok(Some(event)),
            Err(err) if err.to_string().contains("timed out") || err.to_string().contains("WouldBlock") => Ok(None),
            Err(err) => Err(err),
        }
    }

    pub fn stop(&mut self) -> Result<()> {
        self.send_json(&Command::<()> {
            kind: "stop",
            data: None,
        })
    }

    /// Sends a completed 16 kHz mono PCM track and returns final segments.
    /// This is the batch bridge used by the existing post-recording pipeline;
    /// live capture can use `start`/`send_audio`/`recv` directly.
    pub fn transcribe_pcm(
        &mut self,
        config: &GetNoticConfig,
        meeting_id: u64,
        samples: &[f32],
    ) -> Result<Vec<Transcription>> {
        self.start(config, meeting_id)?;
        const CHUNK_BYTES: usize = 32 * 1024;
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            bytes.extend_from_slice(
                &((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes(),
            );
        }
        for chunk in bytes.chunks(CHUNK_BYTES) {
            self.send_audio(chunk.to_vec())?;
        }
        self.stop()?;
        let mut final_segments = Vec::new();
        loop {
            match self.recv()? {
                ServerEvent::Transcription { data } if data.is_final => final_segments.push(data),
                ServerEvent::Stopped { .. } => break,
                ServerEvent::Error { error, data } => bail!(
                    "getnotic transcription failed: {}",
                    error
                        .or_else(|| data.map(|v| v.to_string()))
                        .unwrap_or_else(|| "unknown error".into())
                ),
                _ => {}
            }
        }
        Ok(final_segments)
    }

    fn send_json<T: Serialize>(&mut self, value: &T) -> Result<()> {
        let body = serde_json::to_string(value).context("encode getnotic command")?;
        self.socket
            .send(Message::Text(body.into()))
            .context("send getnotic command")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_final_transcription() {
        let event = parse_server_event(
            br#"{"type":"transcription","data":{"text":"hello","is_final":true}}"#,
        )
        .unwrap();
        assert_eq!(
            event,
            ServerEvent::Transcription {
                data: Transcription {
                    text: "hello".into(),
                    is_final: true,
                    confidence: 0.0,
                    start_time: 0.0,
                    end_time: 0.0,
                    speaker: String::new(),
                    provider: String::new(),
                    model: String::new(),
                    detected_language: None,
                    source: String::new(),
                }
            }
        );
    }

    #[test]
    fn validates_secure_transport() {
        let config = GetNoticConfig {
            websocket_url: "http://localhost/ws".into(),
            bearer_token: "x".into(),
            language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn pcm_conversion_clamps_samples() {
        let samples = [-2.0_f32, 0.0, 2.0];
        let mut bytes = Vec::new();
        for sample in samples {
            bytes.extend_from_slice(
                &((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes(),
            );
        }
        assert_eq!(bytes.len(), 6);
        assert_eq!(i16::from_le_bytes([bytes[0], bytes[1]]), -i16::MAX);
        assert_eq!(i16::from_le_bytes([bytes[4], bytes[5]]), i16::MAX);
    }

    #[test]
    fn start_payload_keeps_session_uuid_optional() {
        let config = GetNoticConfig {
            websocket_url: "wss://example.test/ws/transcription".into(),
            bearer_token: "token".into(),
            language: Some("zh".into()),
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: Some("session-1".into()),
        };
        let payload = StartData {
            meeting_id: 7,
            config: StartConfig {
                language: config.language.as_deref(),
                audio_format: &config.format,
                sample_rate: config.sample_rate,
                num_channels: config.channels,
            },
            session_uuid: config.session_uuid.as_deref(),
        };
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["session_uuid"], "session-1");
        assert_eq!(json["config"]["audio_format"], "pcm_s16le");
        assert_eq!(json["config"]["sample_rate"], 16_000);
        assert_eq!(json["config"]["num_channels"], 1);
    }
}
