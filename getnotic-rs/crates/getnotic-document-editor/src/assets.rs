//! Assets compiled into the binary: Lucide icons (ISC licensed).

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub fn load_asset(path: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    if path.starts_with(crate::editor::math::SVG_PREFIX) {
        return crate::editor::math::svg_asset(path).map(std::borrow::Cow::Owned);
    }
    FILES
        .iter()
        .find(|(asset_path, _)| *asset_path == path)
        .map(|(_, bytes)| std::borrow::Cow::Borrowed(*bytes))
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(load_asset(path))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}
