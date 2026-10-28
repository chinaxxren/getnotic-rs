//! macOS activity sampling through the system Accessibility bridge.
//!
//! The AppleScript bridge is intentionally kept behind this module. It uses
//! the same permission the native app needs for AXUIElement access and gives
//! us a stable fallback while the native ScreenCaptureKit bridge is separate.

use std::process::Command;

use anyhow::{Result, bail};
use chrono::Utc;
use getnotic_core::ActivitySample;

use super::{ActivitySource, own_window_sample};

pub struct MacOSSource {
    last_error: Option<String>,
}

impl MacOSSource {
    pub fn new() -> Self {
        Self { last_error: None }
    }

    fn remember_error<T>(&mut self, result: Result<T>) -> Result<T> {
        if let Err(error) = &result {
            self.last_error = Some(error.to_string());
        } else {
            self.last_error = None;
        }
        result
    }
}

impl Default for MacOSSource {
    fn default() -> Self {
        Self::new()
    }
}

impl ActivitySource for MacOSSource {
    fn sample(&mut self) -> Result<Option<ActivitySample>> {
        self.remember_error(sample())
    }

    fn idle_seconds(&mut self) -> Option<f64> {
        idle_seconds()
    }

    fn backend_name(&self) -> &'static str {
        "macos-accessibility"
    }

    fn limitation(&self) -> Option<String> {
        self.last_error.clone()
    }
}

fn sample() -> Result<Option<ActivitySample>> {
    let snapshot = crate::macos_bridge::accessibility_snapshot().ok_or_else(|| {
        anyhow::anyhow!("macOS Accessibility permission is required to read the frontmost window")
    })?;
    let fields: serde_json::Value = serde_json::from_str(&snapshot)
        .map_err(|error| anyhow::anyhow!("invalid macOS accessibility snapshot: {error}"))?;
    if !fields["available"].as_bool().unwrap_or(false) {
        bail!("macOS Accessibility permission is required to read the frontmost window");
    }
    let app = fields["app"].as_str().unwrap_or_default().to_string();
    if app.eq_ignore_ascii_case("GetNotic") {
        return Ok(Some(own_window_sample(idle_seconds().unwrap_or(0.0))));
    }
    Ok(Some(ActivitySample {
        at: Utc::now(),
        app,
        app_id: fields["bundle_id"].as_str().unwrap_or_default().to_string(),
        title: fields["window_title"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        url: None,
        idle_seconds: idle_seconds().unwrap_or(0.0),
    }))
}

pub(crate) fn focused_app_hint() -> Option<String> {
    sample().ok()?.map(|value| value.app_id)
}

fn idle_seconds() -> Option<f64> {
    let output = Command::new("ioreg")
        .args(["-c", "IOHIDSystem", "-d", "4"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let value = text
        .lines()
        .find_map(|line| line.split_once("HIDIdleTime"))?
        .1
        .split_whitespace()
        .find_map(|part| {
            part.trim_matches(|c: char| !c.is_ascii_digit())
                .parse::<u64>()
                .ok()
        })?;
    Some(value as f64 / 1_000_000_000.0)
}
