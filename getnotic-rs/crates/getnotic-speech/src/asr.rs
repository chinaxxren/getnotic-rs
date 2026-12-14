//! Loaded speech recognizers and how each model family is configured
//! and fed (`QwenASREngine`, `OnnxTranscriptionEngine` on macOS).

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use getnotic_core::LibraryPaths;
use parking_lot::Mutex;
use sherpa_onnx::{
    OfflineQwen3ASRModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
    OfflineSenseVoiceModelConfig, OfflineTransducerModelConfig, OfflineWhisperModelConfig,
    OnlineRecognizer, OnlineRecognizerConfig, OnlineStream,
};

use crate::models::{Family, SpeechModel, model_file};

/// Longest span each family decodes at once.
pub fn max_span_seconds(family: Family) -> f64 {
    match family {
        // `QwenASREngine`: spans of at most 15 s.
        Family::Qwen3Asr => 15.0,
        Family::NemoTransducer | Family::NemotronStreaming | Family::SenseVoice => 30.0,
        Family::Whisper => 28.0,
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        Family::CohereNano => 15.0,
    }
}

/// Recognizer output for one span; times in seconds from the span start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decoded {
    pub text: String,
    pub tokens: Vec<String>,
    pub timestamps: Vec<f32>,
}

/// Qwen3-ASR's prompt names languages in English (`language English`).
pub fn qwen_language_name(code: &str) -> Option<&'static str> {
    Some(match code {
        "zh" => "Chinese",
        "en" => "English",
        "yue" => "Cantonese",
        "ar" => "Arabic",
        "de" => "German",
        "fr" => "French",
        "es" => "Spanish",
        "pt" => "Portuguese",
        "id" => "Indonesian",
        "it" => "Italian",
        "ko" => "Korean",
        "ru" => "Russian",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "ja" => "Japanese",
        "tr" => "Turkish",
        "hi" => "Hindi",
        "ms" => "Malay",
        "nl" => "Dutch",
        "sv" => "Swedish",
        "da" => "Danish",
        "fi" => "Finnish",
        "pl" => "Polish",
        "cs" => "Czech",
        "fil" => "Filipino",
        "fa" => "Persian",
        "el" => "Greek",
        "hu" => "Hungarian",
        "mk" => "Macedonian",
        "ro" => "Romanian",
        _ => return None,
    })
}

/// `QwenASREngine.maxTokens`: clamp(seconds × 18, 128, 768).
fn qwen_max_new_tokens(samples: usize) -> i32 {
    let seconds = samples as f64 / 16_000.0;
    ((seconds * 18.0) as i32).clamp(128, 768)
}

fn path(file: impl AsRef<Path>) -> Option<String> {
    Some(file.as_ref().to_string_lossy().into_owned())
}

/// No interior NUL can reach the C API (the wrapper would panic).
fn c_safe(value: &str) -> String {
    value.replace('\0', "")
}

pub struct Asr {
    model: &'static SpeechModel,
    family: Family,
    base: OfflineRecognizerConfig,
    online: Option<Arc<OnlineRecognizer>>,
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    cohere: Option<Mutex<transcribe_cpp::Session>>,
    /// Language the current recognizer was built for (SenseVoice and Whisper
    /// fix it at creation), and the recognizer.
    current: Option<Mutex<(Option<String>, Arc<OfflineRecognizer>)>>,
}

