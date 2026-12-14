use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use base64::Engine as _;
use getnotic_ai::{
    catalog::ModelEntry,
    download::{self, DownloadSpec},
    runtime::{self, Role},
};
use getnotic_core::LibraryPaths;
use getnotic_speech::{RawSegment, StreamingUpdate};
use serde_json::json;

pub const MODEL: &str = "Confucius4-R2T2";
pub const ID: &str = "confucius4-r2t2-llama-cpp";
// The model card distinguishes its optimized Chinese/English pair from cross-lingual support.
pub const SUPPORTED_LANGUAGES: &[&str] = &[
    "zh", "en", "fr", "de", "it", "ja", "ko", "pt", "ru", "es", "ar",
];
pub const OPTIMIZED_LANGUAGES: &[&str] = &["zh", "en"];
const REPO: &str = "netease-youdao/Confucius4-R2T2-GGUF";
const REV: &str = "86ff0251cb9f456b63aeef5f80137f104e22869a";
const MODEL_FILE: &str = "Confucius4-R2T2-Q4_K_M.gguf";
const MODEL_SIZE: u64 = 1_107_404_736;
const MODEL_SHA256: &str = "fa3cb46c8c3a66a58812b9098ba6e96a0266d4e8c9b3cf5ba34432fd2f9f6466";
const MMPROJ_FILE: &str = "mmproj-Confucius4-R2T2-Q8_0.gguf";
const MMPROJ_SIZE: u64 = 348_336_544;
const MMPROJ_SHA256: &str = "8dc2c67e6a0484114928142d098db7ad94ae9f34c78948ef9d37a9678418cb65";
const UPDATE_SAMPLES: usize = 16_000;
const MAX_AUDIO_SAMPLES: usize = 10 * 16_000;
const CHAT_TEMPLATE: &str = "{% for m in messages %}{{ '<|im_start|>' + m.role + '\n' }}{% if m.content is string %}{{ m.content }}{% else %}{% for c in m.content %}{% if c.type == 'text' %}{{ c.text }}{% elif c.type == 'input_audio' %}<|audio_start|><|audio_pad|><|audio_end|>{% endif %}{% endfor %}{% endif %}{% if m.role != 'assistant' %}<|im_end|>\n{% endif %}{% endfor %}{% if add_generation_prompt %}{{ '<|im_start|>assistant\n' }}{% endif %}";

static MODEL_ENTRY: ModelEntry = ModelEntry {
    id: ID,
    display_name: MODEL,
    repo: REPO,
    revision: REV,
    file: "confucius4-r2t2-llama-cpp/Confucius4-R2T2-Q4_K_M.gguf",
    quant: "Q4_K_M",
    size_bytes: MODEL_SIZE,
    sha256: MODEL_SHA256,
    blurb: "Local real-time speech recognition with llama.cpp.",
    kind: getnotic_ai::ModelKind::Text,
    think: false,
    license: Some("Apache-2.0"),
    request_overrides: &[],
    no_reasoning_control: true,
};

pub(crate) fn path(paths: &LibraryPaths) -> PathBuf {
    paths.models_dir().join(ID)
}

fn model_path(paths: &LibraryPaths) -> PathBuf {
    getnotic_ai::catalog::model_path(paths, &MODEL_ENTRY)
}

fn mmproj_path(paths: &LibraryPaths) -> PathBuf {
    model_path(paths).parent().unwrap().join(MMPROJ_FILE)
}

pub fn available() -> bool {
    !runtime::assets().is_empty()
}

