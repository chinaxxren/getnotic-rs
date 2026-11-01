//! EchoMind's look for the sidebar and the live transcription, meeting list
//! and meeting detail pages. Colors are the Tailwind values the web design
//! uses, so these pages match it instead of the macOS tokens in
//! [`crate::theme`]. Settings keeps the macOS tokens.

use gpui_kit::{
    App, Div, ElementId, Entity, Hsla, InteractiveElement as _, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, px, rgb, rgba,
};
use getnotic_core::settings::AppTheme;

use super::Ico;
use crate::i18n::h_flex;
use crate::state::AppData;
use crate::theme::LbThemeExt as _;

#[derive(Clone, Copy, Debug)]
pub struct Echo {
    /// Page background.
    pub page: Hsla,
    /// The meeting detail page background (`#FAFAFA`).
    pub page_detail: Hsla,
    /// Page header and the notes header strip.
    pub header: Hsla,
    /// Header, notes and table borders.
    pub border: Hsla,
    /// Cards on a page: the notes box and the restore pill.
    pub card: Hsla,
    pub sidebar: Hsla,
    pub sidebar_border: Hsla,
    pub nav_selected: Hsla,
    pub nav_hover: Hsla,
    pub nav_text: Hsla,
    /// Headings and labels (neutral-900).
    pub text: Hsla,
    /// Transcript lines.
    pub transcript: Hsla,
    /// Secondary labels (neutral-700).
    pub body: Hsla,
    /// neutral-500: menu icons and the timer.
    pub secondary: Hsla,
    /// neutral-400: timestamps, hints and idle icons.
    pub muted: Hsla,
    /// neutral-100 wells, like the empty state's play circle.
    pub well: Hsla,
    /// The outlined pill (暂停 / 继续).
    pub control: Hsla,
    pub control_border: Hsla,
    pub control_text: Hsla,
    pub flag: Hsla,
    pub flag_border: Hsla,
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

impl Echo {
    pub fn light() -> Self {
        Self {
            page: hex(0xFFFFFF),
            page_detail: hex(0xFAFAFA),
            header: hex(0xF9FAFB),
            border: hex(0xE5E7EB),
            card: hex(0xFFFFFF),
            sidebar: hex(0xEEEEF0),
            sidebar_border: hex(0xE5E5E7),
            nav_selected: hex(0xE5E5E6),
            nav_hover: rgba(0x0000_000D).into(),
            nav_text: hex(0x525252),
            text: hex(0x171717),
            transcript: hex(0x111827),
            body: hex(0x404040),
            secondary: hex(0x737373),
            muted: hex(0xA3A3A3),
            well: hex(0xF5F5F5),
            control: hex(0xFFFFFF),
            control_border: hex(0xD4D4D4),
            control_text: hex(0x262626),
            flag: hex(0xFFFFFF),
            flag_border: hex(0xE5E5E5),
            notes_border: hex(0xE5E5E5),
            switch_off: hex(0xD4D4D4),
            wave_idle: hex(0xD1D5DB),
            wave_live: hex(0x18181B),
            primary: hex(0x18181B),
            primary_hover: hex(0x27272A),
            primary_text: hex(0xFFFFFF),
            live: hex(0x16A34A),
            switch_on: hex(0x22C55E),
            accent: hex(0x007AFF),
            recording: hex(0xFF3B30),
        }
    }