impl Asr {
    pub fn load(paths: &LibraryPaths, model: &'static SpeechModel, threads: usize) -> Result<Self> {
        let family = model
            .family()
            .ok_or_else(|| anyhow!("{} is not a transcription model", model.display_name))?;
        let file = |name: &str| path(model_file(paths, model, name));
        let threads = threads.clamp(1, 64) as i32;
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.num_threads = threads;
        config.model_config.provider = Some("cpu".into());
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if family == Family::CohereNano {
            let session = transcribe_cpp::Model::load(model_file(paths, model, model.files[0]))?
                .session_with(&transcribe_cpp::SessionOptions {
                    n_threads: threads,
                    ..Default::default()
                })?;
            return Ok(Self {
                model,
                family,
                base: config,
                online: None,
                cohere: Some(Mutex::new(session)),
                current: None,
            });
        }
        let online = if family == Family::NemotronStreaming {
            let mut online_config = OnlineRecognizerConfig::default();
            online_config.model_config.num_threads = threads;
            online_config.model_config.provider = Some("cpu".into());
            online_config.model_config.transducer.encoder = file("encoder.int8.onnx");
            online_config.model_config.transducer.decoder = file("decoder.int8.onnx");
            online_config.model_config.transducer.joiner = file("joiner.int8.onnx");
            online_config.model_config.tokens = file("tokens.txt");
            online_config.decoding_method = Some("greedy_search".into());
            online_config.enable_endpoint = true;
            online_config.rule1_min_trailing_silence = 2.4;
            online_config.rule2_min_trailing_silence = 0.8;
            online_config.rule3_min_utterance_length = 12.0;
            Some(Arc::new(
                OnlineRecognizer::create(&online_config).ok_or_else(|| {
                    anyhow!(
                        "Could not load {}. Download it again in Settings → Models.",
                        model.display_name
                    )
                })?,
            ))
        } else {
            None
        };
        match family {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            Family::CohereNano => unreachable!("Cohere uses transcribe.cpp"),
            Family::Qwen3Asr => {
                config.model_config.qwen3_asr = OfflineQwen3ASRModelConfig {
                    conv_frontend: file("conv_frontend.onnx"),
                    encoder: file("encoder.int8.onnx"),
                    decoder: file("decoder.int8.onnx"),
                    tokenizer: path(model_file(paths, model, "tokenizer")),
                    max_total_len: 1024,
                    max_new_tokens: 512,
                    ..Default::default()
                };
                config.model_config.tokens = Some(String::new());
            }
            Family::NemoTransducer => {
                config.model_config.transducer = OfflineTransducerModelConfig {
                    encoder: file("encoder.int8.onnx"),
                    decoder: file("decoder.int8.onnx"),
                    joiner: file("joiner.int8.onnx"),
                };
                config.model_config.tokens = file("tokens.txt");
                config.model_config.model_type = Some("nemo_transducer".into());
                config.decoding_method = Some("greedy_search".into());
            }
            Family::NemotronStreaming => {}
            Family::SenseVoice => {
                config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
                    model: file("model.int8.onnx"),
                    language: Some("auto".into()),
                    use_itn: true,
                };
                config.model_config.tokens = file("tokens.txt");
            }
            Family::Whisper => {
                let prefix = if model.id == "whisper-large-v3" {
                    "large-v3"
                } else {
                    "turbo"
                };
                config.model_config.whisper = OfflineWhisperModelConfig {
                    encoder: file(&format!("{prefix}-encoder.int8.onnx")),
                    decoder: file(&format!("{prefix}-decoder.int8.onnx")),
                    language: Some(String::new()),
                    task: Some("transcribe".into()),
                    tail_paddings: -1,
                    ..Default::default()
                };
                config.model_config.tokens = file(&format!("{prefix}-tokens.txt"));
            }
        }
        let recognizer = if online.is_none() {
            Some(Arc::new(create(&config, model)?))
        } else {
            None
        };
        Ok(Self {
            model,
            family,
            base: config,
            online,
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            cohere: None,
            current: recognizer.map(|recognizer| Mutex::new((None, recognizer))),
        })
    }

    pub fn family(&self) -> Family {
        self.family
    }

    pub fn prepare(&self, language: Option<&str>) -> Result<()> {
        if self.current.is_some() {
            self.recognizer(language)?;
        }
        Ok(())
    }

    pub fn streaming_session(&self, language: Option<&str>) -> Option<StreamingSession> {
        let recognizer = self.online.as_ref()?.clone();
        let language = language
            .filter(|code| self.model.supports_language(code))
            .unwrap_or("auto");
        let stream = recognizer.create_stream();
        stream.set_option("language", language);
        Some(StreamingSession {
            stream,
            recognizer,
            language: language.to_string(),
            frames: 0,
            start: 0,
            previous: String::new(),
        })
    }

    /// The recognizer for `language`, rebuilding SenseVoice and Whisper
    /// recognizers when the language changes.
    fn recognizer(&self, language: Option<&str>) -> Result<Arc<OfflineRecognizer>> {
        let fixed_language = match self.family {
            Family::SenseVoice => language
                .filter(|l| self.model.supports_language(l))
                .map(str::to_string),
            Family::Whisper => language.map(str::to_string),
            Family::Qwen3Asr | Family::NemoTransducer | Family::NemotronStreaming => None,
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            Family::CohereNano => unreachable!("Cohere uses transcribe.cpp"),
        };
        let mut current = self.current.as_ref().expect("offline recognizer").lock();
        if current.0 == fixed_language {
            return Ok(Arc::clone(&current.1));
        }
        let mut config = self.base.clone();
        let wanted = fixed_language.clone().unwrap_or_default();
        match self.family {
            Family::SenseVoice => {
                config.model_config.sense_voice.language = Some(if wanted.is_empty() {
                    "auto".into()
                } else {
                    wanted
                });
            }
            Family::Whisper => config.model_config.whisper.language = Some(wanted),
            _ => {}
        }
        let recognizer = Arc::new(create(&config, self.model)?);
        *current = (fixed_language, Arc::clone(&recognizer));
        Ok(recognizer)
    }

    /// Decodes one span of 16 kHz mono audio.
    pub fn decode(
        &self,
        samples: &[f32],
        language: Option<&str>,
        hotwords: &[String],
    ) -> Result<Decoded> {
        if samples.is_empty() {
            return Ok(Decoded::default());
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        if let Some(session) = &self.cohere {
            // The model needs at least two feature hops.
            if samples.len() < 320 {
                return Ok(Decoded::default());
            }
            let language = language
                .and_then(|code| code.split(['-', '_']).next())
                .filter(|code| self.model.supports_language(code))
                .map(str::to_owned);
            let result = session.lock().run(
                samples,
                &transcribe_cpp::RunOptions {
                    language,
                    timestamps: transcribe_cpp::TimestampKind::None,
                    ..Default::default()
                },
            )?;
            return Ok(Decoded {
                text: result.text,
                ..Default::default()
            });
        }
        if self.family == Family::NemotronStreaming {
            return self.decode_streaming(samples, language);
        }
        let decoded = self.decode_once(samples, language, hotwords)?;
        if self.family != Family::NemoTransducer {
            return Ok(decoded);
        }
        // Parakeet's greedy TDT search occasionally stops emitting part-way
        // through a span (seen on real spans, fixed by moving the start by a
        // few hundred ms). When the words end well before the audio does,
        // decode again behind a little silence and keep the fuller result.
        let duration = samples.len() as f32 / 16_000.0;
        let last = decoded.timestamps.last().copied().unwrap_or(0.0);
        if duration <= 2.0 || last + 1.5 >= duration {
            return Ok(decoded);
        }
        const LEAD: usize = 4_800;
        let mut padded = vec![0.0f32; LEAD];
        padded.extend_from_slice(samples);
        let mut retry = self.decode_once(&padded, language, hotwords)?;
        if retry.text.trim().chars().count() <= decoded.text.trim().chars().count() {
            return Ok(decoded);
        }
        let lead = LEAD as f32 / 16_000.0;
        for stamp in &mut retry.timestamps {
            *stamp = (*stamp - lead).max(0.0);
        }
        log::debug!(
            "speech: transducer retry recovered {:?} (was {:?})",
            retry.text,
            decoded.text
        );
        Ok(retry)
    }

    fn decode_streaming(&self, samples: &[f32], language: Option<&str>) -> Result<Decoded> {
        let recognizer = self.online.as_ref().expect("streaming recognizer");
        let stream = recognizer.create_stream();
        let language = language
            .filter(|code| self.model.supports_language(code))
            .unwrap_or("auto");
        stream.set_option("language", language);
        stream.accept_waveform(16_000, samples);
        stream.input_finished();
        while recognizer.is_ready(&stream) {
            recognizer.decode(&stream);
        }
        let result = recognizer
            .get_result(&stream)
            .ok_or_else(|| anyhow!("{} returned no result", self.model.display_name))?;
        Ok(Decoded {
            text: result.text,
            tokens: result.tokens,
            timestamps: result.timestamps.unwrap_or_default(),
        })
    }

    fn decode_once(
        &self,
        samples: &[f32],
        language: Option<&str>,
        hotwords: &[String],
    ) -> Result<Decoded> {
        let recognizer = self.recognizer(language)?;
        let stream = recognizer.create_stream();
        if self.family == Family::Qwen3Asr {
            stream.set_option(
                "max_new_tokens",
                &qwen_max_new_tokens(samples.len()).to_string(),
            );
            if let Some(name) = language.and_then(qwen_language_name) {
                stream.set_option("language", name);
            }
            if !hotwords.is_empty() {
                let list = hotwords
                    .iter()
                    .map(|h| c_safe(h).replace(',', " "))
                    .collect::<Vec<_>>()
                    .join(",");
                stream.set_option("hotwords", &list);
            }
        }
        // Spans shorter than 100 ms give the front end too little to read.
        let minimum = 1_600;
        if samples.len() < minimum {
            let mut padded = samples.to_vec();
            padded.resize(minimum, 0.0);
            stream.accept_waveform(16_000, &padded);
        } else {
            stream.accept_waveform(16_000, samples);
        }
        recognizer.decode(&stream);
        let result = stream
            .get_result()
            .ok_or_else(|| anyhow!("{} returned no result", self.model.display_name))?;
        Ok(Decoded {
            text: result.text,
            tokens: result.tokens,
            timestamps: result.timestamps.unwrap_or_default(),
        })
    }
}

