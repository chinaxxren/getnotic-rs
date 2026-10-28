use std::time::Duration;

use super::{AccessibleWindow, FocusedWindow, TextRead, TextReader};

pub(crate) struct MacosReader;

impl MacosReader {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl TextReader for MacosReader {
    fn read(
        &mut self,
        _window: &FocusedWindow,
        include_text: bool,
        _deadline: Duration,
    ) -> TextRead {
        let Some(snapshot) = crate::macos_bridge::accessibility_snapshot() else {
            return TextRead::Unavailable("macOS Accessibility permission is required.".into());
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&snapshot) else {
            return TextRead::Unavailable("macOS accessibility returned invalid data.".into());
        };
        if !value["available"].as_bool().unwrap_or(false) {
            return TextRead::Unavailable("macOS Accessibility permission is required.".into());
        }
        let secure = value["focused_secure"].as_bool().unwrap_or(false);
        TextRead::Read(AccessibleWindow {
            text: if include_text && !secure {
                value["visible_text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            } else {
                String::new()
            },
            window_title: Some(
                value["window_title"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            ),
            focused_secure_field: Some(secure),
            contains_secure_field: secure,
            ..Default::default()
        })
    }

    fn name(&self) -> &'static str {
        "macos-ax"
    }
}