pub fn size_bytes() -> u64 {
    MODEL_SIZE + MMPROJ_SIZE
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
        .context("R2T2 model has no parent folder")?;
    std::fs::create_dir_all(root)?;
    let files = [
        DownloadSpec {
            url: format!("https://huggingface.co/{REPO}/resolve/{REV}/{MODEL_FILE}"),
            sha256: MODEL_SHA256.into(),
            size: MODEL_SIZE,
            dest: model_path(paths),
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

pub(crate) struct Session {
    lease: runtime::Lease,
    agent: ureq::Agent,
    language: String,
    last_decode: usize,
    frames: usize,
    start: usize,
    audio: Vec<f32>,
    previous: String,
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
            "Download Confucius4-R2T2 in Settings → Models"
        );
        anyhow::ensure!(
            !cancel.load(std::sync::atomic::Ordering::Relaxed),
            "R2T2 setup cancelled"
        );
        let lease = runtime.lease(Role::R2t2, &MODEL_ENTRY)?;
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .http_status_as_error(false)
                .timeout_connect(Some(Duration::from_secs(3)))
                .timeout_global(Some(Duration::from_secs(180)))
                .build(),
        );
        let language = match language.and_then(|v| v.split('-').next()) {
            Some("zh") => "Chinese",
            Some("en") => "English",
            _ => "",
        }
        .to_string();
        Ok(Self {
            lease,
            agent,
            language,
            last_decode: 0,
            frames: 0,
            start: 0,
            audio: Vec::new(),
            previous: String::new(),
        })
    }

    fn wav_base64(samples: &[f32]) -> String {
        let mut wav = Vec::with_capacity(44 + samples.len() * 2);
        let data_len = (samples.len() * 2) as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            wav.extend_from_slice(&pcm.to_le_bytes());
        }
        base64::engine::general_purpose::STANDARD.encode(wav)
    }

    fn recognize(&mut self, cancel: &AtomicBool) -> Result<String> {
        anyhow::ensure!(
            !cancel.load(std::sync::atomic::Ordering::Relaxed),
            "R2T2 cancelled"
        );
        // Re-decode the current utterance so an early spelling can be revised in full.
        let prompt = if self.language.is_empty() {
            String::new()
        } else {
            format!("language {}<asr_text>", self.language)
        };
        let content = vec![
            json!({"type":"input_audio", "input_audio":{"data":Self::wav_base64(&self.audio), "format":"wav"}}),
            json!({"type":"text", "text":"Transcribe the audio."}),
        ];
        let mut messages = vec![json!({"role":"user", "content":content})];
        if !prompt.is_empty() {
            messages.push(json!({"role":"assistant", "content":prompt}));
        }
        let response = self
            .agent
            .post(&format!("{}/chat/completions", self.lease.base_url()))
            .header("Authorization", format!("Bearer {}", self.lease.token()))
            .send_json(json!({"messages":messages,"chat_template":CHAT_TEMPLATE,"temperature":0.0,"max_tokens":4096}))
            .map_err(|e| anyhow!("R2T2 llama.cpp request failed: {e}"))?;
        anyhow::ensure!(
            response.status().is_success(),
            "R2T2 llama.cpp returned HTTP {}",
            response.status()
        );
        let body: serde_json::Value = response.into_body().read_json()?;
        let full = body
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow!("R2T2 llama.cpp returned no transcription text"))?;
        let output = full
            .split_once("<asr_text>")
            .map_or(full, |(_, text)| text)
            .split(['|', '#'])
            .next()
            .unwrap_or("")
            .replace('�', "")
            .trim()
            .to_string();
        Ok(output)
    }

    pub(crate) fn accept(
        &mut self,
        samples: &[f32],
        flush: bool,
        cancel: &AtomicBool,
    ) -> Result<Option<StreamingUpdate>> {
        self.frames += samples.len();
        self.audio.extend_from_slice(samples);
        if self.audio.is_empty() {
            return Ok(None);
        }
        let tail = &self.audio[self.audio.len().saturating_sub(4800)..];
        let quiet = self.audio.len() >= 3 * 16_000
            && tail.iter().map(|x| x * x).sum::<f32>() < 0.000025 * tail.len() as f32;
        let finalized = flush || quiet || self.audio.len() >= MAX_AUDIO_SAMPLES;
        if !finalized && self.frames - self.last_decode < UPDATE_SAMPLES {
            return Ok(None);
        }
        let mut text = if self.frames == self.last_decode {
            self.previous.clone()
        } else {
            self.recognize(cancel)?
        };
        // A silent tail can return no text after an earlier nonempty hypothesis.
        if text.is_empty() {
            text.clone_from(&self.previous);
        }
        self.last_decode = self.frames;
        let changed = text != self.previous;
        let start = self.start;
        if finalized {
            self.start = self.frames;
            self.audio.clear();
            self.previous.clear();
        } else {
            self.previous.clone_from(&text);
        }
        Ok(
            (!text.trim().is_empty() && (changed || finalized)).then_some(StreamingUpdate {
                segment: RawSegment {
                    start: start as f64 / 16_000.0,
                    end: self.frames as f64 / 16_000.0,
                    text,
                },
                is_final: finalized,
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires installed R2T2 and GETNOTIC_R2T2_WAV"]
    fn replay_local_english_timing_and_case() {
        let paths = LibraryPaths::new(std::env::var("GETNOTIC_R2T2_ROOT").unwrap());
        let runtime = runtime::RuntimeManager::new(paths.clone(), &Default::default());
        let cancel = AtomicBool::new(false);
        let mut session = Session::start(&paths, &runtime, Some("en"), &cancel).unwrap();
        let samples = getnotic_audio::read_mono_16k(std::path::Path::new(
            &std::env::var("GETNOTIC_R2T2_WAV").unwrap(),
        ))
        .unwrap();
        let mut finals = Vec::new();
        let mut first = true;
        for frame in samples
            .chunks(getnotic_audio::REALTIME_CHUNK_FRAMES)
            .chain(std::iter::once(&[][..]))
        {
            let started = std::time::Instant::now();
            if let Some(update) = session.accept(frame, frame.is_empty(), &cancel).unwrap() {
                if first {
                    eprintln!(
                        "first subtitle: {:.2}s of audio, decode {:.2}s",
                        update.segment.end,
                        started.elapsed().as_secs_f64()
                    );
                    first = false;
                }
                if update.is_final {
                    finals.push(update.segment);
                }
            }
        }
        let mixed_case = finals
            .iter()
            .flat_map(|s| s.text.split_whitespace())
            .filter(|w| {
                w.as_bytes()
                    .windows(2)
                    .any(|p| p[0].is_ascii_lowercase() && p[1].is_ascii_uppercase())
            })
            .count();
        eprintln!(
            "final segments={} internal case transitions in words={} ranges={:?}",
            finals.len(),
            mixed_case,
            finals.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>()
        );
        assert!(finals.len() > 1);
        assert!(finals.iter().all(|s| s.start < s.end));
        assert!(mixed_case < 5, "English news fixture");
    }

    #[test]
    fn audio_payload_is_mono_16khz_pcm16_wav() {
        let encoded = Session::wav_base64(&[0.0, 1.0, -1.0]);
        let wav = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 6);
        assert_eq!(
            i16::from_le_bytes(wav[46..48].try_into().unwrap()),
            i16::MAX
        );
        assert_eq!(
            i16::from_le_bytes(wav[48..50].try_into().unwrap()),
            -i16::MAX
        );
    }

    #[test]
    fn model_pair_download_size_and_paths_are_stable() {
        assert_eq!(size_bytes(), 1_455_741_280);
        assert!(MODEL_ENTRY.file.starts_with(ID));
        assert_eq!(MODEL_SHA256.len(), 64);
        assert_eq!(MMPROJ_SHA256.len(), 64);
    }
}
