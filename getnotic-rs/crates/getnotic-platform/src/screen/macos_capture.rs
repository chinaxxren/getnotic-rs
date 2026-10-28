use super::{CapturedImage, FocusedWindow, WindowCapture};

pub(crate) struct MacosCapture;

impl MacosCapture {
    pub(crate) fn new() -> Self {
        Self
    }
}

impl WindowCapture for MacosCapture {
    fn limitation(&self) -> Option<String> {
        (!crate::macos_bridge::screen_recording_granted())
            .then(|| "macOS Screen Recording permission is required for screen context.".into())
    }

    fn focused(&mut self) -> anyhow::Result<Option<FocusedWindow>> {
        let id = crate::macos_bridge::focused_window_id();
        if id == 0 {
            return Ok(None);
        }
        let (name, _) = crate::macos_bridge::frontmost();
        Ok(Some(FocusedWindow {
            id: id as u64,
            pid: None,
            title: name.unwrap_or_default(),
            rect: None,
        }))
    }

    fn capture(&mut self, window: &FocusedWindow) -> anyhow::Result<CapturedImage> {
        let png = crate::macos_bridge::capture_window_png(window.id as u32)
            .ok_or_else(|| anyhow::anyhow!("macOS could not capture the focused window"))?;
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info()?;
        let mut pixels = vec![
            0;
            reader.output_buffer_size().ok_or_else(|| anyhow::anyhow!(
                "invalid macOS screenshot dimensions"
            ))?
        ];
        let info = reader.next_frame(&mut pixels)?;
        let rgba = match info.color_type {
            png::ColorType::Rgba => pixels[..info.buffer_size()].to_vec(),
            png::ColorType::Rgb => pixels[..info.buffer_size()]
                .chunks_exact(3)
                .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
                .collect(),
            _ => anyhow::bail!("macOS returned an unsupported screenshot format"),
        };
        Ok(CapturedImage {
            width: info.width,
            height: info.height,
            rgba,
        })
    }

    fn name(&self) -> &'static str {
        "macos-coregraphics"
    }
}
