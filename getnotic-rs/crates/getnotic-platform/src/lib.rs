//! Operating-system integration for GetNotic on Linux and Windows: activity
//! sampling, privacy rules, single instance and IPC, global shortcuts, text
//! insertion, the tray,
//! notifications, launch at login, screen
//! context capture and opening files.
//!
//! Everything compiles on both systems and degrades with an explanation where
//! a desktop cannot provide something (for example GNOME on Wayland without a
//! window-information extension).

pub mod activity;
pub mod autostart;
pub mod insert;
pub mod instance;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub(crate) mod macos_bridge;
pub mod network;
pub mod notify;
pub mod opener;
pub mod privacy;
pub mod screen;
pub mod session;
pub mod shortcuts;
pub mod tray;

#[cfg(target_os = "linux")]
mod process;
#[cfg(windows)]
mod win32_loop;

/// Application id shared with the GPUI app (`cx.set_app_identity`, Wayland
/// `app_id`). Portals and Windows notifications use it.
pub const APP_ID: &str = "com.getnotic.desktopapp";

pub use activity::{ActivitySource, activity_source};
pub use autostart::{launch_at_login_enabled, set_launch_at_login};
pub use insert::{InsertMethod, InsertOutcome, copy_to_clipboard, insert_text};
#[cfg(target_os = "macos")]
pub fn macos_screen_recording_granted() -> bool {
    macos_bridge::screen_recording_granted()
}

/// Shows or hides the native recording status panel.
#[cfg(target_os = "macos")]
pub fn set_recording_panel_visible(visible: bool) {
    macos_bridge::recording_panel(visible);
}

#[cfg(not(target_os = "macos"))]
pub fn set_recording_panel_visible(_visible: bool) {}

#[cfg(target_os = "macos")]
pub fn toggle_recording_panel() {
    macos_bridge::toggle_recording_panel();
}

#[cfg(not(target_os = "macos"))]
pub fn toggle_recording_panel() {}
pub use instance::{
    InstanceError, InstanceGuard, IpcCommand, IpcError, IpcServer, acquire_instance, listen, send,
};
pub use notify::{NotificationHandle, notify, notify_with_timeout};
pub use opener::{open_path, open_url, reveal_in_file_manager};
pub use privacy::{PRIVATE_APP, SampleDisposition, disposition, redact};
pub use session::{Desktop, desktop};
pub use shortcuts::{
    GlobalShortcuts, Key, Shortcut, ShortcutError, ShortcutEvent, ShortcutParseError,
    ShortcutProblem,
};
pub use tray::{Tray, TrayEvent, TrayItem, TrayMenuState, TrayUpdate, TrayUpdateAction};
