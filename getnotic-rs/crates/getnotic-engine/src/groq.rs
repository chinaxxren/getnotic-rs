//! Bounded, in-memory audio clips from the live capture worker only.
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use url::Url;

pub const BASE_URL: &str = "https://api.groq.com/openai/v1";
pub const MODEL: &str = "whisper-large-v3";
pub(super) const ENGINE: &str = "groq-realtime";
pub(super) const RATE: usize = 16_000;
pub(super) const CLIP_FRAMES: usize = 4 * RATE;

pub(super) fn translates_live(settings: &getnotic_core::Settings) -> bool {
    use getnotic_core::settings::{RemoteTranscriptionProvider, TranscriptionProviderConfig};
    matches!(
        settings.transcription_config.default,
        TranscriptionProviderConfig::Remote {
            provider: RemoteTranscriptionProvider::GroqLive,
            ..
        }
    ) && settings.live_translation
        && settings.live_target_language == "en"
        && settings.live_source_language != "en"
}

fn endpoint(base: &str) -> Result<Url> {
    let url = Url::parse(base).map_err(|_| anyhow!("Invalid Groq server URL"))?;
    ensure!(
        url.scheme() == "https"
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path().trim_end_matches('/') == "/openai/v1",
        "Use an HTTPS Groq API base ending in /openai/v1"
    );
    Ok(url)
}

pub fn validate_settings(base: &str, model: &str) -> Result<()> {
    endpoint(base)?;
    ensure!(
        matches!(model, MODEL | "whisper-large-v3-turbo"),
        "Choose whisper-large-v3 or whisper-large-v3-turbo for Groq"
    );
    Ok(())
}

pub(crate) fn credential_account(base: &str) -> Result<String> {
    Ok(format!(
        "groq-live:{}",
        endpoint(base)?.origin().ascii_serialization()
    ))
}

pub(super) struct Client {
    agent: ureq::Agent,
    base: Url,
    model: String,
    key: String,
}

impl Client {
    pub(super) fn new(base: &str, model: &str, key: String) -> Result<Self> {
        validate_settings(base, model)?;
        Ok(Self {
            agent: ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .middleware(getnotic_ai::network::observe)
                    .max_redirects(0)
                    .http_status_as_error(false)
                    .timeout_global(Some(Duration::from_secs(8)))
                    .build(),
            ),
            base: endpoint(base)?,
            model: model.into(),
            key,
        })
    }

    pub(super) fn request(&self, pcm: &[u8], language: &str, english: bool) -> Result<String> {
        let language = language.split(['-', '_']).next().unwrap_or_default();
        let hint = !english
            && language.len() == 2
            && language.bytes().all(|byte| byte.is_ascii_lowercase());
        let route = if english {
            "translations"
        } else {
            "transcriptions"
        };
        let mut url = self.base.clone();
        url.set_path(&format!("/openai/v1/audio/{route}"));
        let boundary = uuid::Uuid::new_v4().simple().to_string();
        let body = multipart(
            pcm,
            &boundary,
            if english { MODEL } else { &self.model },
            hint.then_some(language),
        );
        let response = self
            .agent
            .post(url.as_str())
            .header("Authorization", format!("Bearer {}", self.key))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .send(body.as_slice())
            .map_err(|_| anyhow!("Groq audio request failed"))?;
        ensure!(
            response.status().is_success(),
            "Groq {route} failed (HTTP {})",
            response.status().as_u16()
        );
        #[derive(Deserialize)]
        struct Reply {
            text: String,
        }
        let reply: Reply = response
            .into_body()
            .with_config()
            .limit(256 * 1024)
            .read_json()
            .map_err(|_| anyhow!("Invalid Groq audio response"))?;
        Ok(reply.text)
    }

    #[cfg(test)]
    pub(super) fn fixture(address: std::net::SocketAddr) -> Self {
        let mut client = Self::new(BASE_URL, MODEL, "fixture-key".into()).unwrap();
        client.base = Url::parse(&format!("http://{address}")).unwrap();
        client.agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(3)))
                .build(),
        );
        client
    }
}

fn multipart(pcm: &[u8], boundary: &str, model: &str, language: Option<&str>) -> Vec<u8> {
    let mut body = Vec::with_capacity(pcm.len() + 512);
    for (name, value) in [
        ("model", Some(model)),
        ("response_format", Some("json")),
        ("language", language),
    ] {
        if let Some(value) = value {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").bytes());
        }
    }
    body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"live.wav\"\r\nContent-Type: audio/wav\r\n\r\n").bytes());
    let len = pcm.len() as u32;
    body.extend(b"RIFF");
    body.extend((36 + len).to_le_bytes());
    body.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    body.extend((RATE as u32).to_le_bytes());
    body.extend((2 * RATE as u32).to_le_bytes());
    body.extend(b"\x02\0\x10\0data");
    body.extend(len.to_le_bytes());
    body.extend(pcm);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    body
}
