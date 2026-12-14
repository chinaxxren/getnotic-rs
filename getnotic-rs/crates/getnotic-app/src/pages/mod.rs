//! One module per sidebar destination. Each page is a GPUI view that also
//! supplies its toolbar title and items to the window shell.

pub mod ask;
pub mod documents;
mod folders;
pub mod link_download;
pub mod live_transcription;
pub mod meetings;
pub mod settings;
pub mod wiki;

use gpui_kit::component::button::Button;
use gpui_kit::{AnyElement, App, Context, Render, SharedString, Window};

pub(crate) fn back_button(id: &'static str, color: gpui_kit::Hsla) -> Button {
    let label = getnotic_i18n::tr("Back");
    Button::new(id)
        .outline()
        .icon(crate::ui::icon(
            crate::ui::Ico::ArrowLeft,
            gpui_kit::px(16.),
            color,
        ))
        .tooltip(label)
        .label(label)
}

pub trait Page: Render + Sized {
    /// Title shown at the left of the toolbar.
    fn title(&self, cx: &App) -> SharedString;

    /// Controls shown at the left of the toolbar in place of the title.
    fn leading(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }

    /// Toolbar items shown at the right of the toolbar.
    fn toolbar(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
}
