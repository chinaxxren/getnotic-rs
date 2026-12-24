//! Shared table layout and row actions for notes, documents and downloads.

use std::rc::Rc;

use crate::i18n::h_flex;
use crate::theme::{metric, ty};
use crate::ui::{self, Ico};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, Window, div, px, relative,
};

const DIVIDER_WIDTH: Pixels = px(1.);

pub struct Pagination {
    current: usize,
    pages: usize,
    total: usize,
    per_page: usize,
}

impl Pagination {
    pub fn new(current: &mut usize, total: usize) -> Self {
        Self::with_page_size(current, total, 10)
    }

    pub fn with_page_size(current: &mut usize, total: usize, per_page: usize) -> Self {
        let pages = total.div_ceil(per_page).max(1);
        *current = (*current).clamp(1, pages);
        Self {
            current: *current,
            pages,
            total,
            per_page,
        }
    }

    pub fn range(&self) -> std::ops::Range<usize> {
        let start = (self.current - 1) * self.per_page;
        start..(start + self.per_page).min(self.total)
    }

    pub fn rows(&self, id: &'static str, rows: Vec<AnyElement>, cx: &App) -> Stateful<Div> {
        let count = rows.len();
        v_flex()
            .id((id, self.current))
            .debug_selector(|| id.into())
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .children(rows)
            .children(
                (count..self.per_page).map(|_| row_divider(div().flex_1().min_h_0().w_full(), cx)),
            )
    }

    pub fn footer<T: 'static>(
        &self,
        action: Option<AnyElement>,
        cx: &mut Context<T>,
        change: fn(&mut T, usize, &mut Context<T>),
    ) -> Div {
        let e = ui::echo::echo(cx);
        let mono = cx.theme().mono_font_family.clone();
        let step = |id: &'static str, label: &'static str, icon, target: usize| {
            let previous = target < self.current;
            let enabled = (1..=self.pages).contains(&target);
            let color = e.control_text;
            h_flex()
                .id(id)
                .debug_selector(|| id.into())
                .gap(px(4.))
                .items_center()
                .min_h(metric::CONTROL_HEIGHT)
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(e.control_border)
                .bg(e.control)
                .text_size(ty::CONTROL)
                .text_color(color)
                .when(previous, |this| this.child(ui::icon(icon, px(14.), color)))
                .child(label)
                .when(!previous, |this| this.child(ui::icon(icon, px(14.), color)))
                .when(!enabled, |this| this.opacity(0.4))
                .when(enabled, |this| {
                    this.cursor_pointer()
                        .hover(move |style| style.bg(e.nav_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            change(this, target, cx);
                            cx.notify();
                        }))
                })
        };
        h_flex()
            .debug_selector(|| "history-footer".into())
            .flex_none()
            .h(px(48.))
            .px(px(24.))
            .items_center()
            .gap(px(8.))
            .border_t_1()
            .border_color(e.border)
            .bg(e.header)
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono.clone())
                    .text_color(e.secondary)
                    .child(getnotic_i18n::format(
                        "Page {page} / {pages} · {per_page} per page · {total} records",
                        &[
                            ("page", self.current.to_string()),
                            ("pages", self.pages.to_string()),
                            ("per_page", self.per_page.to_string()),
                            ("total", self.total.to_string()),
                        ],
                    )),
            )
            .children(action)
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(6.))
                    .items_center()
                    .child(step(
                        "history-prev",
                        getnotic_i18n::tr("Previous page"),
                        Ico::ChevronLeft,
                        self.current - 1,
                    ))
                    .child(
                        h_flex().px(px(4.)).child(
                            div()
                                .id("history-current-page")
                                .size(metric::CONTROL_HEIGHT)
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(mono)
                                .bg(e.primary)
                                .text_color(e.primary_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(self.current.to_string()),
                        ),
                    )
                    .child(step(
                        "history-next",
                        getnotic_i18n::tr("Next page"),
                        Ico::ChevronRight,
                        self.current + 1,
                    )),
            )
    }
}

pub fn row_divider<T: Styled + gpui_kit::ParentElement>(row: T, cx: &App) -> T {
    let color = crate::ui::echo::echo(cx).border.opacity(0.45);
    row.relative().child(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(DIVIDER_WIDTH)
            .bg(color),
    )
}

pub fn surface(cx: &App) -> Div {
    let e = crate::ui::echo::echo(cx);
    gpui_kit::component::v_flex()
        .debug_selector(|| "list-surface".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .bg(e.card)
        .overflow_hidden()
}

#[cfg(test)]
pub(crate) fn click_control(view: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = view
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    let footer = view.debug_bounds("history-footer").unwrap();
    assert_eq!(
        footer.bottom(),
        view.debug_bounds("list-surface").unwrap().bottom()
    );
    assert!(footer.contains(&bounds.center()));
    view.simulate_click(bounds.center(), Default::default());
    view.run_until_parked();
    view.update(|window, cx| window.draw(cx).clear(cx));
}

#[cfg(test)]
pub(crate) fn assert_fills_pane(view: &mut gpui::VisualTestContext) {
    for width in [800., 1440.] {
        view.simulate_resize(gpui::size(px(width), px(760.)));
        let size = view.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.viewport_size()
        });
        let surface = view.debug_bounds("list-surface").unwrap();
        assert_eq!(surface.origin, gpui::point(px(0.), px(0.)));
        assert_eq!(surface.size, size);
    }
}

