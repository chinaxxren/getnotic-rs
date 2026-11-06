//! Small identity helpers used by digest text formatting.

use std::sync::OnceLock;

/// The user's configured name, or the operating-system account's full name.
pub fn user_full_name(configured: Option<&str>) -> Option<String> {
    if let Some(name) = configured.map(str::trim).filter(|name| !name.is_empty()) {
        return Some(name.to_string());
    }
    static OS_NAME: OnceLock<Option<String>> = OnceLock::new();
    OS_NAME.get_or_init(os_full_name).clone()
}

#[cfg(unix)]
fn os_full_name() -> Option<String> {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .ok()?;
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    passwd_full_name(&passwd, &user)
}

#[cfg(windows)]
fn os_full_name() -> Option<String> {
    use windows_sys::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
    let mut size: u32 = 0;
    unsafe { GetUserNameExW(NameDisplay, std::ptr::null_mut(), &mut size) };
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize + 1];
    let ok = unsafe { GetUserNameExW(NameDisplay, buffer.as_mut_ptr(), &mut size) };
    if !ok {
        return None;
    }
    let name = String::from_utf16_lossy(&buffer[..size as usize])
        .trim()
        .to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(not(any(unix, windows)))]
fn os_full_name() -> Option<String> {
    None
}

#[cfg(unix)]
fn passwd_full_name(passwd: &str, user: &str) -> Option<String> {
    passwd.lines().find_map(|line| {
        let fields: Vec<&str> = line.split(':').collect();
        if fields.len() < 5 || fields[0] != user {
            return None;
        }
        let name = fields[4].split(',').next().unwrap_or("").trim();
        (!name.is_empty()).then(|| name.to_string())
    })
}
