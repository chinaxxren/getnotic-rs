use std::path::Path;

use crate::secrets::{ProviderSecret, read_provider_secret};
use anyhow::{Context as _, Result, bail};
use getnotic_core::settings::{
    RemoteTranscriptionProvider, TranscriptionConfig, TranscriptionProviderConfig,
};
use getnotic_speech::{TranscriptionSegment, TranscriptionWord};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudProvider {
    Deepgram,
    Groq,
}

pub struct CloudTranscriptionAdapter {
    pub provider: CloudProvider,
    pub api_key: String,
    pub model: String,
    pub base_url: String,
}

pub fn from_config(
    config: &TranscriptionConfig,
    language: &str,
) -> Option<CloudTranscriptionAdapter> {
    let TranscriptionProviderConfig::Remote {
        provider: configured,
        model,
        base_url,
    } = config.resolve(language)
    else {
        return None;
    };
    let (provider, secret) = match configured {
        RemoteTranscriptionProvider::Deepgram => {
            (CloudProvider::Deepgram, ProviderSecret::Deepgram)
        }
        RemoteTranscriptionProvider::Groq => (CloudProvider::Groq, ProviderSecret::Groq),
        RemoteTranscriptionProvider::Generic => return None,
    };
    Some(CloudTranscriptionAdapter {
        provider,
        api_key: read_provider_secret(secret)?,
        model: model.clone(),
        base_url: base_url.clone(),
    })
}

impl CloudTranscriptionAdapter {
    pub fn transcribe(
        &self,
        audio: &Path,
        language: Option<&str>,
    ) -> Result<getnotic_speech::TranscriptionResult> {
        let bytes = std::fs::read(audio).context("reading cloud transcription audio")?;
        let language = language.filter(|value| !value.trim().is_empty() && *value != "auto");
        match self.provider {
            CloudProvider::Deepgram => self.deepgram(&bytes, language),
            CloudProvider::Groq => self.groq(&bytes, language),
        }
    }

    fn deepgram(
        &self,
        audio: &[u8],
        language: Option<&str>,
    ) -> Result<getnotic_speech::TranscriptionResult> {
        let mut url = format!(
            "{}/v1/listen?model={}&smart_format=true&utterances=true",
            self.base_url.trim_end_matches('/'),
            self.model
        );
        if let Some(language) = language {
            url.push_str(&format!("&language={language}"));
        }
        let response = ureq::post(&url)
            .header("Authorization", format!("Token {}", self.api_key))
            .header("Content-Type", "audio/wav")
            .send(audio)
            .context("calling Deepgram")?;
        let value: serde_json::Value = response
            .into_body()
            .read_json()
            .context("decoding Deepgram response")?;
        if let Some(error) = value.get("err_msg").and_then(serde_json::Value::as_str) {
            bail!("Deepgram: {error}");
        }
        let transcript = value
            .pointer("/results/channels/0/alternatives/0/transcript")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(getnotic_speech::TranscriptionResult {
            text: transcript.clone(),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 0,
                speaker: String::new(),
                text: transcript,
                confidence_millis: None,
            }],
            words: Vec::<TranscriptionWord>::new(),
            detected_language: language.map(str::to_string),
        })
    }

    fn groq(
        &self,
        audio: &[u8],
        language: Option<&str>,
    ) -> Result<getnotic_speech::TranscriptionResult> {
        let boundary = "getnotic-transcription-boundary";
        let mut body = Vec::new();
        macro_rules! field {
            ($name:expr, $value:expr) => {
                body.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                        $name, $value
                    )
                    .as_bytes(),
                );
            };
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
        body.extend_from_slice(audio);
        body.extend_from_slice(b"\r\n");
        field!("model", &self.model);
        field!("response_format", "verbose_json");
        if let Some(language) = language {
            field!("language", language);
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let response = ureq::post(&format!(
            "{}/audio/transcriptions",
            self.base_url.trim_end_matches('/')
        ))
        .header("Authorization", format!("Bearer {}", self.api_key))
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body)
        .context("calling Groq")?;
        let value: serde_json::Value = response
            .into_body()
            .read_json()
            .context("decoding Groq response")?;
        let transcript = value
            .get("text")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(getnotic_speech::TranscriptionResult {
            text: transcript.clone(),
            segments: vec![TranscriptionSegment {
                start_ms: 0,
                end_ms: 0,
                speaker: String::new(),
                text: transcript,
                confidence_millis: None,
            }],
            words: Vec::new(),
            detected_language: language.map(str::to_string),
        })
    }
}
