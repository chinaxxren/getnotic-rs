//! Shared client for official and Rust loopback real-time transcription endpoints.
//!
//! The protocol is deliberately kept independent of the recorder so every
//! desktop target can use the same authenticated transport.

use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tungstenite::client::IntoClientRequest as _;
use tungstenite::{Message, WebSocket, connect, stream::MaybeTlsStream};
use url::Url;

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

#[derive(Clone, Debug)]
pub struct GetNoticConfig {
    pub websocket_url: String,
    pub bearer_token: String,
    /// The account id from QR login; sent in the URL like the web client.
    pub user_id: String,
    pub language: Option<String>,
    /// Translation target. The web client asks for translation by adding the
    /// target to `language_hints` (`[source, target]`).
    pub target_language: Option<String>,
    pub sample_rate: u32,
    pub channels: u8,
    pub format: String,
    pub session_uuid: Option<String>,
}

impl GetNoticConfig {
    pub fn from_env() -> Option<Self> {
        let websocket_url = getnotic_core::config::Config::global().websocket_url();
        let bearer_token = std::env::var("GETNOTIC_TRANSCRIPTION_TOKEN").ok()?;
        let user_id = std::env::var("GETNOTIC_USER_ID").ok()?;
        Some(Self {
            websocket_url,
            bearer_token,
            user_id,
            language: std::env::var("GETNOTIC_TRANSCRIPTION_LANGUAGE")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            target_language: None,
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
        if self.user_id.trim().is_empty() {
            bail!("getnotic user id is empty");
        }
        if self.sample_rate == 0 || self.channels == 0 {
            bail!("getnotic audio format is invalid");
        }
        Ok(())
    }
}

/// `start`, flat like the web client sends it:
/// `{type:"start", audio_format, sample_rate, num_channels, language_hints, stt:"sst"}`.
/// Raw PCM needs the rate and channel count, as Soniox requires for `pcm_s16le`.
#[derive(Debug, Serialize)]
struct StartMessage<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    audio_format: &'a str,
    sample_rate: u32,
    num_channels: u8,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    language_hints: Vec<&'a str>,
    stt: &'a str,
}

/// `[source]`, or `[source, target]` when translating, without repeats.
fn language_hints(config: &GetNoticConfig) -> Vec<&str> {
    let mut hints: Vec<&str> = Vec::new();
    for hint in [
        config.language.as_deref(),
        config.target_language.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .filter(|h| !h.is_empty() && *h != "auto")
    {
        if !hints.contains(&hint) {
            hints.push(hint);
        }
    }
    hints
}

impl<'a> StartMessage<'a> {
    fn new(config: &'a GetNoticConfig) -> Self {
        Self {
            kind: "start",
            audio_format: &config.format,
            sample_rate: config.sample_rate,
            num_channels: config.channels,
            language_hints: language_hints(config),
            stt: "sst",
        }
    }
}

/// Batch transcription streams the recording in chunks of this length…
const BATCH_CHUNK_MS: u64 = 100;
/// …this many times faster than real time.
const BATCH_SPEEDUP: u64 = 2;
/// After the last chunk, results are awaited until none arrive for this long…
const BATCH_RESULT_QUIET: Duration = Duration::from_secs(3);
/// …or at most this long.
const BATCH_RESULT_WAIT_MAX: Duration = Duration::from_secs(30);

/// Bytes in one batch chunk of 16-bit samples.
fn batch_chunk_bytes(config: &GetNoticConfig) -> usize {
    let per_second = config.sample_rate as usize * usize::from(config.channels.max(1)) * 2;
    (per_second * BATCH_CHUNK_MS as usize / 1000).max(2)
}

/// `{type:"resume", session_uuid}`, flat like the web client.
#[derive(Debug, Serialize)]
struct ResumeMessage<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    session_uuid: &'a str,
}

#[derive(Debug, Serialize)]
struct Command<'a, T> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<T>,
}

