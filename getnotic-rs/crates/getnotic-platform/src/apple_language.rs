//! The Swift bridge owns Apple framework objects; this module owns their Rust channels.
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, unbounded};

type Reply = extern "C" fn(*mut c_void, i32, *const c_char);
type SpeechReply = extern "C" fn(*mut c_void, i32, f64, f64, *const c_char);

unsafe extern "C" {
    fn getnotic_apple_language_available(speech: bool) -> bool;
    fn getnotic_apple_language_asset(
        source: *const c_char,
        target: *const c_char,
        download: bool,
        context: *mut c_void,
        reply: Reply,
    );
    fn getnotic_apple_translator_create(
        source: *const c_char,
        target: *const c_char,
    ) -> *mut c_void;
    fn getnotic_apple_translate(
        handle: *mut c_void,
        text: *const c_char,
        context: *mut c_void,
        reply: Reply,
    );
    fn getnotic_apple_translator_drop(handle: *mut c_void);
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

pub fn available(speech: bool) -> bool {
    unsafe { getnotic_apple_language_available(speech) }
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

type Response = Result<(bool, String)>;

extern "C" fn reply(context: *mut c_void, status: i32, text: *const c_char) {
    // The Swift operation calls this exactly once, even if the receiver timed out.
    let sender = unsafe { Box::from_raw(context.cast::<Sender<Response>>()) };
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
        Ok((status == 1, text))
    });
}

fn request(
    timeout: Duration,
    cancel: Option<&AtomicBool>,
    start: impl FnOnce(*mut c_void),
) -> Response {
    let (send, receive) = bounded::<Response>(1);
    start(Box::into_raw(Box::new(send)).cast());
    let deadline = Instant::now() + timeout;
    loop {
        ensure!(
            !cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)),
            "Apple operation cancelled"
        );
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "Apple language operation timed out");
        match receive.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                bail!("Apple language operation ended unexpectedly")
            }
        }
    }
}

pub fn asset(source: &str, target: Option<&str>, download: bool) -> Result<bool> {
    ensure!(
        available(target.is_none()),
        "Apple language tools are unavailable on this Mac."
    );
    ensure!(
        !matches!(source, "" | "auto"),
        "Select the spoken language for the Apple model."
    );
    let source = CString::new(source)?;
    let target = target.map(CString::new).transpose()?;
    let timeout = Duration::from_secs(if download { 1800 } else { 3 });
    request(timeout, None, |context| unsafe {
        getnotic_apple_language_asset(
            source.as_ptr(),
            target.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            download,
            context,
            reply,
        );
    })
    .map(|(ready, _)| ready)
}

pub struct Translator(NonNull<c_void>);

// The opaque retained object is used by one Rust translation worker at a time.
unsafe impl Send for Translator {}

impl Translator {
    pub fn new(source: &str, target: &str) -> Result<Self> {
        ensure!(
            asset(source, Some(target), false)?,
            "Download the Apple Translation languages in Settings → Models first."
        );
        let source = CString::new(source)?;
        let target = CString::new(target)?;
        NonNull::new(unsafe { getnotic_apple_translator_create(source.as_ptr(), target.as_ptr()) })
            .map(Self)
            .ok_or_else(|| anyhow!("Apple Translation is unavailable"))
    }

    pub fn translate(&mut self, text: &str, cancel: &AtomicBool) -> Result<String> {
        let text = CString::new(text)?;
        let (_, result) = request(Duration::from_secs(60), Some(cancel), |context| unsafe {
            getnotic_apple_translate(self.0.as_ptr(), text.as_ptr(), context, reply);
        })?;
        ensure!(
            !result.trim().is_empty(),
            "Apple Translation returned no text"
        );
        Ok(result)
    }
}

impl Drop for Translator {
    fn drop(&mut self) {
        unsafe { getnotic_apple_translator_drop(self.0.as_ptr()) }
    }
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
