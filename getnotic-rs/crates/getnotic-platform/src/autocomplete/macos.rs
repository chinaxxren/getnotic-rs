use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::JoinHandle;
use std::time::Duration;

use super::geometry::Rect;
use super::{Capability, FieldSnapshot, FocusHandler, FocusSnapshot, InsertTarget, ReadPolicy};

pub(crate) struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    pub(crate) fn start(_policy: ReadPolicy, handler: FocusHandler) -> anyhow::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("getnotic-macos-ax-watcher".into())
            .spawn(move || {
                while !flag.load(Ordering::Acquire) {
                    let snapshot = crate::macos_bridge::accessibility_snapshot()
                        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
                        .map(|v| {
                            let secure = v["focused_secure"].as_bool().unwrap_or(false);
                            let app = v["app"].as_str().unwrap_or_default().to_string();
                            let id = v["bundle_id"].as_str().unwrap_or_default().to_string();
                            let value = v["focused_value"].as_str().unwrap_or_default();
                            let selection = crate::macos_bridge::ax_selection_json()
                                .and_then(|json| {
                                    serde_json::from_str::<serde_json::Value>(&json).ok()
                                })
                                .and_then(|range| {
                                    Some((range["location"].as_i64()?, range["length"].as_i64()?))
                                });
                            if secure {
                                FocusSnapshot::blocked(
                                    &app,
                                    &id,
                                    super::policy::reasons::SECURE,
                                    Some(id.clone()),
                                )
                            } else if selection.is_some_and(|(_, length)| length > 0) {
                                FocusSnapshot::blocked(
                                    &app,
                                    &id,
                                    super::policy::reasons::SELECTION,
                                    Some(id.clone()),
                                )
                            } else {
                                let caret = selection
                                    .and_then(|(location, length)| {
                                        crate::macos_bridge::ax_bounds_for_range(location, length)
                                    })
                                    .and_then(|json| {
                                        serde_json::from_str::<serde_json::Value>(&json).ok()
                                    })
                                    .and_then(|r| {
                                        Some(Rect::new(
                                            r["x"].as_f64()? as f32,
                                            r["y"].as_f64()? as f32,
                                            r["width"].as_f64()? as f32,
                                            r["height"].as_f64()? as f32,
                                        ))
                                    })
                                    .unwrap_or_default();
                                let caret_offset = selection
                                    .map(|(location, _)| location as usize)
                                    .unwrap_or_else(|| value.encode_utf16().count());
                                let (before, after) = split_utf16(value, caret_offset);
                                FocusSnapshot {
                                    app_name: app.clone(),
                                    app_id: id.clone(),
                                    capability: Capability::Supported,
                                    field: Some(FieldSnapshot {
                                        focus_key: id.clone(),
                                        app_name: app,
                                        app_id: id.clone(),
                                        before,
                                        after,
                                        caret,
                                        caret_exact: caret.width > 0.0 || caret.height > 0.0,
                                        single_line: !value.contains('\n'),
                                        visible_text: v["visible_text"]
                                            .as_str()
                                            .map(str::to_string),
                                        target: InsertTarget { pid: 0 },
                                        ..Default::default()
                                    }),
                                    focus_key: Some(id),
                                }
                            }
                        })
                        .unwrap_or_else(FocusSnapshot::none);
                    handler(snapshot);
                    std::thread::sleep(Duration::from_millis(250));
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

fn split_utf16(text: &str, offset: usize) -> (String, String) {
    let mut units = 0;
    let mut split = text.len();
    for (index, ch) in text.char_indices() {
        if units >= offset {
            split = index;
            break;
        }
        units += ch.len_utf16();
        split = index + ch.len_utf8();
    }
    let (before, after) = text.split_at(split.min(text.len()));
    let (before, _) = super::policy::bounded_before(before, units > offset);
    (before, super::policy::bounded_after(after, false))
}

#[cfg(test)]
mod tests {
    use super::split_utf16;

    #[test]
    fn split_utf16_keeps_surrogate_pairs_together() {
        assert_eq!(split_utf16("A😀BC", 3), ("A😀".into(), "BC".into()));
        assert_eq!(split_utf16("中文文本", 2), ("中文".into(), "文本".into()));
    }

    #[test]
    fn split_utf16_clamps_offsets() {
        assert_eq!(split_utf16("abc", 99), ("abc".into(), String::new()));
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
