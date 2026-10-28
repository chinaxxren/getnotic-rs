use super::{InterceptedKey, KeyHandler};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

static HANDLER: OnceLock<Arc<dyn Fn(InterceptedKey) + Send + Sync>> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

extern "C" fn callback(key: u16) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let Some(key) = (match key {
        48 => Some(InterceptedKey::Tab),
        53 => Some(InterceptedKey::Escape),
        _ => None,
    }) else {
        return false;
    };
    if let Some(handler) = HANDLER.get() {
        handler(key);
        return true;
    }
    false
}

pub(crate) struct Hook;
impl Hook {
    pub(crate) fn start(handler: KeyHandler) -> anyhow::Result<Self> {
        if !crate::macos_bridge::input_monitoring_granted() {
            anyhow::bail!("macOS Input Monitoring permission is required")
        }
        let _ = HANDLER.set(handler);
        if !crate::macos_bridge::key_tap_start(Some(callback)) {
            anyhow::bail!("could not start macOS keyboard event tap")
        }
        Ok(Self)
    }
    pub(crate) fn set_active(&self, active: bool) {
        ACTIVE.store(active, Ordering::Release);
    }
    pub(crate) fn pass_through(&self, key: InterceptedKey) {
        crate::macos_bridge::post_key(match key {
            InterceptedKey::Tab => 48,
            InterceptedKey::Escape => 53,
        });
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::Release);
        crate::macos_bridge::key_tap_stop();
    }
}
