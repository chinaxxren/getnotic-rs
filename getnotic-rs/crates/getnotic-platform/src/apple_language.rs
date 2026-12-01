//! The Swift bridge owns Apple framework objects; this module owns their Rust channels.
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};

type Reply = extern "C" fn(*mut c_void, i32, *const c_char);
type SpeechReply = extern "C" fn(*mut c_void, i32, f64, f64, *const c_char);

unsafe extern "C" {
    fn getnotic_apple_speech_available() -> bool;
    fn getnotic_apple_speech_asset(
        language: *const c_char,
        download: bool,
        context: *mut c_void,
        reply: Reply,
    );
    fn getnotic_apple_speech_create(
        language: *const c_char,
        terms: *const c_char,
        context: *mut c_void,
        reply: SpeechReply,
    ) -> *mut c_void;
    fn getnotic_apple_speech_feed(handle: *mut c_void, samples: *const f32, count: isize) -> bool;
    fn getnotic_apple_speech_finish(handle: *mut c_void);
    fn getnotic_apple_speech_drop(handle: *mut c_void);
}

pub fn available() -> bool {
    unsafe { getnotic_apple_speech_available() }
}

fn copy_string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // Swift lends a NUL-terminated string for the duration of the callback.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

extern "C" fn reply(context: *mut c_void, status: i32, text: *const c_char) {
    // The Swift operation calls this exactly once, even if the receiver timed out.
    let sender = unsafe { Box::from_raw(context.cast::<Sender<Result<bool>>>()) };
    let text = copy_string(text);
    let _ = sender.send(if status < 0 {
        Err(anyhow!(
            "{}",
            if text.is_empty() {
                "Apple language tools require macOS 26 or later."
            } else {
                &text
            }
        ))
    } else {
        Ok(status == 1)
    });
}

pub fn asset(language: &str, download: bool) -> Result<bool> {
    ensure!(available(), "Apple Speech is unavailable on this Mac.");
    ensure!(
        !matches!(language, "" | "auto"),
        "Select the spoken language for the Apple model."
    );
    let language = CString::new(language)?;
    let timeout = Duration::from_secs(if download { 1800 } else { 3 });
    let (send, receive) = bounded::<Result<bool>>(1);
    let context = Box::into_raw(Box::new(send)).cast();
    unsafe { getnotic_apple_speech_asset(language.as_ptr(), download, context, reply) };
    receive
        .recv_timeout(timeout)
        .map_err(|_| anyhow!("Apple Speech language asset request timed out"))?
}

pub struct SpeechUpdate {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub is_final: bool,
}

type SpeechEvent = Result<Option<SpeechUpdate>>;

extern "C" fn speech_reply(
    context: *mut c_void,
    status: i32,
    start: f64,
    end: f64,
    text: *const c_char,
) {
    let sender = context.cast::<Sender<SpeechEvent>>();
    let text = copy_string(text);
    if status == 0 || status == 1 {
        // A single Swift result consumer calls this; the terminal callback frees it.
        let _ = unsafe { &*sender }.send(Ok(Some(SpeechUpdate {
            start,
            end,
            text,
            is_final: status == 1,
        })));
    } else {
        let sender = unsafe { Box::from_raw(sender) };
        let _ = sender.send(if status == 2 {
            Ok(None)
        } else {
            Err(anyhow!("{text}"))
        });
    }
}

pub struct SpeechStream {
    inner: NonNull<c_void>,
    events: Receiver<SpeechEvent>,
}

impl SpeechStream {
    pub fn new(language: &str, terms: &str) -> Result<Self> {
        let language = CString::new(language)?;
        let terms = CString::new(terms.replace('\0', ""))?;
        let (send, events) = unbounded::<SpeechEvent>();
        let context = Box::into_raw(Box::new(send));
        let inner = unsafe {
            getnotic_apple_speech_create(
                language.as_ptr(),
                terms.as_ptr(),
                context.cast(),
                speech_reply,
            )
        };
        if let Some(inner) = NonNull::new(inner) {
            Ok(Self { inner, events })
        } else {
            drop(unsafe { Box::from_raw(context) });
            bail!("Apple Speech is unavailable on this Mac.")
        }
    }

    pub fn feed(&self, samples: &[f32]) -> Result<()> {
        ensure!(
            unsafe {
                getnotic_apple_speech_feed(
                    self.inner.as_ptr(),
                    samples.as_ptr(),
                    samples.len() as isize,
                )
            },
            "Apple Speech could not accept more audio."
        );
        Ok(())
    }

    pub fn poll(&self) -> Result<Vec<SpeechUpdate>> {
        self.events
            .try_iter()
            .map(|event| {
                event?.ok_or_else(|| anyhow!("Apple Speech stopped before recording ended"))
            })
            .collect()
    }

    pub fn finish(&self, cancel: &AtomicBool) -> Result<Vec<SpeechUpdate>> {
        unsafe { getnotic_apple_speech_finish(self.inner.as_ptr()) };
        let mut updates = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cancel.load(Ordering::Relaxed) && Instant::now() < deadline {
            match self.events.recv_timeout(Duration::from_millis(20)) {
                Ok(Ok(Some(update))) => updates.push(update),
                Ok(Ok(None)) => return Ok(updates),
                Ok(Err(err)) => return Err(err),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => bail!("Apple Speech ended unexpectedly"),
            }
        }
        bail!("Apple Speech could not finish the recording.");
    }
}

impl Drop for SpeechStream {
    fn drop(&mut self) {
        unsafe { getnotic_apple_speech_drop(self.inner.as_ptr()) }
    }
}
