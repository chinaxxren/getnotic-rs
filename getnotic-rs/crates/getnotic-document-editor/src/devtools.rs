use std::sync::atomic::AtomicU64;

pub static RENDER_NS: AtomicU64 = AtomicU64::new(0);
pub fn scripted() -> bool {
    false
}
pub fn take_pick() -> Option<Vec<std::path::PathBuf>> {
    None
}
