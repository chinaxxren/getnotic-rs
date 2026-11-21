use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use getnotic_speech::{RawSegment, StreamingUpdate};
use serde_json::Value;
use tungstenite::{Message, WebSocket, client::IntoClientRequest, stream::MaybeTlsStream};
use url::Url;

pub(super) const ENGINE: &str = "deepgram-realtime";

fn endpoint(base: &str, model: &str, language: &str) -> Result<Url> {
    let mut url = Url::parse(base).map_err(|_| anyhow!("Invalid Deepgram server URL"))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "Use an HTTPS server origin for Deepgram, without a path or credentials"
    );
    ensure!(!model.trim().is_empty(), "Enter a Deepgram model ID");
    url.set_scheme("wss")
        .map_err(|_| anyhow!("Invalid Deepgram server URL"))?;
    url.set_path("/v1/listen");
    url.query_pairs_mut().extend_pairs([
        ("model", model),
        ("encoding", "linear16"),
        ("sample_rate", "16000"),
        ("channels", "1"),
        ("interim_results", "true"),
        ("punctuate", "true"),
        ("diarize", "true"),
    ]);
    if !language.is_empty() && language != "auto" {
        url.query_pairs_mut().append_pair("language", language);
    } else if model == "nova-3" {
        url.query_pairs_mut().append_pair("language", "multi");
    }
    Ok(url)
}

pub fn validate_settings(base: &str, model: &str) -> Result<()> {
    endpoint(base, model, "").map(|_| ())
}

pub(crate) fn credential_account(base: &str) -> Result<String> {
    let url = endpoint(base, "nova-3", "")?;
    Ok(format!(
        "deepgram-live:{}",
        url.origin().ascii_serialization()
    ))
}

pub(super) struct Stream {
    socket: WebSocket<MaybeTlsStream<TcpStream>>,
    last_sent: Instant,
}

impl Stream {
    #[cfg(test)]
    pub(super) fn fixture(tcp: TcpStream) -> Self {
        let (socket, _) =
            tungstenite::client("ws://localhost/v1/listen", MaybeTlsStream::Plain(tcp)).unwrap();
        if let MaybeTlsStream::Plain(tcp) = socket.get_ref() {
            tcp.set_read_timeout(Some(Duration::from_millis(20)))
                .unwrap();
        }
        Self {
            socket,
            last_sent: Instant::now(),
        }
    }

    pub(super) fn connect(base: &str, model: &str, language: &str, key: &str) -> Result<Self> {
        let url = endpoint(base, model, language)?;
        let host = url.host_str().unwrap();
        let addresses = (host.trim_matches(['[', ']']), url.port().unwrap_or(443))
            .to_socket_addrs()
            .map_err(|_| anyhow!("Could not resolve Deepgram server"))?;
        let tcp = addresses
            .take(2)
            .find_map(|address| TcpStream::connect_timeout(&address, Duration::from_secs(3)).ok())
            .ok_or_else(|| anyhow!("Could not connect to Deepgram"))?;
        tcp.set_read_timeout(Some(Duration::from_secs(4)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(2)))?;
        let mut request = url.as_str().into_client_request()?;
        request.headers_mut().insert(
            "authorization",
            format!("Token {key}")
                .parse()
                .map_err(|_| anyhow!("Invalid Deepgram API key"))?,
        );
        // No redirect or credential forwarding to another origin.
        let (mut socket, _) = tungstenite::client_tls_with_config(request, tcp, None, None)
            .map_err(|error| match error {
                tungstenite::handshake::HandshakeError::Failure(tungstenite::Error::Http(
                    reply,
                )) => {
                    anyhow!(
                        "Deepgram rejected the connection (HTTP {})",
                        reply.status().as_u16()
                    )
                }
                _ => anyhow!("Deepgram WebSocket handshake failed"),
            })?;
        if let MaybeTlsStream::NativeTls(stream) = socket.get_mut() {
            stream
                .get_ref()
                .set_read_timeout(Some(Duration::from_millis(20)))?;
        }
        Ok(Self {
            socket,
            last_sent: Instant::now(),
        })
    }

