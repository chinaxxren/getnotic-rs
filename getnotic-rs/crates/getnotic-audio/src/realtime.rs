//! Fixed-size PCM chunks for real-time transcription transports.

use std::collections::VecDeque;

pub const REALTIME_SAMPLE_RATE: u32 = 16_000;
pub const REALTIME_CHUNK_MS: usize = 120;
pub const REALTIME_CHUNK_FRAMES: usize = (REALTIME_SAMPLE_RATE as usize * REALTIME_CHUNK_MS) / 1000;

/// Converts resampled mono f32 audio into bounded 120ms little-endian PCM.
#[derive(Debug)]
pub struct PcmChunker {
    samples: VecDeque<f32>,
}

impl Default for PcmChunker {
    fn default() -> Self {
        Self::new()
    }
}

impl PcmChunker {
    pub fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(REALTIME_CHUNK_FRAMES * 2),
        }
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<u8>> {
        self.samples
            .extend(samples.iter().copied().filter(|s| s.is_finite()));
        let mut chunks = Vec::new();
        while self.samples.len() >= REALTIME_CHUNK_FRAMES {
            let mut bytes = Vec::with_capacity(REALTIME_CHUNK_FRAMES * 2);
            for _ in 0..REALTIME_CHUNK_FRAMES {
                let sample = self.samples.pop_front().unwrap().clamp(-1.0, 1.0);
                bytes.extend_from_slice(&((sample * i16::MAX as f32) as i16).to_le_bytes());
            }
            chunks.push(bytes);
        }
        chunks
    }

    pub fn finish(&mut self) -> Option<Vec<u8>> {
        if self.samples.is_empty() {
            return None;
        }
        let mut bytes = Vec::with_capacity(self.samples.len() * 2);
        while let Some(sample) = self.samples.pop_front() {
            bytes.extend_from_slice(
                &((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).to_le_bytes(),
            );
        }
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_exact_120ms_chunks_and_keeps_tail() {
        let mut chunker = PcmChunker::new();
        let samples = vec![0.25; REALTIME_CHUNK_FRAMES + 10];
        let chunks = chunker.push(&samples);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].len(), REALTIME_CHUNK_FRAMES * 2);
        assert_eq!(chunker.finish().unwrap().len(), 20);
    }
}
