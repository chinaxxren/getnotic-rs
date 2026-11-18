//! Operating-system integration for GetNotic: single instance and IPC, global
//! shortcuts, text insertion, the tray, notifications, launch at login and
//! opening files.
//!
//! Everything compiles on both systems and degrades with an explanation where
//! a desktop cannot provide something (for example GNOME on Wayland without a
//! window-information extension).

#[cfg(target_os = "macos")]
pub mod apple_language;
pub mod autostart;
pub mod browser_profile;
pub mod insert;
pub mod instance;
#[cfg(target_os = "macos")]
#[allow(dead_code)]
pub(crate) mod macos_bridge;
pub mod network;
pub mod notify;
pub mod opener;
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

pub use autostart::{launch_at_login_enabled, set_launch_at_login};
pub use insert::{InsertMethod, InsertOutcome, copy_to_clipboard, insert_text};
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
pub use session::{Desktop, desktop};
pub use shortcuts::{
    GlobalShortcuts, Key, Shortcut, ShortcutError, ShortcutEvent, ShortcutParseError,
    ShortcutProblem,
};
pub use tray::{Tray, TrayEvent, TrayItem, TrayMenuState, TrayUpdate, TrayUpdateAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionStatus {
    NotDetermined,
    Granted,
    Denied,
}

#[cfg(target_os = "macos")]
pub fn microphone_permission_status() -> PermissionStatus {
    match macos_bridge::microphone_access_state() {
        0 => PermissionStatus::NotDetermined,
        1 => PermissionStatus::Granted,
        _ => PermissionStatus::Denied,
    }
}

#[cfg(target_os = "macos")]
pub fn request_microphone_permission() {
    macos_bridge::request_microphone_access();
}

#[cfg(target_os = "macos")]
pub fn request_system_audio_permission() -> bool {
    macos_bridge::request_screen_capture_access()
}

#[cfg(target_os = "macos")]
pub fn system_audio_permission_granted() -> bool {
    macos_bridge::system_audio_access_granted()
}