/// One recording's decoder state. The stream is dropped before its model.
pub struct StreamingSession {
    stream: OnlineStream,
    recognizer: Arc<OnlineRecognizer>,
    language: String,
    frames: usize,
    start: usize,
    previous: String,
}

#[derive(Clone, Debug)]
pub struct StreamingUpdate {
    pub segment: crate::RawSegment,
    pub is_final: bool,
}

impl StreamingSession {
    /// Feed only new audio. A flush finishes the tail and opens a new stream for resume.
    pub fn accept(&mut self, samples: &[f32], flush: bool) -> Result<Option<StreamingUpdate>> {
        if samples.is_empty() && self.frames == self.start {
            return Ok(None);
        }
        self.frames += samples.len();
        if !samples.is_empty() {
            self.stream.accept_waveform(16_000, samples);
        }
        if flush {
            // Supply decoder look-ahead without adding artificial time to the recording.
            self.stream.accept_waveform(16_000, &[0.0; 8_000]);
            self.stream.input_finished();
        }
        while self.recognizer.is_ready(&self.stream) {
            self.recognizer.decode(&self.stream);
        }
        let text = self
            .recognizer
            .get_result(&self.stream)
            .ok_or_else(|| anyhow!("Streaming recognizer returned no result"))?
            .text;
        let final_result = flush || self.recognizer.is_endpoint(&self.stream);
        let update =
            (!text.trim().is_empty() && (final_result || text != self.previous)).then(|| {
                StreamingUpdate {
                    segment: crate::RawSegment {
                        start: self.start as f64 / 16_000.0,
                        end: self.frames as f64 / 16_000.0,
                        text: text.clone(),
                    },
                    is_final: final_result,
                }
            });
        if final_result {
            if flush {
                self.stream = self.recognizer.create_stream();
                self.stream.set_option("language", &self.language);
            } else {
                self.recognizer.reset(&self.stream);
            }
            self.start = self.frames;
            self.previous.clear();
        } else {
            self.previous = text;
        }
        Ok(update)
    }
}

