//! The main window: sidebar, toolbar (which doubles as the title bar) and the
//! current page. Mirrors `MainWindowView.swift`.

use crate::i18n::h_flex;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{TitleBar, WindowExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, FontWeight, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rgb,
};

use crate::auth::LoginPage;
use crate::pages::meetings::MeetingListKind;
use crate::pages::{
    Page, documents::DocumentsPage, meetings::MeetingsPage, settings::SettingsPage,
    wiki::WikiPageView,
};
use crate::state::{AppData, AskScope, BackgroundKind, LiveExit, RecordingState, Section};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico, echo};

fn confirm_leave_live_transcription(
    data: Entity<AppData>,
    target: LiveExit,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(getnotic_i18n::tr("Leave live transcription?"))
            .child(div().child(getnotic_i18n::tr(
                "Leaving will stop the current transcription.",
            )))
            .footer(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("leave-live-cancel")
                            .outline()
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("leave-live-confirm")
                            .danger()
                            .label(getnotic_i18n::tr("Leave"))
                            .on_click({
                                let data = data.clone();
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    data.update(cx, |data, cx| {
                                        if !data.recording.is_active() {
                                            data.finish_live_exit(target, cx);
                                        } else if data.leave_live_after_stop.is_none() {
                                            data.leave_live_after_stop = Some(target);
                                            data.stop_recording(cx);
                                        }
                                    });
                                }
                            }),
                    ),
            )
    });
}