pub fn header(cx: &App) -> Div {
    header_inner(false, cx)
}

pub fn header_with_memberships(cx: &App) -> Div {
    header_inner(true, cx)
}

pub fn header_row(cx: &App) -> Div {
    let e = crate::ui::echo::echo(cx);
    h_flex()
        .flex_none()
        .px(px(24.))
        .py(px(12.))
        .items_center()
        .relative()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(e.secondary)
        .child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .h(DIVIDER_WIDTH)
                .bg(e.border.opacity(0.6)),
        )
}

fn header_inner(with_memberships: bool, cx: &App) -> Div {
    let column = |width, label| {
        h_flex()
            .w(relative(width))
            .flex_none()
            .items_center()
            .child(label)
    };
    header_row(cx)
        .debug_selector(|| "note-columns".into())
        .child(column(
            if with_memberships { 5. / 12. } else { 0.5 },
            getnotic_i18n::tr("Title"),
        ))
        .when(with_memberships, |this| {
            this.child(column(3. / 12., getnotic_i18n::tr("Folders")))
        })
        .child(
            h_flex()
                .w(relative(if with_memberships { 3. / 12. } else { 0.3 }))
                .flex_none()
                .justify_center()
                .child(getnotic_i18n::tr("Time")),
        )
        .child(
            div()
                .w(relative(if with_memberships { 1. / 12. } else { 0.2 }))
                .flex_none()
                .flex()
                .justify_end()
                .child(getnotic_i18n::tr("Actions")),
        )
}

pub fn row(
    id: impl Into<ElementId>,
    title: impl IntoElement,
    time: impl IntoElement,
    actions: impl IntoElement,
    selected: bool,
    divider: bool,
    grow: bool,
    cx: &App,
) -> Stateful<Div> {
    row_inner(id, title, None, time, actions, selected, divider, grow, cx)
}

pub fn row_with_memberships(
    id: impl Into<ElementId>,
    title: impl IntoElement,
    memberships: impl IntoElement,
    time: impl IntoElement,
    actions: impl IntoElement,
    selected: bool,
    divider: bool,
    grow: bool,
    cx: &App,
) -> Stateful<Div> {
    row_inner(
        id,
        title,
        Some(memberships.into_any_element()),
        time,
        actions,
        selected,
        divider,
        grow,
        cx,
    )
}

fn row_inner(
    id: impl Into<ElementId>,
    title: impl IntoElement,
    memberships: Option<gpui_kit::AnyElement>,
    time: impl IntoElement,
    actions: impl IntoElement,
    selected: bool,
    divider: bool,
    grow: bool,
    cx: &App,
) -> Stateful<Div> {
    let e = crate::ui::echo::echo(cx);
    let with_memberships = memberships.is_some();
    h_flex()
        .id(id)
        .w_full()
        .px(px(24.))
        .py(px(10.))
        .items_center()
        .text_size(px(12.))
        .when(grow, |this| this.flex_1().min_h_0())
        .when(!grow, |this| this.flex_none().min_h(px(52.)))
        .when(selected, |this| this.bg(e.nav_selected))
        .when(!selected, |this| {
            this.hover(move |style| style.bg(e.nav_hover))
        })
        .when(divider, |this| row_divider(this, cx))
        .child(
            h_flex()
                .w(relative(if with_memberships { 5. / 12. } else { 0.5 }))
                .flex_none()
                .min_w_0()
                .pr(px(16.))
                .items_center()
                .child(title),
        )
        .when_some(memberships, |this, memberships| {
            this.child(
                h_flex()
                    .w(relative(3. / 12.))
                    .flex_none()
                    .min_w_0()
                    .pr(px(12.))
                    .items_center()
                    .child(memberships),
            )
        })
        .child(
            h_flex()
                .w(relative(if with_memberships { 3. / 12. } else { 0.3 }))
                .flex_none()
                .items_center()
                .justify_center()
                .child(time),
        )
        .child(
            h_flex()
                .w(relative(if with_memberships { 1. / 12. } else { 0.2 }))
                .flex_none()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation()
                })
                .child(actions),
        )
}

pub fn more_actions_button(
    id: impl Into<ElementId>,
    menu: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
) -> impl IntoElement {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(ui::violet_icon(Ico::Ellipsis))
        .tooltip(getnotic_i18n::tr("More actions"))
        .dropdown_menu(menu)
}

pub fn rename_delete_menu(
    rename: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    delete: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let rename = Rc::new(rename);
    let delete = Rc::new(delete);
    move |menu, _, _| {
        let rename = rename.clone();
        let delete = delete.clone();
        menu.item(
            PopupMenuItem::new(getnotic_i18n::tr("Rename"))
                .icon(ui::violet_icon(Ico::Pencil))
                .on_click(move |event, window, cx| rename(event, window, cx)),
        )
        .separator()
        .item(
            PopupMenuItem::new(getnotic_i18n::tr("Delete"))
                .icon(ui::violet_icon(Ico::Trash))
                .on_click(move |event, window, cx| delete(event, window, cx)),
        )
    }
}

pub fn time_label(value: impl Into<SharedString>, mono: SharedString, cx: &App) -> Div {
    h_flex()
        .text_size(px(11.5))
        .font_family(mono)
        .text_color(crate::ui::echo::echo(cx).secondary)
        .child(value.into())
}