#[derive(Debug, Serialize)]
struct PingMessage {
    #[serde(rename = "type")]
    kind: &'static str,
    id: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Transcription {
    #[serde(default)]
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
    /// Text still being recognized; the next message replaces it.
    #[serde(default)]
    pub temp: String,
    /// `translation` when `text`/`temp` translate the speaker's latest turn.
    #[serde(default)]
    pub translation_status: String,
    #[serde(default)]
    pub language: String,
    /// Wall-clock time of the message (ms, or s on older servers), as the web
    /// client reads it when `start_time` is absent.
    #[serde(default)]
    pub timestamp: Option<f64>,
    /// The utterance this text belongs to; a translation carries the id of
    /// the original it translates (`segmentState.ts`).
    #[serde(default)]
    pub utterance_id: Option<String>,
}

impl Transcription {
    /// `timestamp` in milliseconds (`normalizeTimestampMs`).
    pub fn timestamp_ms(&self) -> Option<f64> {
        self.timestamp
            .filter(|t| t.is_finite() && *t > 0.0)
            .map(|t| {
                if t > 1_000_000_000_000.0 {
                    t
                } else {
                    t * 1000.0
                }
            })
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type")]
pub enum ServerEvent {
    #[serde(rename = "connected")]
    Connected,
    #[serde(rename = "started")]
    Started {
        #[serde(default)]
        data: serde_json::Value,
    },
    #[serde(rename = "resumed")]
    Resumed {
        #[serde(default)]
        data: serde_json::Value,
    },
    #[serde(rename = "transcription")]
    Transcription { data: Transcription },
    #[serde(rename = "stopped")]
    Stopped {
        #[serde(default)]
        data: serde_json::Value,
    },
    #[serde(rename = "pong")]
    Pong { id: u64 },
    #[serde(rename = "error")]
    Error {
        error: Option<String>,
        data: Option<serde_json::Value>,
    },
    #[serde(other)]
    Other,
}

/// The server's meeting id in a `started` or `stopped` message ("1611" or 1611).
pub fn server_meeting_id(data: &serde_json::Value) -> Option<String> {
    match data.get("meeting_id").or_else(|| data.get("meetingId"))? {
        serde_json::Value::String(id) => {
            Some(id.trim().to_string()).filter(|id| !id.is_empty() && id != "0")
        }
        serde_json::Value::Number(id) => Some(id.to_string()).filter(|id| id != "0"),
        _ => None,
    }
}

pub fn session_uuid(data: &serde_json::Value) -> Option<String> {
    data.get("session_uuid")
        .or_else(|| data.get("sessionUUID"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Reads a server message. The server sends `transcription` flat, as the web
/// client reads it (`{type, text, temp, speaker, is_final, …}`); an older
/// shape wraps the same fields in `data`. `text` is the settled part and
/// `temp` the part still being recognized. `started` and `stopped` are flat
/// too (`{type, session_uuid, meeting_id, …}`), so their fields become `data`.
pub fn parse_server_event(bytes: &[u8]) -> Result<ServerEvent> {
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).context("invalid getnotic server message")?;
    let kind = value
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if matches!(kind.as_str(), "started" | "resumed" | "stopped")
        && !value.get("data").is_some_and(|d| d.is_object())
    {
        value["data"] = value.clone();
    }
    if kind == "transcription" {
        let fields = match value.get("data") {
            Some(data) if data.is_object() => data.clone(),
            _ => value.clone(),
        };
        return Ok(ServerEvent::Transcription {
            data: transcription_from(&fields)?,
        });
    }
    // `started` / `stopped` arrive flat (`{type, session_uuid, meeting_id}`):
    // keep the whole message as `data` so callers can read those fields.
    if matches!(kind.as_str(), "started" | "resumed" | "stopped")
        && !value.get("data").is_some_and(|d| d.is_object())
    {
        let whole = value.clone();
        value["data"] = whole;
    }
    if kind == "error" {
        // The web client shows `message`; keep it when `error` is absent.
        if value.get("error").is_none()
            && let Some(message) = value.get("message").cloned()
        {
            value["error"] = message;
        }
    }
    serde_json::from_value(value).context("invalid getnotic server message")
}

fn transcription_from(fields: &serde_json::Value) -> Result<Transcription> {
    let mut data: Transcription =
        serde_json::from_value(fields.clone()).context("invalid getnotic transcription")?;
    // `text` stays the settled part and `temp` the pending part, as the web
    // client keeps them; the live view merges them per speaker turn.
    data.temp = data.temp.trim().to_string();
    let explicit_final = fields
        .get("is_final")
        .or_else(|| fields.get("isFinal"))
        .is_some();
    if data.text.trim().is_empty() && !data.temp.is_empty() {
        data.is_final = false;
    } else if !explicit_final {
        data.is_final = !data.text.trim().is_empty() && data.temp.is_empty();
    }
    Ok(data)
}

pub struct GetNoticSession {
    socket: Socket,
    pending_ping: Option<(Instant, u64)>,
    last_ping: Instant,
    ping_id: u64,
    slow: bool,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const PING_INTERVAL: Duration = Duration::from_secs(5);
const SLOW_PING_AFTER: Duration = Duration::from_secs(3);

fn next_ping_id(id: u64) -> u64 {
    if id >= MAX_SAFE_INTEGER { 1 } else { id + 1 }
}

/// A read that ended at the socket's read timeout rather than failing.
fn is_read_timeout(err: &tungstenite::Error) -> bool {
    matches!(
        err,
        tungstenite::Error::Io(io)
            if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
    )
}

/// The connection URL, as the web client builds it:
/// `…/ws/transcription?user_id=…&token=…[&session_uuid=…]`.
fn connection_url(config: &GetNoticConfig) -> Result<Url> {
    let mut url = Url::parse(&config.websocket_url).context("invalid getnotic WebSocket URL")?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("user_id", config.user_id.trim())
            .append_pair("token", config.bearer_token.trim());
        if let Some(session) = config
            .session_uuid
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            query.append_pair("session_uuid", session);
        }
    }
    Ok(url)
}

fn connection_endpoint(config: &GetNoticConfig) -> Result<String> {
    let mut url = Url::parse(&config.websocket_url).context("invalid getnotic WebSocket URL")?;
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.to_string())
}

/// The WebSocket upgrade request. tungstenite sends a hand-built
/// `http::Request` as is, so the request starts from the URL, which adds the
/// `Sec-WebSocket-Key`, `Upgrade` and version headers. The bearer header is
/// kept beside the URL token.
fn handshake_request(config: &GetNoticConfig) -> Result<tungstenite::http::Request<()>> {
    let mut request = connection_url(config)?
        .as_str()
        .into_client_request()
        .context("build getnotic WebSocket request")?;
    let authorization = format!("Bearer {}", config.bearer_token)
        .parse()
        .context("getnotic bearer token is not a valid header value")?;
    request
        .headers_mut()
        .insert(tungstenite::http::header::AUTHORIZATION, authorization);
    Ok(request)
}

fn connection_error_detail(error: &tungstenite::Error) -> String {
    match error {
        tungstenite::Error::Io(error) => match error.kind() {
            std::io::ErrorKind::TimedOut => "TCP connection timed out".into(),
            std::io::ErrorKind::ConnectionRefused => "TCP connection refused".into(),
            _ => format!("TCP connection failed ({})", error.kind()),
        },
        tungstenite::Error::Http(response) => {
            format!("HTTP upgrade rejected (status {})", response.status())
        }
        tungstenite::Error::Protocol(_) => "WebSocket protocol error".into(),
        tungstenite::Error::Tls(_) => "TLS handshake failed".into(),
        tungstenite::Error::Url(error) => match error {
            tungstenite::error::UrlError::UnableToConnect(_) => "TCP connection failed".into(),
            tungstenite::error::UrlError::TlsFeatureNotEnabled => "TLS support unavailable".into(),
            tungstenite::error::UrlError::UnsupportedUrlScheme
            | tungstenite::error::UrlError::NoHostName
            | tungstenite::error::UrlError::EmptyHostName
            | tungstenite::error::UrlError::NoPathOrQuery => "URL validation failed".into(),
        },
        _ => "WebSocket handshake failed".into(),
    }
}

impl GetNoticSession {
    pub fn connect(config: &GetNoticConfig) -> Result<Self> {
        config.validate()?;
        let request = handshake_request(config)?;
        let endpoint = connection_endpoint(config)?;
        let (socket, _) = connect(request).map_err(|error| {
            anyhow::anyhow!(
                "connect to getnotic transcription at {endpoint}: {}",
                connection_error_detail(&error),
            )
        })?;
        Ok(Self {
            socket,
            pending_ping: None,
            last_ping: Instant::now(),
            ping_id: 0,
            slow: false,
        })
    }

    /// Allows a realtime loop to poll incoming events without blocking audio.
    pub fn set_read_timeout(&mut self, timeout: std::time::Duration) -> Result<()> {
        match self.socket.get_mut() {
            tungstenite::stream::MaybeTlsStream::Plain(stream) => {
                stream.set_read_timeout(Some(timeout))
            }
            tungstenite::stream::MaybeTlsStream::NativeTls(stream) => {
                stream.get_ref().set_read_timeout(Some(timeout))
            }
            _ => bail!("unsupported GetNotic WebSocket transport"),
        }
        .context("setting GetNotic read timeout")
    }

    /// Bound each audio write so a stalled endpoint cannot hang recording stop.
    pub fn set_write_timeout(&mut self, timeout: Duration) -> Result<()> {
        match self.socket.get_mut() {
            MaybeTlsStream::Plain(stream) => stream.set_write_timeout(Some(timeout)),
            MaybeTlsStream::NativeTls(stream) => stream.get_ref().set_write_timeout(Some(timeout)),
            _ => bail!("unsupported WebSocket transport"),
        }
        .context("setting transcription write timeout")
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

    /// The server assigns the meeting, as for the web client; `_meeting_id`
    /// only keeps the local call sites unchanged.
    pub fn start(&mut self, config: &GetNoticConfig, _meeting_id: u64) -> Result<()> {
        self.send_json(&StartMessage::new(config))
    }

    pub fn start_or_resume(&mut self, config: &GetNoticConfig, meeting_id: u64) -> Result<()> {
        if let Some(session_uuid) = config
            .session_uuid
            .as_deref()
            .filter(|v| !v.trim().is_empty())
        {
            self.resume(session_uuid)
        } else {
            self.start(config, meeting_id)
        }
    }

    pub fn resume(&mut self, session_uuid: &str) -> Result<()> {
        self.send_json(&ResumeMessage {
            kind: "resume",
            session_uuid,
        })
    }

    pub fn pause(&mut self) -> Result<()> {
        self.send_json(&Command::<()> {
            kind: "pause",
            data: None,
        })
    }

    pub fn send_audio(&mut self, audio: Vec<u8>) -> Result<()> {
        self.socket
            .send(Message::Binary(audio.into()))
            .context("send getnotic audio")
    }

    /// Measure the current transcription socket without sending any audio.
    pub fn probe_connection(&mut self) -> Result<bool> {
        if let Some((sent, id)) = self.pending_ping {
            let elapsed = sent.elapsed();
            if elapsed >= PING_INTERVAL {
                bail!("transcription ping {id} timed out");
            }
            if elapsed >= SLOW_PING_AFTER {
                self.slow = true;
            }
        }
        if self.pending_ping.is_none() && self.last_ping.elapsed() >= PING_INTERVAL {
            self.ping_id = next_ping_id(self.ping_id);
            self.last_ping = Instant::now();
            self.send_json(&PingMessage {
                kind: "ping",
                id: self.ping_id,
            })
            .context("checking transcription connection")?;
            self.pending_ping = Some((self.last_ping, self.ping_id));
        }
        Ok(self.slow)
    }

    fn observe_pong(&mut self, id: u64) {
        let Some((sent, pending_id)) = self.pending_ping else {
            return;
        };
        if id != pending_id {
            return;
        }
        let rtt = sent.elapsed();
        self.slow = rtt >= Duration::from_millis(800);
        self.pending_ping = None;
        log::debug!(
            "transcription ping round trip: {:.1} ms",
            rtt.as_secs_f64() * 1000.0
        );
    }

    fn handle_event(&mut self, event: ServerEvent) -> Option<ServerEvent> {
        if let ServerEvent::Pong { id } = event {
            self.observe_pong(id);
            None
        } else {
            Some(event)
        }
    }

    pub fn recv(&mut self) -> Result<ServerEvent> {
        loop {
            let event = match self.socket.read().context("read getnotic message")? {
                Message::Text(text) => parse_server_event(text.as_bytes())?,
                Message::Binary(bytes) => parse_server_event(&bytes)?,
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Close(frame) => bail!("getnotic WebSocket closed: {frame:?}"),
                _ => continue,
            };
            if let Some(event) = self.handle_event(event) {
                return Ok(event);
            }
        }
    }

    /// `None` when the read timeout passed with no message. The timeout is
    /// an IO error whose kind differs by platform (`WouldBlock` / EAGAIN on
    /// macOS and Linux, `TimedOut` on Windows), so it is matched by kind.
    pub fn recv_nonblocking(&mut self) -> Result<Option<ServerEvent>> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    if let Some(event) = self.handle_event(parse_server_event(text.as_bytes())?) {
                        return Ok(Some(event));
                    }
                }
                Ok(Message::Binary(bytes)) => {
                    if let Some(event) = self.handle_event(parse_server_event(&bytes)?) {
                        return Ok(Some(event));
                    }
                }
                Ok(Message::Close(frame)) => bail!("getnotic WebSocket closed: {frame:?}"),
                Ok(_) => continue,
                Err(err) if is_read_timeout(&err) => return Ok(None),
                Err(err) => return Err(err).context("read getnotic message"),
            }
        }
    }

