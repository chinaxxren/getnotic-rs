//! Shared table layout and row actions for the notes and documents lists.

use std::rc::Rc;

use crate::i18n::h_flex;
use crate::ui::{self, Ico};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, Styled as _, Window, div, px, relative,
};

pub fn page_frame() -> Div {
    gpui_kit::component::v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .max_w(px(1024.))
        .mx_auto()
        .px(px(32.))
        .py(px(24.))
}

pub fn surface(cx: &App) -> Div {
    let e = crate::ui::echo::echo(cx);
    gpui_kit::component::v_flex()
        .flex_1()
        .min_h_0()
        .rounded(px(12.))
        .border_1()
        .border_color(e.border)
        .bg(e.card)
        .overflow_hidden()
}

pub fn header(cx: &App) -> Div {
    let e = crate::ui::echo::echo(cx);
    let column = |width, label| {
        h_flex()
            .w(relative(width))
            .flex_none()
            .items_center()
            .child(label)
    };
    h_flex()
        .flex_none()
        .px(px(24.))
        .py(px(12.))
        .items_center()
        .border_b_1()
        .border_color(e.border)
        .bg(e.header)
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(e.secondary)
        .child(column(0.5, getnotic_i18n::tr("Title")))
        .child(
            h_flex()
                .w(relative(0.3))
                .flex_none()
                .justify_center()
                .child(getnotic_i18n::tr("Time")),
        )
        .child(
            div()
                .w(relative(0.2))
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
    let e = crate::ui::echo::echo(cx);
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
        .when(divider, |this| {
            this.border_t_1().border_color(e.border.opacity(0.6))
        })
        .child(
            h_flex()
                .w(relative(0.5))
                .flex_none()
                .min_w_0()
                .pr(px(16.))
                .items_center()
                .child(title),
        )
        .child(
            h_flex()
                .w(relative(0.3))
                .flex_none()
                .items_center()
                .justify_center()
                .child(time),
        )
        .child(
            h_flex()
                .w(relative(0.2))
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
