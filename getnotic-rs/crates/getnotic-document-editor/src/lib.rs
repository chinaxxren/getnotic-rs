#![allow(macro_expanded_macro_exports_accessed_by_absolute_paths)]

//! Quiet.md's editor view and supporting UI, linked to GetNotic's pinned GPUI runtime.

#[macro_export]
macro_rules! localized_format {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::settings::english() { format!($en $(, $arg)*) } else { format!($zh $(, $arg)*) }
    };
}

pub use fdl_core::{docxml, lang, markdown, model, palette, paste, time};

pub mod assets;
pub mod clipboard;
pub mod devtools;
pub mod docinfo;
pub mod editor;
pub mod editor_theme;
pub mod editor_ui;
pub mod feishu_theme;
pub mod highlight;
pub mod import;
pub mod input;
pub mod settings;
pub mod shortcuts;
pub mod theme;
pub mod themes;
pub mod transfer;
pub mod ui;
pub use editor::view::{Editor, EditorEvent};

pub fn bind_keys(cx: &mut gpui_kit::App) {
    input::bind_keys(cx);
    editor::keymap::bind_keys(cx);
    editor::image::bind_keys(cx);
}

pub fn load_fonts(cx: &gpui_kit::App) {
    editor::math::load_fonts(cx);
}

pub mod store {
    pub use fdl_core::store::*;
}

pub mod app {
    use gpui_kit::actions;
    actions!(workspace, [CloseWindow]);
    pub const HEADER_H: f32 = 56.;
    pub const HEADER_ACTIONS_H: f32 = 32.;
}

pub mod native_header {
    pub fn supported() -> bool {
        false
    }
}