    pub fn dark() -> Self {
        Self {
            page: hex(0x161618),
            page_detail: hex(0x161618),
            header: hex(0x1C1C1E),
            border: hex(0x27272A),
            card: hex(0x1C1C1E),
            sidebar: hex(0x232326),
            sidebar_border: hex(0x2C2C2E),
            nav_selected: hex(0x38383C),
            nav_hover: rgba(0xFFFF_FF0D).into(),
            nav_text: hex(0xA3A3A3),
            text: hex(0xF5F5F5),
            transcript: hex(0xF3F4F6),
            body: hex(0xD4D4D4),
            secondary: hex(0x737373),
            muted: hex(0x737373),
            well: hex(0x262626),
            control: hex(0x27272A),
            control_border: hex(0x404040),
            control_text: hex(0xE5E5E5),
            flag: hex(0x1E1E22),
            flag_border: hex(0x404040),
            notes_border: hex(0x262626),
            switch_off: hex(0x404040),
            wave_idle: hex(0x3F3F46),
            wave_live: hex(0xE5E5E5),
            // EchoMind's dark buttons invert, as its meeting list does.
            primary: hex(0xF5F5F5),
            primary_hover: hex(0xE5E5E5),
            primary_text: hex(0x18181B),
            live: hex(0x16A34A),
            switch_on: hex(0x22C55E),
            accent: hex(0x0A84FF),
            recording: hex(0xFF453A),
        }
    }
}

/// The EchoMind palette for the current appearance.
pub fn echo(cx: &App) -> Echo {
    if cx.lb().dark { Echo::dark() } else { Echo::light() }
}

/// EchoMind's speaker colors: green, blue, purple, amber.
pub fn speaker(index: usize) -> Hsla {
    const COLORS: [u32; 4] = [0x16A34A, 0x2563EB, 0x9333EA, 0xD97706];
    hex(COLORS[index % COLORS.len()])
}

/// A 14 px icon in a small rounded hit area.
pub fn icon_button(id: impl Into<ElementId>, icon: Ico, color: Hsla, echo: &Echo) -> Stateful<Div> {
    let hover = echo.nav_hover;
    div()
        .id(id)
        .flex_none()
        .p(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(super::icon(icon, px(14.), color))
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
pub const SEGMENTED_HEIGHT: gpui_kit::Pixels = px(28.);
/// Approximate width of [`segmented`] with [`DETAIL_TABS`], for centering it.
pub const DETAIL_TABS_WIDTH: gpui_kit::Pixels = px(440.);

/// The meeting detail tabs; a divider follows 转录和翻译.
pub const DETAIL_TABS: [(&str, Ico); 5] = [
    ("转录", Ico::MessageSquare),
    ("翻译", Ico::Languages),
    ("转录和翻译", Ico::Layers),
    ("会议总结", Ico::FileText),
    ("思维导图", Ico::Network),
];

/// EchoMind's Apple-style segmented control: a grey track with a white chip
/// behind the selected tab.
pub fn segmented(
    id: impl Into<ElementId>,
    tabs: &[(&'static str, Ico)],
    selected: usize,
    divider_after: Option<usize>,
    on_select: impl Fn(usize, &mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    use gpui_kit::{FontWeight, MouseButton};
    let dark = cx.lb().dark;
    let on_select = std::rc::Rc::new(on_select);
    let (track, track_border, chip, idle, active, divider) = if dark {
        (hex(0x252528), hex(0x2C2C2E), hex(0x323236), hex(0xA3A3A3), hex(0xF5F5F5), hex(0x404040))
    } else {
        (hex(0xE3E3E6), rgba(0xD1D1_D699).into(), hex(0xFFFFFF), hex(0x525252), hex(0x171717), hex(0xD4D4D4))
    };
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
            .text_size(px(12.));
        let tab = if is_selected {
            tab.bg(chip).text_color(active).font_weight(FontWeight::SEMIBOLD).shadow_sm()
        } else {
            tab.text_color(idle)
                .font_weight(FontWeight::MEDIUM)
                .hover(move |style| style.text_color(active))
        };
        row = row.child(
            tab.child(super::icon(*icon, px(14.), if is_selected { active } else { idle }))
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
pub fn utilities(data: &Entity<AppData>, cx: &App) -> Div {
    let echo = echo(cx);
    let dark = cx.lb().dark;
    let appearance = data.clone();
    let island = data.clone();
    h_flex()
        .items_center()
        .gap(px(4.))
        .pl(px(8.))
        .border_l_1()
        .border_color(echo.border)
        .child(
            icon_button(
                "toggle-appearance",
                if dark { Ico::Sun } else { Ico::Moon },
                echo.muted,
                &echo,
            )
            .on_click(move |_, _, cx| {
                appearance.update(cx, |data, cx| {
                    data.update_settings(
                        |settings| {
                            settings.app_theme = if dark { AppTheme::Light } else { AppTheme::Dark };
                        },
                        cx,
                    )
                })
            }),
        )
        .child(
            icon_button("desktop-island", Ico::Sparkles, echo.accent, &echo).on_click(
                move |_, _, cx| {
                    island.update(cx, |data, cx| data.show_message("桌面悬浮胶囊暂不可用", cx))
                },
            ),
        )
}
