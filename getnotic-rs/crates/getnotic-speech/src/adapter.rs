//! Provider-neutral transcription boundary.
//!
//! The recorder and pipeline should depend on these types rather than on a
//! concrete Whisper, WebSocket, or vendor protocol.

use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use anyhow::Result;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptionWord {
    pub text: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptionResult {
    pub text: String,
    pub segments: Vec<TranscriptionSegment>,
    pub words: Vec<TranscriptionWord>,
    pub detected_language: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptionSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub confidence_millis: Option<u32>,
    /// The provider's speaker label ("1", "2"); empty when it does not separate speakers.
    pub speaker: String,
}

pub struct TranscriptionRequest<'a> {
    pub model: &'a str,
    pub language: Option<&'a str>,
    pub vocabulary: Option<&'a str>,
    pub prior_context: Option<&'a str>,
}

/// Recent words fed to prompt-capable providers for chunk continuity.
#[derive(Clone, Debug)]
pub struct TranscriptTrail {
    words: VecDeque<String>,
    capacity: usize,
}

impl TranscriptTrail {
    pub fn new(capacity: usize) -> Self {
        Self {
            words: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    pub fn push(&mut self, text: &str) {
        for word in text.split_whitespace() {
            if self.words.len() == self.capacity {
                self.words.pop_front();
            }
            self.words.push_back(word.to_string());
        }
        self.collapse_repetition();
    }

    pub fn prompt(&self) -> Option<String> {
        (!self.words.is_empty()).then(|| self.words.iter().cloned().collect::<Vec<_>>().join(" "))
    }

    pub fn clear(&mut self) {
        self.words.clear();
    }

    fn collapse_repetition(&mut self) {
        for size in 1..=7 {
            let len = self.words.len();
            if len < size * 2 {
                continue;
            }
            let repeated = (0..size).all(|i| {
                self.words[len - size + i].eq_ignore_ascii_case(&self.words[len - size * 2 + i])
            });
            if repeated {
                for _ in 0..size {
                    self.words.pop_back();
                }
                self.collapse_repetition();
                break;
            }
        }
    }
}

impl Default for TranscriptTrail {
    fn default() -> Self {
        Self::new(150)
    }
}

pub trait TranscriptionAdapter: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn supports_language(&self, language: &str) -> bool;
    fn supports_word_timestamps(&self) -> bool;

    fn transcribe(
        &self,
        request: TranscriptionRequest<'_>,
        audio: &Path,
    ) -> Pin<Box<dyn Future<Output = Result<TranscriptionResult>> + Send + '_>>;
}

pub trait MeetingTranscriptionAdapter: Send + Sync {
    fn provider_id(&self) -> &'static str;
    fn transcribe_meeting(
        &self,
        mic: Option<&Path>,
        system: Option<&Path>,
        options: &crate::TranscribeOptions,
        progress: &mut dyn FnMut(crate::TranscribeProgress),
    ) -> Result<getnotic_core::Transcript>;
}

pub struct LocalTranscriptionAdapter {
    transcriber: Arc<crate::Transcriber>,
}

impl LocalTranscriptionAdapter {
    pub fn new(transcriber: Arc<crate::Transcriber>) -> Self {
        Self { transcriber }
    }

    pub fn model(&self) -> &'static crate::models::SpeechModel {
        self.transcriber.model()
    }
}

impl MeetingTranscriptionAdapter for LocalTranscriptionAdapter {
    fn provider_id(&self) -> &'static str {
        "local"
    }

    fn transcribe_meeting(
        &self,
        mic: Option<&Path>,
        system: Option<&Path>,
        options: &crate::TranscribeOptions,
        progress: &mut dyn FnMut(crate::TranscribeProgress),
    ) -> Result<getnotic_core::Transcript> {
        self.transcriber
            .transcribe_meeting(mic, system, options, progress)
    }
}

impl MeetingTranscriptionAdapter for crate::Transcriber {
    fn provider_id(&self) -> &'static str {
        "local"
    }

    fn transcribe_meeting(
        &self,
        mic: Option<&Path>,
        system: Option<&Path>,
        options: &crate::TranscribeOptions,
        progress: &mut dyn FnMut(crate::TranscribeProgress),
    ) -> Result<getnotic_core::Transcript> {
        crate::Transcriber::transcribe_meeting(self, mic, system, options, progress)
    }
}

impl TranscriptionAdapter for LocalTranscriptionAdapter {
    fn provider_id(&self) -> &'static str {
        "local"
    }
    fn supports_language(&self, _language: &str) -> bool {
        true
    }
    fn supports_word_timestamps(&self) -> bool {
        true
    }

    fn transcribe(
        &self,
        request: TranscriptionRequest<'_>,
        audio: &Path,
    ) -> Pin<Box<dyn Future<Output = Result<TranscriptionResult>> + Send + '_>> {
        let transcriber = Arc::clone(&self.transcriber);
        let language = request.language.map(str::to_string);
        let audio = audio.to_path_buf();
        Box::pin(async move {
            let samples = getnotic_audio::read_mono_16k(&audio)?;
            let segments =
                transcriber.transcribe_samples(samples.as_slice(), language.as_deref())?;
            Ok(TranscriptionResult {
                text: segments
                    .iter()
                    .map(|segment| segment.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
                segments: segments
                    .iter()
                    .map(|segment| TranscriptionSegment {
                        start_ms: (segment.start * 1000.0).max(0.0) as u64,
                        end_ms: (segment.end * 1000.0).max(0.0) as u64,
                        text: segment.text.clone(),
                        confidence_millis: None,
                        speaker: String::new(),
                    })
                    .collect(),
                words: Vec::new(),
                detected_language: language,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake;

    impl TranscriptionAdapter for Fake {
        fn provider_id(&self) -> &'static str {
            "fake"
        }
        fn supports_language(&self, language: &str) -> bool {
            language == "auto" || language == "en"
        }
        fn supports_word_timestamps(&self) -> bool {
            true
        }
        fn transcribe(
            &self,
            request: TranscriptionRequest<'_>,
            _audio: &Path,
        ) -> Pin<Box<dyn Future<Output = Result<TranscriptionResult>> + Send + '_>> {
            let text = request.prior_context.unwrap_or_default().to_string();
            Box::pin(async move {
                Ok(TranscriptionResult {
                    text,
                    segments: Vec::new(),
                    ..Default::default()
                })
            })
        }
    }

    #[test]
    fn provider_capabilities_are_explicit() {
        let adapter = Fake;
        assert_eq!(adapter.provider_id(), "fake");
        assert!(adapter.supports_language("auto"));
        assert!(adapter.supports_word_timestamps());
    }

    #[test]
    fn trail_bounds_context_and_removes_repeated_tail() {
        let mut trail = TranscriptTrail::new(4);
        trail.push("one two two");
        assert_eq!(trail.prompt().as_deref(), Some("one two"));
        trail.push("three four five");
        assert_eq!(trail.prompt().as_deref(), Some("two three four five"));
    }
}
