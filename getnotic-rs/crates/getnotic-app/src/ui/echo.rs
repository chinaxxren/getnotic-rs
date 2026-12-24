//! Theme-aware colors for the sidebar, live transcription and meeting pages.
//! These pages share the surface and text tokens from [`crate::theme`] with
//! settings while retaining their own control styling.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, ElementId, Entity, Hsla, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px, rgb,
};

use super::Ico;
use crate::i18n::h_flex;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, metric, ty};

#[derive(Clone, Copy, Debug)]
pub struct Echo {
    /// Page background.
    pub page: Hsla,
    /// The meeting detail surface.
    pub page_detail: Hsla,
    /// Page header and the notes header strip.
    pub header: Hsla,
    /// Header, notes and table borders.
    pub border: Hsla,
    /// Compact elevated controls and restore pill.
    pub card: Hsla,
    pub sidebar: Hsla,
    pub sidebar_border: Hsla,
    pub nav_selected: Hsla,
    pub nav_hover: Hsla,
    pub nav_text: Hsla,
    /// Headings and primary labels.
    pub text: Hsla,
    /// Transcript lines.
    pub transcript: Hsla,
    /// Supporting body labels.
    pub body: Hsla,
    /// Secondary labels.
    pub secondary: Hsla,
    /// Lower-emphasis labels, timestamps and idle icons, kept readable in both themes.
    pub muted: Hsla,
    /// neutral-100 wells, like the empty state's play circle.
    pub well: Hsla,
    /// The outlined pill (暂停 / 继续).
    pub control: Hsla,
    pub control_border: Hsla,
    pub control_text: Hsla,
    pub notes_border: Hsla,
    pub switch_off: Hsla,
    pub wave_idle: Hsla,
    pub wave_live: Hsla,
    /// The filled pill (开始 / 结束) and its text.
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_text: Hsla,
    /// "正在转录" and the transcript cursor.
    pub live: Hsla,
    pub switch_on: Hsla,
    pub accent: Hsla,
    pub recording: Hsla,
}

pub fn hex(value: u32) -> Hsla {
    rgb(value).into()
}

/// Semantic colors shared with settings and GPUI Kit across both appearances.
pub fn echo(cx: &App) -> Echo {
    let palette = cx.lb();
    let dark = palette.dark;
    Echo {
        page: palette.window,
        page_detail: palette.window,
        header: palette.title_bar,
        border: palette.separator,
        card: palette.elevated,
        sidebar: palette.sidebar,
        sidebar_border: palette.separator,
        nav_selected: palette.sidebar_selection,
        nav_hover: palette.hover,
        nav_text: palette.text_secondary,
        text: palette.text,
        transcript: palette.text,
        body: palette.supporting,
        secondary: if dark { hex(0xB0B0B2) } else { hex(0x626262) },
        muted: if dark { hex(0x909094) } else { hex(0x6A6A6A) },
        well: palette.group_fill,
        control: palette.elevated,
        control_border: palette.separator,
        control_text: palette.text,
        notes_border: palette.separator,
        switch_off: if dark { hex(0x555559) } else { hex(0xC8C8CC) },
        wave_idle: palette.accent_text,
        wave_live: palette.accent_text,
        // Recording controls use the current theme's surface and text colors.
        primary: if dark { hex(0x18181B) } else { hex(0xF5F5F5) },
        primary_hover: if dark { hex(0x27272A) } else { hex(0xE5E5E5) },
        primary_text: if dark { hex(0xFFFFFF) } else { hex(0x18181B) },
        live: palette.accent_text,
        switch_on: palette.accent_fill,
        accent: palette.accent_text,
        recording: palette.recording_text,
    }
}

/// EchoMind's speaker colors: green, blue, purple, amber.
pub fn speaker(index: usize) -> Hsla {
    const COLORS: [u32; 4] = [0x16A34A, 0x2563EB, 0x9333EA, 0xD97706];
    hex(COLORS[index % COLORS.len()])
}

/// A 16 px icon in a 36 px rounded hit area.
pub fn icon_button(id: impl Into<ElementId>, icon: Ico, color: Hsla, echo: &Echo) -> Stateful<Div> {
    let hover = echo.nav_hover;
    div()
        .id(id)
        .flex_none()
        .size(metric::ICON_CONTROL_SIZE)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(super::icon(icon, px(16.), color))
}

