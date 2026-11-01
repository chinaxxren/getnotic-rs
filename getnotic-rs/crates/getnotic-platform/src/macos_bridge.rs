#[link(name = "GetNoticMacBridge", kind = "static")]
unsafe extern "C" {
    fn getnotic_macos_accessibility_granted() -> bool;
    fn getnotic_macos_request_accessibility() -> bool;
    fn getnotic_macos_frontmost_bundle_id() -> *mut std::ffi::c_char;
    fn getnotic_macos_frontmost_name() -> *mut std::ffi::c_char;
    fn getnotic_macos_accessibility_snapshot() -> *mut std::ffi::c_char;
    fn getnotic_macos_ax_set_focused_value(text: *const std::ffi::c_char) -> bool;
    fn getnotic_macos_input_monitoring_granted() -> bool;
    fn getnotic_macos_request_input_monitoring() -> bool;
    fn getnotic_macos_ax_selection_json() -> *mut std::ffi::c_char;
    fn getnotic_macos_ax_set_selection(location: i64, length: i64) -> bool;
    fn getnotic_macos_ax_bounds_for_range(location: i64, length: i64) -> *mut std::ffi::c_char;
    fn getnotic_macos_key_tap_start(callback: Option<extern "C" fn(u16) -> bool>) -> bool;
    fn getnotic_macos_key_tap_stop();
    fn getnotic_macos_post_key(key: u16);
    fn getnotic_macos_focused_window_id() -> u32;
    fn getnotic_macos_screen_recording_granted() -> bool;
    fn getnotic_macos_request_screen_recording() -> bool;
    fn getnotic_macos_capture_window_png(
        window_id: u32,
        bytes: *mut *mut u8,
        length: *mut usize,
    ) -> bool;
    fn getnotic_macos_free_bytes(bytes: *mut u8);
    fn getnotic_macos_audio_ring_create() -> *mut std::ffi::c_void;
    fn getnotic_macos_audio_ring_destroy(handle: *mut std::ffi::c_void);
    fn getnotic_macos_audio_ring_push(
        handle: *mut std::ffi::c_void,
        samples: *const f32,
        count: usize,
    );
    fn getnotic_macos_audio_ring_read(
        handle: *mut std::ffi::c_void,
        output: *mut f32,
        capacity: usize,
    ) -> usize;
    fn getnotic_macos_menu_bar_start() -> bool;
    fn getnotic_macos_menu_bar_stop();
    fn getnotic_macos_menu_bar_recording(recording: bool);
    fn getnotic_macos_network_status() -> i32;
    fn getnotic_macos_menu_bar_set_items(json: *const std::ffi::c_char);
    fn getnotic_macos_menu_bar_set_callback(
        callback: Option<extern "C" fn(*const std::ffi::c_char)>,
    );
    fn getnotic_macos_calendar_access() -> i32;
    fn getnotic_macos_request_calendar_access();
    fn getnotic_macos_calendar_events_json() -> *mut std::ffi::c_char;
    fn getnotic_macos_free_string(value: *mut std::ffi::c_char);
}

pub(crate) fn accessibility_granted() -> bool {
    unsafe { getnotic_macos_accessibility_granted() }
}

pub(crate) fn request_accessibility() -> bool {
    unsafe { getnotic_macos_request_accessibility() }
}

pub(crate) fn frontmost() -> (Option<String>, Option<String>) {
    unsafe {
        (
            take_string(getnotic_macos_frontmost_name()),
            take_string(getnotic_macos_frontmost_bundle_id()),
        )
    }
}

pub(crate) fn accessibility_snapshot() -> Option<String> {
    unsafe { take_string(getnotic_macos_accessibility_snapshot()) }
}

pub(crate) fn ax_set_focused_value(text: &str) -> bool {
    let Ok(text) = std::ffi::CString::new(text) else {
        return false;
    };
    unsafe { getnotic_macos_ax_set_focused_value(text.as_ptr()) }
}

pub(crate) fn input_monitoring_granted() -> bool {
    unsafe { getnotic_macos_input_monitoring_granted() }
}
pub(crate) fn request_input_monitoring() -> bool {
    unsafe { getnotic_macos_request_input_monitoring() }
}
pub(crate) fn ax_selection_json() -> Option<String> {
    unsafe { take_string(getnotic_macos_ax_selection_json()) }
}

