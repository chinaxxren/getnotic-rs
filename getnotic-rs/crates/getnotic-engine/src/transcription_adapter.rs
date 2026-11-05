//! Remote transcription adapter built on the GetNotic WebSocket protocol.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use anyhow::{Context as _, Result};
use getnotic_ai::getnotic_realtime::{GetNoticConfig, GetNoticSession};
use getnotic_speech::{
    TranscriptionAdapter, TranscriptionRequest, TranscriptionResult, TranscriptionSegment,
};

#[derive(Clone)]
pub struct RemoteTranscriptionAdapter {
    config: GetNoticConfig,
    meeting_id: u64,
}

impl RemoteTranscriptionAdapter {
    pub fn new(config: GetNoticConfig, meeting_id: u64) -> Self {
        Self { config, meeting_id }
    }
}

pub fn transcribe_blocking(
    adapter: &dyn TranscriptionAdapter,
    request: TranscriptionRequest<'_>,
    audio: &Path,
) -> Result<TranscriptionResult> {
    futures_executor::block_on(adapter.transcribe(request, audio))
}

impl TranscriptionAdapter for RemoteTranscriptionAdapter {
    fn provider_id(&self) -> &'static str {
        "getnotic"
    }

    fn supports_language(&self, _language: &str) -> bool {
        true
    }

    fn supports_word_timestamps(&self) -> bool {
        false
    }

    fn transcribe(
        &self,
        request: TranscriptionRequest<'_>,
        audio: &Path,
    ) -> Pin<Box<dyn Future<Output = Result<TranscriptionResult>> + Send + '_>> {
        let config = self.config.clone();
        let meeting_id = self.meeting_id;
        let audio = PathBuf::from(audio);
        let language = request.language.map(str::to_string);
        Box::pin(async move {
            let samples = getnotic_audio::read_mono_16k(&audio)
                .context("reading remote transcription audio")?;
            let mut session = GetNoticSession::connect_with_retry(&config, 3)
                .context("connecting to remote transcription provider")?;
            let segments = session.transcribe_pcm(&config, meeting_id, &samples)?;
            Ok(TranscriptionResult {
                text: segments
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                segments: segments
                    .iter()
                    .map(|segment| TranscriptionSegment {
                        start_ms: (segment.start_time.max(0.0) * 1000.0) as u64,
                        end_ms: (segment.end_time.max(segment.start_time).max(0.0) * 1000.0) as u64,
                        text: segment.text.clone(),
                        confidence_millis: (segment.confidence > 0.0)
                            .then_some((segment.confidence * 1000.0) as u32),
                        speaker: segment.speaker.trim().to_string(),
                    })
                    .collect(),
                words: Vec::new(),
                detected_language: language,
            })
        })
    }
}