fn create(config: &OfflineRecognizerConfig, model: &SpeechModel) -> Result<OfflineRecognizer> {
    match OfflineRecognizer::create(config) {
        Some(recognizer) => Ok(recognizer),
        None => bail!(
            "Could not load {}. Download it again in Settings → Models.",
            model.display_name
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    #[ignore = "requires GETNOTIC_COHERE_GGUF and GETNOTIC_COHERE_WAV"]
    fn cohere_nano_transcribes_after_verified_install() -> Result<()> {
        use crate::models;
        let dir = tempfile::tempdir()?;
        let paths = LibraryPaths::new(dir.path());
        let weights = std::env::var_os("GETNOTIC_COHERE_GGUF").expect("Cohere weights path");
        let wav = std::env::var_os("GETNOTIC_COHERE_WAV").expect("English WAV fixture path");
        let model = models::import_local(&paths, &[weights.into()])?;
        assert_eq!(model.id, "cohere-transcribe-2.0-nano");
        assert!(!models::is_installed(&paths, model));
        models::finish_install(&paths, model)?;
        let transcriber = crate::Transcriber::load(&paths, model.id, 4)?;
        transcriber.prepare_live(Some("en"))?;
        assert!(transcriber.streaming_session(Some("en")).is_none());
        let samples = getnotic_audio::read_mono_16k(Path::new(&wav))?;
        let segments = transcriber.transcribe_samples(&samples, Some("en"))?;
        assert!(
            segments
                .iter()
                .any(|segment| segment.text.to_lowercase().contains("country"))
        );
        models::uninstall(&paths, model)?;
        assert!(!models::is_installed(&paths, model));
        Ok(())
    }

    #[test]
    fn qwen_settings() {
        assert_eq!(qwen_language_name("de"), Some("German"));
        assert_eq!(qwen_language_name("sr"), None);
        assert_eq!(qwen_max_new_tokens(16_000), 128);
        assert_eq!(qwen_max_new_tokens(16_000 * 15), 270);
        assert_eq!(qwen_max_new_tokens(16_000 * 60), 768);
    }
}
