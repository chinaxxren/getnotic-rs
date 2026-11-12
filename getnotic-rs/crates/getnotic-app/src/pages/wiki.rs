//! Browse knowledge pages saved from whole-library answers.

use getnotic_core::WikiPage;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, px,
};

use super::Page;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, ty};
use crate::ui::{self, Ico};

pub struct WikiPageView {
    data: Entity<AppData>,
    search: Entity<InputState>,
    pages: Vec<WikiPage>,
    selected: Option<WikiPage>,
    _subscriptions: Vec<Subscription>,
}

impl WikiPageView {
    pub fn new(data: Entity<AppData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search Wiki")));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, input, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value();
                    this.load(&value, cx);
                    cx.notify();
                }
            }),
            cx.observe(&data, |this, _, cx| {
                if this.data.read(cx).section == crate::state::Section::Wiki {
                    this.load("", cx);
                }
                cx.notify();
            }),
        ];
        let mut this = Self {
            data,
            search,
            pages: Vec::new(),
            selected: None,
            _subscriptions: subscriptions,
        };
        this.load("", cx);
        this
    }

    fn load(&mut self, filter: &str, cx: &App) {
        let filter = filter.trim().to_lowercase();
        self.pages = self
            .data
            .read(cx)
            .library
            .list_wiki_pages(500)
            .unwrap_or_default()
            .into_iter()
            .filter(|page| {
                filter.is_empty()
                    || page.title.to_lowercase().contains(&filter)
                    || page.content.to_lowercase().contains(&filter)
            })
            .collect();
        if let Some(selected) = &self.selected {
            self.selected = self
                .pages
                .iter()
                .find(|page| page.id == selected.id)
                .cloned();
        }
    }

    fn select(&mut self, page: WikiPage, cx: &mut Context<Self>) {
        self.selected = Some(page);
        cx.notify();
    }
}

impl Page for WikiPageView {
    fn title(&self, _cx: &App) -> SharedString {
        getnotic_i18n::tr("Knowledge Wiki").into()
    }

    fn toolbar(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<AnyElement> {
        Some(Input::new(&self.search).w(px(260.)).into_any_element())
    }
}

impl Render for WikiPageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.lb().clone();
        let pages = self.pages.iter().cloned().map(|page| {
            let selected = self
                .selected
                .as_ref()
                .is_some_and(|item| item.id == page.id);
            div()
                .id(format!("wiki-page-{}", page.id))
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(7.))
                .cursor_pointer()
                .when(selected, |item| {
                    item.bg(theme.accent_wash).text_color(theme.accent_text)
                })
                .when(!selected, |item| {
                    item.text_color(theme.text)
                        .hover(|style| style.bg(theme.hover))
                })
                .child(
                    div()
                        .text_size(ty::CONTROL)
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(page.title.clone()),
                )
                .child(
                    div()
                        .mt(px(3.))
                        .text_size(ty::CAPTION)
                        .text_color(theme.text_secondary)
                        .child(page.updated_at.to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.select(page.clone(), cx)))
        });
        let content = self.selected.clone().map(|page| {
            let answer = ui::answer_text::parse(&page.content);
            let no_citation: ui::answer_text::CiteHandler = std::rc::Rc::new(|_, _, _| {});
            ui::answer_text::render(
                ("wiki-content", page.id.as_u128() as u64),
                &answer,
                ui::answer_text::AnswerStyle::editorial(cx),
                no_citation,
                cx,
            )
        });
        h_flex()
            .size_full()
            .bg(theme.window)
            .child(
                v_flex()
                    .w(px(280.))
                    .flex_none()
                    .h_full()
                    .border_r_1()
                    .border_color(theme.separator)
                    .p(px(12.))
                    .gap(px(6.))
                    .children(pages),
            )
            .child(
                v_flex().flex_1().min_w_0().h_full().child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scrollbar()
                        .p(px(28.))
                        .child(
                            v_flex()
                                .w_full()
                                .max_w(px(860.))
                                .mx_auto()
                                .gap(px(16.))
                                .when_some(content, |view, content| view.child(content))
                                .when(self.selected.is_none(), |view| {
                                    view.child(ui::empty_state(
                                        Ico::FileText,
                                        getnotic_i18n::tr("Knowledge Wiki"),
                                        getnotic_i18n::tr(
                                            "Save answers from Ask to build your Wiki.",
                                        ),
                                        cx,
                                    ))
                                }),
                        ),
                ),
            )
            .into_any_element()
    }
}