/// EchoMind's 36 × 20 switch. The owner flips the value in `on_click`.
pub fn switch(id: impl Into<ElementId>, on: bool, echo: &Echo) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .relative()
        .w(px(36.))
        .h(px(20.))
        .rounded_full()
        .cursor_pointer()
        .bg(if on { echo.switch_on } else { echo.switch_off })
        .child(
            div()
                .absolute()
                .top(px(3.))
                .left(px(if on { 19. } else { 3. }))
                .size(px(14.))
                .rounded_full()
                .bg(hex(0xFFFFFF)),
        )
}

/// Height of [`segmented`].
pub const SEGMENTED_HEIGHT: gpui_kit::Pixels = metric::CONTROL_HEIGHT;
/// Approximate width of [`segmented`] with [`DETAIL_TABS`], for centering it.
pub const DETAIL_TABS_WIDTH: gpui_kit::Pixels = px(520.);

/// The meeting detail tabs; a divider follows 转录和翻译.
pub fn detail_tabs(include_mindmap: bool) -> Vec<(&'static str, Ico)> {
    let mut tabs = vec![
        (getnotic_i18n::tr("Transcript"), Ico::MessageSquare),
        (getnotic_i18n::tr("Translation"), Ico::Languages),
        (getnotic_i18n::tr("Transcript and translation"), Ico::Layers),
        (getnotic_i18n::tr("Manual notes"), Ico::PenLine),
        (getnotic_i18n::tr("Summary"), Ico::FileText),
    ];
    tabs.push((getnotic_i18n::tr("Classroom bookmarks"), Ico::Bookmark));
    if include_mindmap {
        tabs.push((getnotic_i18n::tr("Mind map"), Ico::Network));
    }
    tabs
}

/// EchoMind's segmented control, with the active tab on an elevated surface.
pub fn segmented(
    id: impl Into<ElementId>,
    tabs: &[(&'static str, Ico)],
    selected: usize,
    divider_after: Option<usize>,
    on_select: impl Fn(usize, &mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    use gpui_kit::{FontWeight, MouseButton};
    let on_select = std::rc::Rc::new(on_select);
    let palette = cx.lb();
    let (track, track_border, chip, idle, active, divider) = (
        palette.group_fill,
        palette.separator,
        palette.elevated,
        palette.text_secondary,
        palette.accent_text,
        palette.separator,
    );
    let mut row = h_flex()
        .id(id)
        .h(SEGMENTED_HEIGHT)
        .p(px(2.))
        .items_center()
        .rounded(px(8.))
        .bg(track)
        .border_1()
        .border_color(track_border)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    for (ix, (label, icon)) in tabs.iter().enumerate() {
        let is_selected = ix == selected;
        let on_select = on_select.clone();
        let tab = h_flex()
            .id(ix)
            .h_full()
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .rounded(px(6.))
            .cursor_pointer()
            .text_size(ty::CONTROL);
        let tab = if is_selected {
            tab.bg(chip)
                .text_color(active)
                .font_weight(FontWeight::SEMIBOLD)
                .shadow_sm()
        } else {
            tab.text_color(idle)
                .font_weight(FontWeight::MEDIUM)
                .hover(move |style| style.text_color(active))
        };
        row = row.child(
            tab.child(super::icon(
                *icon,
                px(14.),
                if is_selected { active } else { idle },
            ))
            .child(*label)
            .on_click(move |_, window, cx| on_select(ix, window, cx)),
        );
        if divider_after == Some(ix) {
            row = row.child(div().mx(px(4.)).w(px(1.)).h(px(14.)).bg(divider));
        }
    }
    row
}

/// The appearance and desktop island buttons at the right of every header.
pub fn utilities(data: &Entity<AppData>, show_recording_panel: bool, cx: &App) -> Div {
    let echo = echo(cx);
    let island = data.clone();
    h_flex()
        .items_center()
        .gap(px(4.))
        .pl(px(8.))
        .when(show_recording_panel, |this| {
            this.child(
                icon_button("desktop-island", Ico::Sparkles, echo.accent, &echo).on_click(
                    move |_, _, cx| {
                        if island.read(cx).recording.is_active() {
                            getnotic_platform::toggle_recording_panel();
                        } else {
                            island.update(cx, |data, cx| {
                                data.show_message(
                                    getnotic_i18n::tr("Start live transcription first"),
                                    cx,
                                );
                            });
                        }
                    },
                ),
            )
        })
}