pub struct Workspace {
    data: Entity<AppData>,
    meetings: Entity<MeetingsPage>,
    documents: Entity<DocumentsPage>,
    ask: Entity<crate::pages::ask::AskPage>,
    wiki: Entity<WikiPageView>,
    settings: Entity<SettingsPage>,
    downloads: Entity<crate::pages::link_download::LinkDownload>,
    live_transcription: Entity<crate::pages::live_transcription::LiveTranscriptionPage>,
    login: Entity<LoginPage>,
    sidebar_open: bool,
    login_open: bool,
    _subscriptions: Vec<Subscription>,
}
impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let documents = cx.new(|cx| DocumentsPage::new(window, cx));
        let meetings = cx.new(|cx| MeetingsPage::new(window, cx));
        let ask = cx.new(|cx| crate::pages::ask::AskPage::new(data.clone(), window, cx));
        let leave_live_subscription =
            cx.subscribe_in(&data, window, |this, _, event, window, cx| {
                if let crate::state::AppEvent::ConfirmLeaveLiveTranscription(target) = event {
                    confirm_leave_live_transcription(this.data.clone(), *target, window, cx);
                }
            });
        let login_subscription = cx.subscribe(&data, |this, _, event, cx| {
            if matches!(event, crate::state::AppEvent::ShowLogin) {
                this.login_open = true;
                this.login.update(cx, |login, cx| login.request_qr(cx));
                cx.notify();
            }
        });
        let subscriptions = vec![
            cx.observe(&ask, |_, _, cx| cx.notify()),
            cx.observe(&documents, |_, _, cx| cx.notify()),
            cx.observe(&meetings, |_, _, cx| cx.notify()),
            leave_live_subscription,
            cx.observe_in(&data, window, |this, _, window, cx| {
                if this.data.read(cx).auth_state == crate::state::AuthState::LoggedIn {
                    this.login_open = false;
                }
                if this.data.read(cx).section != Section::Settings
                    && this.documents.read(cx).is_showing_trash()
                {
                    this.documents
                        .update(cx, |documents, cx| documents.show_list(cx));
                }
                if let Some(document_id) =
                    this.data.update(cx, |data, _| data.document_focus.take())
                {
                    this.documents
                        .update(cx, |documents, cx| documents.open(document_id, window, cx));
                }
                cx.notify();
            }),
            login_subscription,
        ];
        Self {
            meetings,
            documents: documents.clone(),
            ask,
            wiki: cx.new(|cx| WikiPageView::new(data.clone(), window, cx)),
            settings: cx.new(|cx| SettingsPage::new(window, documents.clone(), cx)),
            downloads: cx
                .new(|cx| crate::pages::link_download::LinkDownload::new(data.clone(), window, cx)),
            live_transcription: cx.new(|cx| {
                crate::pages::live_transcription::LiveTranscriptionPage::new(
                    data.clone(),
                    window,
                    cx,
                )
            }),
            login: cx.new(|_| LoginPage::new()),
            data,
            sidebar_open: true,
            login_open: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn should_close(&mut self, cx: &mut Context<Self>) -> bool {
        let saved = self
            .documents
            .update(cx, |page, cx| page.save_before_window_close(cx));
        if !saved {
            self.data.update(cx, |data, cx| {
                data.section = Section::Documents;
                cx.notify();
            });
            return false;
        }
        if self.data.read(cx).settings.run_in_tray
            && crate::desktop::desktop(cx).is_some_and(|d| d.has_tray())
        {
            cx.set_activation_policy(gpui_kit::ActivationPolicy::Accessory);
        } else {
            cx.quit();
        }
        true
    }

    /// Title, leading controls, trailing controls and body of the current page.
    fn page_parts(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (
        SharedString,
        Option<AnyElement>,
        Option<AnyElement>,
        AnyElement,
    ) {
        fn parts<P: Page>(
            page: &Entity<P>,
            window: &mut Window,
            cx: &mut App,
        ) -> (
            SharedString,
            Option<AnyElement>,
            Option<AnyElement>,
            AnyElement,
        ) {
            let (title, leading, toolbar) = page.update(cx, |page, cx| {
                (
                    page.title(cx),
                    page.leading(window, cx),
                    page.toolbar(window, cx),
                )
            });
            (title, leading, toolbar, page.clone().into_any_element())
        }
        match section {
            Section::Meetings => parts(&self.meetings, window, cx),
            Section::Documents => parts(&self.documents, window, cx),
            Section::Ask => parts(&self.ask, window, cx),
            Section::Wiki => parts(&self.wiki, window, cx),
            Section::LiveTranscription => parts(&self.live_transcription, window, cx),
            Section::Settings => parts(&self.settings, window, cx),
            Section::Downloads => parts(&self.downloads, window, cx),
        }
    }

    /// EchoMind's sidebar: a header row under the window buttons, then the
    /// four fixed menu items.
    fn render_sidebar(&self, section: Section, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let e = echo::echo(cx);
        let documents = self.documents.clone();
        let meetings = self.meetings.clone();
        let settings = self.data.read(cx).settings.clone();
        let active_note_kind = if section == Section::LiveTranscription {
            if settings.model_source.is_official() {
                MeetingListKind::Official
            } else {
                MeetingListKind::Local
            }
        } else {
            meetings.read(cx).list_kind
        };
        let row = |id: &'static str, icon: Ico, tint: Hsla, label: &'static str, selected: bool| {
            h_flex()
                .id(id)
                .w_full()
                .min_h(px(40.))
                .px(px(12.))
                .gap(px(8.))
                .items_center()
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(ty::CONTROL)
                .when(selected, |this| {
                    this.text_color(e.accent).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |this| {
                    this.text_color(e.nav_text)
                        .font_weight(FontWeight::MEDIUM)
                        .hover(move |style| style.bg(e.nav_hover))
                })
                .child(ui::icon(icon, px(14.), tint))
                .child(label)
        };
        let navigate = |target: Section| {
            let data = self.data.clone();
            let documents = documents.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                if target == Section::Documents {
                    documents.update(cx, |page, cx| page.show_list(cx));
                }
                data.update(cx, |data, cx| {
                    data.meeting_focus = None;
                    data.document_focus = None;
                    if target == Section::Meetings {
                        data.meeting_list_requested = true;
                    }
                    data.navigate(target, cx);
                })
            }
        };
        v_flex()
            .w(metric::SIDEBAR_WIDTH)
            .flex_none()
            .h_full()
            .bg(e.sidebar)
            .border_r_1()
            .border_color(e.sidebar_border)
            .child(
                h_flex()
                    .id("sidebar-header")
                    .h(metric::TOOLBAR_HEIGHT)
                    .flex_none()
                    .px(px(20.))
                    .items_center()
                    .justify_end()
                    .border_b_1()
                    .border_color(e.sidebar_border)
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                    .child(
                        echo::icon_button("sidebar-collapse", Ico::PanelLeft, e.muted, &e)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = false;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .px(px(8.))
                    .py(px(12.))
                    .gap(px(4.))
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(4.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(e.muted)
                            .child(getnotic_i18n::tr("Feature menu")),
                    )
                    .children(
                        [
                            (
                                "sidebar-official-notes",
                                Ico::CloudUpload,
                                getnotic_i18n::tr("Official transcription"),
                                MeetingListKind::Official,
                            ),
                            (
                                "sidebar-local-notes",
                                Ico::HardDrive,
                                getnotic_i18n::tr("Local transcription"),
                                MeetingListKind::Local,
                            ),
                        ]
                        .into_iter()
                        .map(|(id, icon, label, kind)| {
                            let selected =
                                matches!(section, Section::Meetings | Section::LiveTranscription)
                                    && active_note_kind == kind;
                            let meetings = meetings.clone();
                            let navigate = navigate(Section::Meetings);
                            row(id, icon, e.secondary, label, selected).on_click(
                                move |event, window, cx| {
                                    meetings.update(cx, |page, cx| page.set_list_kind(kind, cx));
                                    navigate(event, window, cx);
                                },
                            )
                        }),
                    )
                    .child(
                        h_flex().w_full().child(
                            row(
                                "sidebar-documents",
                                Ico::FileText,
                                e.secondary,
                                getnotic_i18n::tr("Text notes"),
                                section == Section::Documents,
                            )
                            .w_auto()
                            .on_click(navigate(Section::Documents)),
                        ),
                    )
                    .child(
                        h_flex().w_full().child(
                            row(
                                "sidebar-downloads",
                                Ico::Download,
                                e.secondary,
                                getnotic_i18n::tr("Web Notes"),
                                section == Section::Downloads,
                            )
                            .w_auto()
                            .on_click(navigate(Section::Downloads)),
                        ),
                    )
                    .child(
                        h_flex().w_full().child(
                            row(
                                "sidebar-ask",
                                Ico::MessageSquare,
                                e.secondary,
                                getnotic_i18n::tr("Ask"),
                                section == Section::Ask,
                            )
                            .w_auto()
                            .on_click(navigate(Section::Ask)),
                        ),
                    )
                    .child(
                        h_flex().w_full().child(
                            row(
                                "sidebar-wiki",
                                Ico::FileText,
                                e.secondary,
                                getnotic_i18n::tr("Knowledge Graph"),
                                section == Section::Wiki,
                            )
                            .w_auto()
                            .on_click(navigate(Section::Wiki)),
                        ),
                    )
                    .child(
                        h_flex().w_full().child(
                            row(
                                "sidebar-settings",
                                Ico::Settings,
                                e.secondary,
                                getnotic_i18n::tr("Settings"),
                                section == Section::Settings,
                            )
                            .w_auto()
                            .on_click(navigate(Section::Settings)),
                        ),
                    ),
            )
            .child(div().flex_1())
            .child(self.render_sidebar_footer(cx))
    }

    fn render_sidebar_footer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let data = self.data.read(cx);
        let lb = cx.lb().clone();
        let recording = match &data.recording {
            RecordingState::Recording {
                meeting,
                elapsed_seconds,
                ..
            } => Some((meeting.display_title(), *elapsed_seconds)),
            _ => None,
        };
        let background = data.background.clone();

        v_flex()
            .p(px(10.))
            .gap(px(10.))
            .when_some(recording, |this, (_title, elapsed)| {
                let data_entity = self.data.clone();
                this.child(
                    ui::status_surface(lb.recording, cx)
                        .p(px(10.))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(ui::status_dot(lb.recording, px(8.)))
                                .child(
                                    div()
                                        .text_size(ty::SECONDARY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(lb.recording_text)
                                        .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                            "Recording",
                                        ))),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .text_size(ty::SECONDARY)
                                        .text_color(lb.recording_text)
                                        .child(getnotic_core::time::timer(elapsed)),
                                ),
                        )
                        .child(
                            div()
                                .id("sidebar-live")
                                .mt(px(6.))
                                .cursor_pointer()
                                .text_size(ty::SECONDARY)
                                .text_color(lb.recording_text)
                                .hover(|s| s.underline())
                                .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                    "Live Meeting Notes",
                                )))
                                .on_click(move |_, _, cx| {
                                    data_entity.update(cx, |data, cx| {
                                        data.navigate(Section::LiveTranscription, cx);
                                    })
                                }),
                        ),
                )
            })
            .when_some(background.first().cloned(), |this, first| {
                let more = background.len().saturating_sub(1);
                this.child(
                    ui::grouped_surface(cx)
                        .p(px(10.))
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .items_center()
                                .child(ui::icon(
                                    background_icon(first.kind),
                                    px(14.),
                                    lb.accent_text,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ty::SECONDARY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(lb.text)
                                        .child(first.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .text_size(ty::CAPTION)
                                .text_color(lb.text_secondary)
                                .child(first.detail.clone()),
                        )
                        .when_some(first.progress, |this, progress| {
                            this.child(progress_line(progress, lb.accent_fill, lb.chip_fill))
                        })
                        .when(more > 0, |this| {
                            this.child(
                                div()
                                    .mt(px(4.))
                                    .text_size(ty::CAPTION)
                                    .text_color(lb.text_secondary)
                                    .child(crate::ui::text::paragraph(getnotic_i18n::format(
                                        "+{more} more",
                                        &[("more", format!("{}", more))],
                                    ))),
                            )
                        }),
                )
            })
    }

    /// EchoMind's 56 px page header. It is also the window's title bar, so the
    /// empty parts move the window. With the sidebar collapsed it leaves room
    /// for the window buttons and shows the button that reopens it.
    fn render_toolbar(
        title: SharedString,
        leading: Option<AnyElement>,
        toolbar: Option<AnyElement>,
        expand: Option<AnyElement>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let e = echo::echo(cx);
        TitleBar::new()
            .window_controls(false)
            .h(metric::TOOLBAR_HEIGHT)
            .pl(px(24.))
            .bg(e.header)
            .border_color(e.border)
            .child(
                h_flex()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(14.))
                    .when_some(expand, |this, expand| {
                        this.child(
                            h_flex()
                                .h(px(20.))
                                .items_center()
                                .pr(px(8.))
                                .border_r_1()
                                .border_color(e.border)
                                .child(expand),
                        )
                    })
                    .child(match leading {
                        Some(leading) => h_flex()
                            .min_w_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(leading),
                        None => h_flex().child(
                            div()
                                // Keep the title clear of the centered meeting tabs.
                                .w(px(160.))
                                .max_w(px(160.))
                                .flex_none()
                                .min_w_0()
                                .overflow_hidden()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(e.text)
                                .truncate()
                                .child(title),
                        ),
                    }),
            )
            .child(
                h_flex()
                    .debug_selector(|| "page-tools".into())
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(12.))
                    .pr(px(24.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(toolbar),
            )
    }

    fn render_toast(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let toast = self.data.read(cx).toast.clone()?;
        let lb = cx.lb().clone();
        let (background, foreground): (Hsla, Hsla) = if lb.dark {
            (rgb(0xFFFFFF).into(), rgb(0x000000).into())
        } else {
            (rgb(0x000000).into(), rgb(0xFFFFFF).into())
        };
        let data = self.data.clone();
        Some(
            div()
                .absolute()
                .bottom(px(16.))
                .left_0()
                .right_0()
                .w_full()
                .flex()
                .justify_center()
                .px(px(12.))
                .child(
                    h_flex()
                        .gap(px(10.))
                        .items_center()
                        .max_w(px(656.))
                        .px(px(16.))
                        .py(px(11.))
                        .rounded(metric::GROUP_RADIUS)
                        .bg(background)
                        .border_1()
                        .border_color(foreground.opacity(0.2))
                        .shadow_md()
                        .child(ui::icon(
                            if toast.is_error {
                                Ico::TriangleAlert
                            } else {
                                Ico::CircleCheck
                            },
                            px(16.),
                            foreground,
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .max_w(px(580.))
                                .text_size(ty::SECONDARY)
                                .text_color(foreground)
                                .child(toast.message),
                        )
                        .child(
                            div()
                                .id("toast-dismiss")
                                .cursor_pointer()
                                .child(ui::icon(Ico::X, px(14.), foreground.opacity(0.7)))
                                .on_click(move |_, _, cx| {
                                    data.update(cx, |data, cx| data.dismiss_toast(cx))
                                }),
                        ),
                ),
        )
    }
}

// Overlay the top left so collapsing the sidebar never moves the window buttons.
fn window_buttons(
    window: &Window,
    close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_kit::Div {
    use gpui_kit::component::Icon;
    use gpui_kit::{Role, WindowControlArea as Area};

    let supported = window.window_controls();
    let button = |id: &'static str, label, color, icon: Ico, area| {
        div()
            .id(id)
            .debug_selector(|| id.into())
            .role(Role::Button)
            .aria_label(getnotic_i18n::tr(label))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .active(|s| s.opacity(0.7))
            // Native caption hit testing keeps Windows snap layouts and WM_CLOSE.
            .when(cfg!(target_os = "windows"), |this| {
                this.window_control_area(area)
            })
            .child(
                ui::status_dot(rgb(color).into(), px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .size(px(10.))
                            .opacity(0.)
                            .group_hover("window-buttons", |s| s.opacity(1.))
                            .child(Icon::new(icon).size(px(10.)).text_color(rgb(0x302015))),
                    ),
            )
    };
    let maximized = window.is_maximized();
    div()
        .absolute()
        .left(px(4.))
        .top(px(4.))
        .flex()
        .flex_row()
        .group("window-buttons")
        .occlude()
        .child(
            button("window-close", "Close", 0xff5f57, Ico::X, Area::Close)
                .when(!cfg!(target_os = "windows"), |this| this.on_click(close)),
        )
        .when(supported.minimize && window.is_minimizable(), |row| {
            row.child(
                button(
                    "window-minimize",
                    "Minimize",
                    0xffbd2e,
                    Ico::Minus,
                    Area::Min,
                )
                .when(!cfg!(target_os = "windows"), |this| {
                    this.on_click(|_, window, _| window.minimize_window())
                }),
            )
        })
        .when(supported.maximize && window.is_resizable(), |row| {
            row.child(
                button(
                    "window-maximize",
                    if maximized { "Restore" } else { "Maximize" },
                    0x28c840,
                    if maximized {
                        Ico::Minimize
                    } else {
                        Ico::Expand
                    },
                    Area::Max,
                )
                .when(!cfg!(target_os = "windows"), |this| {
                    this.on_click(|_, window, _| window.zoom_window())
                }),
            )
        })
}

#[cfg(test)]
#[gpui::test]
fn window_buttons_stay_top_left_and_block_titlebar_clicks(cx: &mut gpui::TestAppContext) {
    #[derive(Default)]
    struct Header {
        closed: bool,
    }

    impl Render for Header {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("drag-area")
                        .size_full()
                        .on_mouse_down(MouseButton::Left, |_, _, _| panic!("pressed title bar")),
                )
                .child(window_buttons(
                    window,
                    cx.listener(|this, _, _, _| this.closed = true),
                ))
        }
    }

    cx.update(|cx| gpui_kit::init(cx));
    let (header, view) = cx.add_window_view(|_, _| Header::default());
    for scale in [1., 2.] {
        view.simulate_scale_factor_change(scale);
        view.update(|window, cx| window.draw(cx).clear(cx));
        for (id, x, color) in [
            ("window-close", 16., 0xff5f57),
            ("window-minimize", 40., 0xffbd2e),
            ("window-maximize", 64., 0x28c840),
        ] {
            let bounds = view.debug_bounds(id).unwrap();
            assert_eq!(bounds.center(), gpui::point(px(x), px(16.)));
            assert_eq!(bounds.size, gpui::size(px(24.), px(24.)));
            view.update(|window, _| {
                let center = bounds.scale(window.scale_factor()).center();
                assert!(window.painted_quads().iter().any(|q| {
                    q.bounds.center() == center
                        && q.background.as_solid() == Some(rgb(color).into())
                }));
            });
        }
    }
    if !cfg!(target_os = "windows") {
        view.simulate_click(gpui::point(px(16.), px(16.)), Default::default());
        assert!(view.update(|_, cx| header.read(cx).closed));
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let section = self.data.read(cx).section;
        let (title, leading, toolbar, page) = self.page_parts(section, window, cx);
        let lb = cx.lb().clone();
        let login = self.login.clone();
        let toast = self.render_toast(cx);
        let sidebar_open = self.sidebar_open;
        // Some Linux compositors supply a system title bar even when we request client decorations.
        let custom_buttons = cfg!(target_os = "windows")
            || (cfg!(target_os = "linux")
                && matches!(
                    window.window_decorations(),
                    gpui_kit::Decorations::Client { .. }
                ));
        let expand = (!sidebar_open).then(|| {
            let e = echo::echo(cx);
            echo::icon_button("sidebar-expand", Ico::PanelLeft, e.muted, &e)
                .when(cfg!(target_os = "macos"), |this| this.ml(px(48.)))
                .when(custom_buttons, |this| this.ml(px(56.)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.sidebar_open = true;
                    cx.notify();
                }))
                .into_any_element()
        });
        let source = match section {
            Section::Documents => self
                .documents
                .read(cx)
                .selected_document_id()
                .map(|id| AskScope::Document(id.into())),
            Section::Meetings => self
                .meetings
                .read(cx)
                .selected_meeting_id()
                .map(AskScope::LocalMeeting),
            _ => None,
        };
        let side = self
            .ask
            .update(cx, |ask, _| ask.side_panel(source.as_ref()));
        let page = if let Some((expanded, width)) = side {
            let available = window.viewport_size().width
                - if sidebar_open {
                    metric::SIDEBAR_WIDTH
                } else {
                    px(0.)
                };
            let expanded = expanded || available < px(640.);
            h_flex()
                .size_full()
                .when(!expanded, |row| {
                    row.child(div().flex_1().min_w_0().h_full().child(page))
                })
                .child(
                    div()
                        .h_full()
                        .min_w_0()
                        .border_l_1()
                        .border_color(lb.separator)
                        .when(expanded, |panel| panel.flex_1())
                        .when(!expanded, |panel| {
                            panel.flex_none().w(px(width).min(available - px(280.)))
                        })
                        .child(self.ask.clone()),
                )
                .into_any_element()
        } else {
            page
        };

        h_flex()
            .size_full()
            .relative()
            .bg(lb.window)
            .text_color(lb.text)
            .font_family(crate::theme::FONT_FAMILY)
            .when(sidebar_open, |this| {
                this.child(self.render_sidebar(section, cx))
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(Self::render_toolbar(title, leading, toolbar, expand, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(page)
                            .children(toast),
                    ),
            )
            .when(custom_buttons, |this| {
                this.child(window_buttons(
                    window,
                    cx.listener(|this, _, window, cx| {
                        if this.should_close(cx) {
                            window.remove_window();
                        }
                    }),
                ))
            })
            .when(self.login_open, |this| {
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(lb.window.opacity(0.72))
                        .child(
                            div()
                                .relative()
                                .w(px(360.))
                                .h(px(420.))
                                .rounded(metric::GROUP_RADIUS)
                                .bg(lb.window)
                                .border_1()
                                .border_color(lb.group_stroke)
                                .shadow_lg()
                                .child(login)
                                .child(
                                    div().absolute().top(px(8.)).right(px(8.)).child(
                                        Button::new("workspace-login-close")
                                            .ghost()
                                            .label(getnotic_i18n::tr("Close"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.login_open = false;
                                                cx.notify();
                                            })),
                                    ),
                                ),
                        ),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
pub(crate) struct PageWithToolbar<P: Page> {
    page: Entity<P>,
    _subscription: Subscription,
}

#[cfg(test)]
impl<P: Page> PageWithToolbar<P> {
    pub(crate) fn new(page: Entity<P>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self {
            _subscription: cx.observe(&page, |_, _, cx| cx.notify()),
            page,
        })
    }
}

#[cfg(test)]
impl<P: Page> Render for PageWithToolbar<P> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.page.update(cx, |page, cx| {
            Workspace::render_toolbar(
                page.title(cx),
                page.leading(window, cx),
                page.toolbar(window, cx),
                None,
                cx,
            )
        });
        v_flex()
            .size_full()
            .child(bar)
            .child(div().flex_1().min_h_0().child(self.page.clone()))
    }
}

fn background_icon(kind: BackgroundKind) -> Ico {
    match kind {
        BackgroundKind::Meeting => Ico::AudioLines,
        BackgroundKind::Digest => Ico::FileText,
        BackgroundKind::Download => Ico::ArrowDown,
        BackgroundKind::Reindex => Ico::Search,
    }
}

fn progress_line(progress: f32, fill: Hsla, track: Hsla) -> impl IntoElement {
    div()
        .mt(px(6.))
        .h(px(4.))
        .w_full()
        .rounded_full()
        .bg(track)
        .child(
            div()
                .h_full()
                .rounded_full()
                .bg(fill)
                .w(gpui_kit::relative(progress.clamp(0.0, 1.0))),
        )
}
