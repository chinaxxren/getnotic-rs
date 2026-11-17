//! Separate live and background transcription models,
//! released after two idle minutes like the macOS speech engines.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use parking_lot::Mutex;

use getnotic_speech::Transcriber;

use crate::Shared;

const IDLE_UNLOAD: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct SpeechCache {
    loaded: Mutex<Option<Loaded>>,
    live_loaded: Mutex<Option<Loaded>>,
}

struct Loaded {
    model_id: String,
    transcriber: Arc<Mutex<Transcriber>>,
    last_used: Instant,
}

impl SpeechCache {
    /// Runs `f` with the transcriber for `model_id`, loading it first if needed.
    pub fn with<T>(
        &self,
        shared: &Shared,
        model_id: &str,
        f: impl FnOnce(&Transcriber) -> Result<T>,
    ) -> Result<T> {
        let lease = self.lease(shared, model_id)?;
        let result = f(&lease.lock());
        if let Some(entry) = self.loaded.lock().as_mut() {
            entry.last_used = Instant::now();
        }
        result
    }

    /// A live recording must not wait for a whole background meeting to finish.
    pub(crate) fn lease_live(
        &self,
        paths: &getnotic_core::LibraryPaths,
        model_id: &str,
    ) -> Result<Arc<Mutex<Transcriber>>> {
        Self::load(&self.live_loaded, paths, model_id, 8)
    }

    fn lease(&self, shared: &Shared, model_id: &str) -> Result<Arc<Mutex<Transcriber>>> {
        Self::load(&self.loaded, shared.library.paths(), model_id, 4)
    }

    fn load(
        slot: &Mutex<Option<Loaded>>,
        paths: &getnotic_core::LibraryPaths,
        model_id: &str,
        thread_limit: usize,
    ) -> Result<Arc<Mutex<Transcriber>>> {
        let mut loaded = slot.lock();
        if loaded.as_ref().is_none_or(|l| l.model_id != model_id) {
            *loaded = None;
            let threads = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, thread_limit))
                .unwrap_or(thread_limit);
            let transcriber = Transcriber::load(paths, model_id, threads)?;
            *loaded = Some(Loaded {
                model_id: model_id.to_string(),
                transcriber: Arc::new(Mutex::new(transcriber)),
                last_used: Instant::now(),
            });
        }
        let entry = loaded.as_mut().expect("loaded above");
        entry.last_used = Instant::now();
        Ok(entry.transcriber.clone())
    }

    /// Frees the model when it has not been used for a while.
    pub fn release_if_idle(&self) {
        for slot in [&self.loaded, &self.live_loaded] {
            if let Some(mut loaded) = slot.try_lock()
                && loaded.as_ref().is_some_and(|l| {
                    Arc::strong_count(&l.transcriber) == 1 && l.last_used.elapsed() > IDLE_UNLOAD
                })
            {
                *loaded = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an installed qwen3-asr-0.6b model; set GETNOTIC_E2E_ROOT"]
    fn live_model_is_available_while_background_model_is_locked() {
        let root = std::env::var_os("GETNOTIC_E2E_ROOT").expect("GETNOTIC_E2E_ROOT");
        let paths = getnotic_core::LibraryPaths::new(root);
        let cache = SpeechCache::default();
        let background = SpeechCache::load(&cache.loaded, &paths, "qwen3-asr-0.6b", 4).unwrap();
        let busy = background.lock();
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let cache_ref = &cache;
            let paths_ref = &paths;
            scope.spawn(move || {
                let live = cache_ref.lease_live(paths_ref, "qwen3-asr-0.6b");
                tx.send(live).unwrap();
            });
            let live = rx.recv_timeout(Duration::from_secs(15));
            drop(busy);
            let live = live
                .expect("live model must not wait for background transcription")
                .unwrap();
            assert!(!Arc::ptr_eq(&background, &live));
            assert!(live.try_lock().is_some());
            assert!(Arc::ptr_eq(
                &live,
                &cache.lease_live(&paths, "qwen3-asr-0.6b").unwrap(),
            ));
        });
    }
}

/// Starts the idle-release timer.
pub fn start_idle_release(cache: Arc<SpeechCache>, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        while !shared.is_shutting_down() {
            std::thread::sleep(Duration::from_secs(30));
            cache.release_if_idle();
        }
    });
}