    pub(super) fn exchange(
        &mut self,
        bytes: Vec<u8>,
        flush: bool,
        cancel: &AtomicBool,
        mut publish: impl FnMut(&Value) -> Result<()>,
    ) -> Result<()> {
        let message = if flush {
            Some(Message::Text(r#"{"type":"CloseStream"}"#.into()))
        } else if !bytes.is_empty() {
            Some(Message::Binary(bytes))
        } else if self.last_sent.elapsed() >= Duration::from_secs(3) {
            Some(Message::Text(r#"{"type":"KeepAlive"}"#.into()))
        } else {
            None
        };
        if let Some(message) = message {
            self.socket
                .send(message)
                .map_err(|_| anyhow!("Deepgram audio connection failed"))?;
            self.last_sent = Instant::now();
        }
        let deadline = Instant::now()
            + if flush {
                Duration::from_secs(4)
            } else {
                Duration::from_millis(35)
            };
        let mut complete = false;
        while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    let value: Value = serde_json::from_str(&text)
                        .map_err(|_| anyhow!("Invalid Deepgram response"))?;
                    match value["type"].as_str() {
                        Some("Results") => publish(&value)?,
                        Some("Metadata") if flush => {
                            complete = true;
                            break;
                        }
                        Some("Error") => bail!("Deepgram reported a transcription error"),
                        _ => {}
                    }
                }
                Ok(Message::Close(_)) => bail!("Deepgram closed before transcription completed"),
                Ok(Message::Ping(_)) => self.socket.flush()?,
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    if !flush {
                        break;
                    }
                }
                Err(_) => bail!("Deepgram audio connection failed"),
            }
        }
        ensure!(
            !flush || complete,
            "Timed out finishing Deepgram transcription"
        );
        Ok(())
    }
}

pub(super) fn updates(value: &Value, offset: f64) -> Vec<(StreamingUpdate, Option<u64>)> {
    let alternative = &value["channel"]["alternatives"][0];
    let text = alternative["transcript"].as_str().unwrap_or_default();
    let final_result = value["is_final"].as_bool().unwrap_or(false);
    let start = value["start"].as_f64().unwrap_or_default().max(0.0);
    let end = start + value["duration"].as_f64().unwrap_or_default().max(0.0);
    let update = |text: String, start: f64, end: f64, speaker| {
        (
            StreamingUpdate {
                segment: RawSegment {
                    text,
                    start: offset + start,
                    end: offset + end.max(start),
                },
                is_final: final_result,
            },
            speaker,
        )
    };
    if text.trim().is_empty() {
        return Vec::new();
    }
    let words = alternative["words"].as_array();
    if final_result && let Some(words) = words {
        let mut groups: Vec<(StreamingUpdate, Option<u64>)> = Vec::new();
        for word in words {
            let Some(text) = word["punctuated_word"]
                .as_str()
                .or_else(|| word["word"].as_str())
            else {
                continue;
            };
            let speaker = word["speaker"].as_u64();
            let word_end = word["end"].as_f64().unwrap_or(end).clamp(start, end);
            if let Some((last, last_speaker)) = groups.last_mut()
                && *last_speaker == speaker
            {
                last.segment.text.push(' ');
                last.segment.text.push_str(text);
                last.segment.end = last.segment.end.max(offset + word_end);
            } else {
                groups.push(update(
                    text.into(),
                    word["start"].as_f64().unwrap_or(start).clamp(start, end),
                    word_end,
                    speaker,
                ));
            }
        }
        if groups.len() > 1 {
            return groups;
        }
    }
    vec![update(
        text.into(),
        start,
        end,
        words
            .and_then(|words| words.first())
            .and_then(|word| word["speaker"].as_u64()),
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn endpoint_does_not_allow_credentials_or_query_injection() {
        for invalid in [
            "http://example.test",
            "https://user@example.test",
            "https://example.test?x=y",
            "https://example.test/path",
        ] {
            assert!(validate_settings(invalid, "nova-3").is_err());
        }
        let url = endpoint("https://api.deepgram.com", "nova-3&foo=bar", "zh").unwrap();
        assert_eq!(url.scheme(), "wss");
        assert_eq!(url.path(), "/v1/listen");
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "model").unwrap().1,
            "nova-3&foo=bar"
        );
        assert!(!url.query_pairs().any(|(k, _)| k == "foo"));
        assert_eq!(
            credential_account("https://api.deepgram.com:443/").unwrap(),
            credential_account("https://api.deepgram.com").unwrap()
        );
        assert_ne!(
            credential_account("https://example.test").unwrap(),
            credential_account("https://api.deepgram.com").unwrap()
        );
    }

    #[test]
    fn final_results_split_on_voice_changes_and_keep_timestamps() {
        let result = json!({"start":0.0, "duration":2.0,"is_final":true,"channel":{"alternatives":[{
            "transcript":"Hello. Hi!","words":[{"punctuated_word":"Hello.","start":0.0,"end":1.0,"speaker":0},
            {"punctuated_word":"Hi!","start":1.0,"end":2.0,"speaker":1}]
        }]}});
        let updates = updates(&result, 4.0);
        assert_eq!(updates.len(), 2);
        assert!(updates.iter().all(|(update, _)| update.is_final));
        assert_eq!(
            (updates[0].0.segment.text.as_str(), updates[0].1),
            ("Hello.", Some(0))
        );
        assert_eq!(
            (
                updates[1].0.segment.start,
                updates[1].0.segment.end,
                updates[1].1
            ),
            (5.0, 6.0, Some(1))
        );
    }
}