    pub fn stop(&mut self) -> Result<()> {
        self.send_json(&Command::<()> {
            kind: "stop",
            data: None,
        })
    }

    pub fn close(&mut self) -> Result<()> {
        self.socket
            .close(None)
            .context("close getnotic transcription")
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
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for sample in samples {
            bytes.extend_from_slice(
                &((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes(),
            );
        }
        // The server forwards audio to Soniox as a live stream and closes it on
        // `stop`, so audio sent all at once is dropped. Send 100 ms chunks at
        // twice real time, collecting results as they arrive.
        let chunk_bytes = batch_chunk_bytes(config);
        let pace = Duration::from_millis(BATCH_CHUNK_MS / BATCH_SPEEDUP);
        self.set_read_timeout(Duration::from_millis(5))?;
        let mut final_segments = Vec::new();
        for chunk in bytes.chunks(chunk_bytes) {
            self.send_audio(chunk.to_vec())?;
            self.collect_finals(&mut final_segments)?;
            thread::sleep(pace);
        }
        // Wait for the last results, then stop.
        let mut quiet_since = std::time::Instant::now();
        let deadline = std::time::Instant::now() + BATCH_RESULT_WAIT_MAX;
        while quiet_since.elapsed() < BATCH_RESULT_QUIET && std::time::Instant::now() < deadline {
            if self.collect_finals(&mut final_segments)? {
                quiet_since = std::time::Instant::now();
            }
            thread::sleep(Duration::from_millis(50));
        }
        self.stop()?;
        self.set_read_timeout(Duration::from_secs(10))?;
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

    /// Reads every waiting message; true when any transcription arrived.
    fn collect_finals(&mut self, finals: &mut Vec<Transcription>) -> Result<bool> {
        let mut received = false;
        while let Some(event) = self.recv_nonblocking()? {
            match event {
                ServerEvent::Transcription { data } => {
                    received = true;
                    if data.is_final {
                        finals.push(data);
                    }
                }
                ServerEvent::Error { error, data } => bail!(
                    "getnotic transcription failed: {}",
                    error
                        .or_else(|| data.map(|v| v.to_string()))
                        .unwrap_or_else(|| "unknown error".into())
                ),
                _ => {}
            }
        }
        Ok(received)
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
    fn missing_pong_warns_and_matching_pong_clears_the_warning() {
        use tungstenite::protocol::Role;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        for stream in [&tcp, &peer] {
            stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .unwrap();
        }
        let mut peer = WebSocket::from_raw_socket(peer, Role::Server, None);
        let mut session = GetNoticSession {
            socket: WebSocket::from_raw_socket(MaybeTlsStream::Plain(tcp), Role::Client, None),
            pending_ping: None,
            last_ping: Instant::now() - Duration::from_secs(5),
            ping_id: 7,
            slow: false,
        };
        assert!(!session.probe_connection().unwrap());
        let Message::Text(ping) = peer.read().unwrap() else {
            panic!("expected JSON ping");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&ping).unwrap(),
            serde_json::json!({"type":"ping", "id":8})
        );
        peer.send(Message::Text(r#"{"type":"pong","id":7}"#.into()))
            .unwrap();
        peer.send(Message::Text(r#"{"type":"started"}"#.into()))
            .unwrap();
        session.recv_nonblocking().unwrap();
        session.pending_ping = Some((Instant::now() - Duration::from_secs(3), 8));
        assert!(session.probe_connection().unwrap());
        assert_eq!(session.ping_id, 8);
        assert_eq!(session.pending_ping.map(|(_, id)| id), Some(8));
        session.pending_ping = Some((Instant::now(), 8));
        peer.send(Message::Text(r#"{"type":"pong","id":8}"#.into()))
            .unwrap();
        peer.send(Message::Text(r#"{"type":"started"}"#.into()))
            .unwrap();
        session.recv_nonblocking().unwrap();
        assert!(!session.probe_connection().unwrap());
    }

    #[test]
    fn missing_pong_ends_the_connection_after_one_ping_interval() {
        use tungstenite::protocol::Role;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        let mut session = GetNoticSession {
            socket: WebSocket::from_raw_socket(MaybeTlsStream::Plain(tcp), Role::Client, None),
            pending_ping: Some((Instant::now() - PING_INTERVAL, 42)),
            last_ping: Instant::now() - PING_INTERVAL,
            ping_id: 42,
            slow: false,
        };

        let error = session.probe_connection().unwrap_err();
        assert!(error.to_string().contains("ping 42 timed out"));
    }

    #[test]
    fn ping_ids_stay_within_the_javascript_safe_integer_range() {
        assert_eq!(next_ping_id(MAX_SAFE_INTEGER - 1), MAX_SAFE_INTEGER);
        assert_eq!(next_ping_id(MAX_SAFE_INTEGER), 1);
    }

    #[test]
    fn connection_failures_are_not_mislabeled_as_url_validation() {
        assert_eq!(
            connection_error_detail(&tungstenite::Error::Url(
                tungstenite::error::UrlError::UnableToConnect(
                    "ws://private-host/path?token=secret".into()
                )
            )),
            "TCP connection failed"
        );
        assert_eq!(
            connection_error_detail(&tungstenite::Error::Url(
                tungstenite::error::UrlError::UnsupportedUrlScheme
            )),
            "URL validation failed"
        );
    }

    #[test]
    fn read_timeouts_are_not_failures() {
        // macOS reports the read timeout as EAGAIN (os error 35), whose text
        // is "Resource temporarily unavailable", not "timed out".
        let eagain = tungstenite::Error::Io(std::io::Error::from_raw_os_error(35));
        if cfg!(target_os = "macos") {
            assert!(is_read_timeout(&eagain));
        }
        for kind in [std::io::ErrorKind::WouldBlock, std::io::ErrorKind::TimedOut] {
            assert!(is_read_timeout(&tungstenite::Error::Io(kind.into())));
        }
        assert!(!is_read_timeout(&tungstenite::Error::Io(
            std::io::ErrorKind::ConnectionReset.into()
        )));
        assert!(!is_read_timeout(&tungstenite::Error::ConnectionClosed));
    }

    #[test]
    fn parses_flat_transcription_like_the_web_client() {
        let finished = parse_server_event(
            br#"{"type":"transcription","text":"hello","temp":"","speaker":"Speaker 1","is_final":true}"#,
        )
        .unwrap();
        let ServerEvent::Transcription { data } = finished else {
            panic!("not a transcription")
        };
        assert_eq!(data.text, "hello");
        assert_eq!(data.speaker, "Speaker 1");
        assert!(data.is_final);

        let partial =
            parse_server_event(br#"{"type":"transcription","text":"","temp":"hel"}"#).unwrap();
        let ServerEvent::Transcription { data } = partial else {
            panic!("not a transcription")
        };
        assert_eq!(data.text, "");
        assert_eq!(data.temp, "hel");
        assert!(!data.is_final);
    }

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
                    temp: String::new(),
                    translation_status: String::new(),
                    language: String::new(),
                    timestamp: None,
                    utterance_id: None,
                }
            }
        );
    }

    #[test]
    fn handshake_request_is_a_websocket_upgrade() {
        let config = GetNoticConfig {
            websocket_url: "wss://transcription.example/ws".into(),
            bearer_token: "test-token".into(),
            user_id: "42".into(),
            language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
            target_language: None,
        };
        let request = handshake_request(&config).unwrap();
        let headers = request.headers();
        assert!(headers.contains_key("sec-websocket-key"));
        assert_eq!(headers["upgrade"], "websocket");
        assert_eq!(headers["sec-websocket-version"], "13");
        assert_eq!(headers["authorization"], "Bearer test-token");
        let query = request.uri().query().unwrap_or_default();
        assert!(query.contains("user_id=42"), "{query}");
        assert!(query.contains("token=test-token"), "{query}");
        assert!(!query.contains("session_uuid"), "{query}");
    }

    #[test]
    fn connection_url_carries_session_uuid_when_resuming() {
        let mut config = GetNoticConfig {
            websocket_url: "wss://example.test/ws/transcription".into(),
            bearer_token: "a b&c".into(),
            user_id: "7".into(),
            language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: Some("session-1".into()),
            target_language: None,
        };
        let url = connection_url(&config).unwrap();
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("user_id".into(), "7".into()),
                ("token".into(), "a b&c".into()),
                ("session_uuid".into(), "session-1".into()),
            ]
        );
        config.user_id = " ".into();
        assert!(config.validate().is_err());
    }

    #[test]
    fn connection_endpoint_omits_credentials_and_session_query() {
        let config = GetNoticConfig {
            websocket_url: "ws://localhost:3000/ws/transcription?token=secret".into(),
            bearer_token: "secret".into(),
            user_id: "123".into(),
            language: None,
            target_language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: Some("private-session".into()),
        };
        let endpoint = connection_endpoint(&config).unwrap();
        assert_eq!(endpoint, "ws://localhost:3000/ws/transcription");
        assert!(!endpoint.contains("secret"));
        assert!(!endpoint.contains("private-session"));
    }

    #[test]
    fn validates_secure_transport() {
        let config = GetNoticConfig {
            websocket_url: "http://localhost/ws".into(),
            bearer_token: "x".into(),
            user_id: "1".into(),
            language: None,
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
            target_language: None,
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
    fn start_and_resume_messages_match_the_web_client() {
        let mut config = GetNoticConfig {
            websocket_url: "wss://example.test/ws/transcription".into(),
            bearer_token: "token".into(),
            user_id: "7".into(),
            language: Some("zh".into()),
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
            target_language: None,
        };
        let start = serde_json::to_value(StartMessage::new(&config)).unwrap();
        assert_eq!(
            start,
            serde_json::json!({
                "type": "start",
                "audio_format": "pcm_s16le",
                "sample_rate": 16_000,
                "num_channels": 1,
                "language_hints": ["zh"],
                "stt": "sst",
            })
        );
        config.language = None;
        let start = serde_json::to_value(StartMessage::new(&config)).unwrap();
        assert!(start.get("language_hints").is_none());
        let resume = serde_json::to_value(ResumeMessage {
            kind: "resume",
            session_uuid: "session-1",
        })
        .unwrap();
        assert_eq!(
            resume,
            serde_json::json!({ "type": "resume", "session_uuid": "session-1" })
        );
    }

    #[test]
    fn translation_adds_the_target_language_to_the_hints() {
        let mut config = GetNoticConfig {
            websocket_url: "wss://example.test/ws".into(),
            bearer_token: "token".into(),
            user_id: "7".into(),
            language: Some("zh".into()),
            target_language: Some("en".into()),
            sample_rate: 16_000,
            channels: 1,
            format: "pcm_s16le".into(),
            session_uuid: None,
        };
        assert_eq!(language_hints(&config), vec!["zh", "en"]);
        config.target_language = Some("zh".into());
        assert_eq!(language_hints(&config), vec!["zh"]);
        config.language = Some("auto".into());
        config.target_language = Some("en".into());
        assert_eq!(language_hints(&config), vec!["en"]);
        config.target_language = None;
        assert!(language_hints(&config).is_empty());
    }
}
