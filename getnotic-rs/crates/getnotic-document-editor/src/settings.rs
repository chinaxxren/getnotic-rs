use std::sync::atomic::{AtomicBool, Ordering};

static FEISHU: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Default)]
pub struct Preferences {
    pub remote_images: bool,
}

pub fn english() -> bool {
    getnotic_i18n::current().code == "en"
}
pub fn feishu() -> bool {
    FEISHU.load(Ordering::Relaxed)
}
pub fn set_base(feishu: bool) {
    FEISHU.store(feishu, Ordering::Relaxed);
}
pub fn prefs() -> Preferences {
    Preferences {
        remote_images: false,
    }
}
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if english() { en } else { zh }
}

include!("localization.rs");