pub(crate) fn ax_set_selection(location: i64, length: i64) -> bool {
    unsafe { getnotic_macos_ax_set_selection(location, length) }
}

pub(crate) fn ax_bounds_for_range(location: i64, length: i64) -> Option<String> {
    unsafe { take_string(getnotic_macos_ax_bounds_for_range(location, length)) }
}
pub(crate) fn key_tap_start(callback: Option<extern "C" fn(u16) -> bool>) -> bool {
    unsafe { getnotic_macos_key_tap_start(callback) }
}
pub(crate) fn key_tap_stop() {
    unsafe { getnotic_macos_key_tap_stop() }
}

pub(crate) fn post_key(key: u16) {
    unsafe { getnotic_macos_post_key(key) }
}

pub(crate) fn focused_window_id() -> u32 {
    unsafe { getnotic_macos_focused_window_id() }
}

pub(crate) fn screen_recording_granted() -> bool {
    unsafe { getnotic_macos_screen_recording_granted() }
}

pub(crate) fn request_screen_recording() -> bool {
    unsafe { getnotic_macos_request_screen_recording() }
}

pub(crate) fn menu_bar_start() -> bool {
    unsafe { getnotic_macos_menu_bar_start() }
}

pub(crate) fn menu_bar_stop() {
    unsafe { getnotic_macos_menu_bar_stop() }
}

pub(crate) fn menu_bar_recording(recording: bool) {
    unsafe { getnotic_macos_menu_bar_recording(recording) }
}

pub(crate) fn menu_bar_set_items(json: &str) {
    if let Ok(value) = std::ffi::CString::new(json) {
        unsafe { getnotic_macos_menu_bar_set_items(value.as_ptr()) };
    }
}

pub(crate) fn menu_bar_set_callback(callback: Option<extern "C" fn(*const std::ffi::c_char)>) {
    unsafe { getnotic_macos_menu_bar_set_callback(callback) }
}

pub(crate) fn calendar_access() -> i32 {
    unsafe { getnotic_macos_calendar_access() }
}

pub(crate) fn request_calendar_access() {
    unsafe { getnotic_macos_request_calendar_access() }
}

pub(crate) fn calendar_events_json() -> Option<String> {
    unsafe { take_string(getnotic_macos_calendar_events_json()) }
}

pub(crate) fn capture_window_png(window_id: u32) -> Option<Vec<u8>> {
    let mut bytes = std::ptr::null_mut();
    let mut length = 0usize;
    let ok = unsafe { getnotic_macos_capture_window_png(window_id, &mut bytes, &mut length) };
    if !ok || bytes.is_null() {
        return None;
    }
    let result = unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec();
    unsafe { getnotic_macos_free_bytes(bytes) };
    Some(result)
}

pub(crate) struct AudioRing(*mut std::ffi::c_void);

impl AudioRing {
    pub(crate) fn new() -> Self {
        Self(unsafe { getnotic_macos_audio_ring_create() })
    }

    pub(crate) fn push(&self, samples: &[f32]) {
        if !samples.is_empty() {
            unsafe { getnotic_macos_audio_ring_push(self.0, samples.as_ptr(), samples.len()) };
        }
    }

    pub(crate) fn read(&self, capacity: usize) -> Vec<f32> {
        if capacity == 0 {
            return Vec::new();
        }
        let mut output = vec![0.0; capacity];
        let count =
            unsafe { getnotic_macos_audio_ring_read(self.0, output.as_mut_ptr(), capacity) };
        output.truncate(count);
        output
    }
}

impl Drop for AudioRing {
    fn drop(&mut self) {
        unsafe { getnotic_macos_audio_ring_destroy(self.0) };
    }
}

unsafe fn take_string(value: *mut std::ffi::c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let result = unsafe { std::ffi::CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned();
    unsafe { getnotic_macos_free_string(value) };
    Some(result)
}

/// `NWPathMonitor`: `Some(true)` online, `Some(false)` offline, `None` before
/// the first path update.
pub(crate) fn network_status() -> Option<bool> {
    match unsafe { getnotic_macos_network_status() } {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    }
}
