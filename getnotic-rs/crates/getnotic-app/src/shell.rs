//! The main window: sidebar, toolbar (which doubles as the title bar) and the
//! current page. Mirrors `MainWindowView.swift`.

use crate::i18n::h_flex;
use getnotic_engine::LivePreviewState;
use gpui_kit::component::{TitleBar, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, ClickEvent, Context, Entity,
    FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    WindowControlArea, div, img, px,
};

use crate::auth::LoginPage;
use crate::pages::{
    Page, ask::AskPage, meetings::MeetingsPage, people::PeoplePage, projects::ProjectsPage,
    settings::SettingsPage,
};
use crate::state::{AppData, BackgroundKind, RecordingState, Section};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico, echo};

pub struct Workspace {
    data: Entity<AppData>,
    meetings: Entity<MeetingsPage>,
    people: Entity<PeoplePage>,
    projects: Entity<ProjectsPage>,
    ask: Entity<AskPage>,
    settings: Entity<SettingsPage>,
    live_transcription: Entity<crate::pages::live_transcription::LiveTranscriptionPage>,
    login: Entity<LoginPage>,
    sidebar_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let data = AppData::global(cx);
        let subscriptions = vec![cx.observe(&data, |_, _, cx| cx.notify())];
        Self {
            meetings: cx.new(|cx| MeetingsPage::new(window, cx)),
            people: cx.new(|cx| PeoplePage::new(window, cx)),
            projects: cx.new(|cx| ProjectsPage::new(window, cx)),
            ask: cx.new(|cx| AskPage::new(window, cx)),
            settings: cx.new(|cx| SettingsPage::new(window, cx)),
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
            _subscriptions: subscriptions,
        }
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
            Section::LiveTranscription => parts(&self.live_transcription, window, cx),
            Section::People => parts(&self.people, window, cx),
            Section::Projects => parts(&self.projects, window, cx),
            Section::Ask => parts(&self.ask, window, cx),
            Section::Settings => parts(&self.settings, window, cx),
        }
    }

    /// EchoMind's sidebar: a header row under the window buttons, then the
    /// four fixed menu items.
    fn render_sidebar(&self, section: Section, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let e = echo::echo(cx);
        let live = {
            let data = self.data.read(cx);
            data.recording.is_active() && data.live_preview.state != LivePreviewState::Paused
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
                    this.bg(e.nav_selected)
                        .text_color(e.text)
                        .font_weight(FontWeight::SEMIBOLD)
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
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                data.update(cx, |data, cx| {
                    data.meeting_focus = None;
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
                            .child("功能菜单"),
                    )
                    .child(
                        row(
                            "sidebar-live-transcription",
                            Ico::Radio,
                            if live { e.recording } else { e.secondary },
                            "实时转录",
                            section == Section::LiveTranscription,
                        )
                        .when(live, |this| {
                            this.child(div().flex_1()).child(
                                div()
                                    .size(px(8.))
                                    .rounded_full()
                                    .bg(e.recording)
                                    .with_animation(
                                        "sidebar-recording",
                                        Animation::new(std::time::Duration::from_millis(1000))
                                            .repeat(),
                                        |dot, delta| dot.opacity(1. - 0.75 * delta),
                                    ),
                            )
                        })
                        .on_click(navigate(Section::LiveTranscription)),
                    )
                    .child(
                        row(
                            "sidebar-meetings",
                            Ico::ListFilter,
                            e.secondary,
                            getnotic_i18n::tr("My notes"),
                            section == Section::Meetings,
                        )
                        .on_click(navigate(Section::Meetings)),
                    )
                    .child(
                        row(
                            "sidebar-settings",
                            Ico::Settings,
                            e.secondary,
                            "设置",
                            section == Section::Settings,
                        )
                        .on_click(navigate(Section::Settings)),
                    ),
            )
            .child(div().flex_1())
            .child(self.render_sidebar_footer(cx))
    }

    /// The app mark at the top of the sidebar; also a window drag handle.
    fn render_brand(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lb = cx.lb().clone();
        drag_region(
            h_flex()
                .id("sidebar-brand")
                .h(metric::TOOLBAR_HEIGHT)
                .px(px(18.))
                .gap(px(10.))
                .items_center()
                .flex_none()
                .child(img("brand/getnotic.svg").size(px(26.)).flex_none())
                .child(
                    v_flex()
                        .child(
                            div()
                                .text_size(ty::BODY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(lb.text)
                                .child("GetNotic"),
                        )
                        .child(
                            div()
                                .text_size(ty::SMALL)
                                .text_color(lb.text_secondary)
                                .child(crate::ui::text::paragraph(getnotic_i18n::tr(
                                    "Private work memory",
                                ))),
                        ),
                ),
        )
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
        let inference_label = data.inference_label.clone();
        let remote_hosts = data.remote_hosts.clone();
        let data_entity = self.data.clone();

        v_flex()
            .p(px(10.))
            .gap(px(10.))
            .when_some(recording, |this, (_title, elapsed)| {
                let data_entity = data_entity.clone();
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
                                        if let Some(meeting) = data.recording.meeting().cloned() {
                                            data.open_meeting(
                                                meeting.id,
                                                Default::default(),
                                                None,
                                                cx,
                                            );
                                        }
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
            // Where AI runs stays visible (PRIVACY.md), as one quiet line
            // instead of the storage card.
            .child(
                v_flex()
                    .px(px(6.))
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .items_center()
                            .child(ui::icon(Ico::ShieldCheck, px(12.), lb.text_tertiary))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ty::SMALL)
                                    .text_color(lb.text_tertiary)
                                    .child(inference_label),
                            )
                            .when(!remote_hosts.is_empty(), |this| {
                                this.child(ui::status_dot(lb.attention, px(5.)))
                            }),
                    )
                    .children(remote_hosts.into_iter().map(|host| {
                        div()
                            .pl(px(18.))
                            .truncate()
                            .text_size(ty::SMALL)
                            .text_color(lb.text_tertiary)
                            .child(host)
                    })),
            )
    }

    /// EchoMind's 56 px page header. It is also the window's title bar, so the
    /// empty parts move the window. With the sidebar collapsed it leaves room
    /// for the macOS window buttons and shows the button that reopens it.
    fn render_toolbar(
        &self,
        title: SharedString,
        leading: Option<AnyElement>,
        toolbar: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let e = echo::echo(cx);
        let collapsed = !self.sidebar_open;
        TitleBar::new()
            .h(metric::TOOLBAR_HEIGHT)
            .pl(px(24.))
            .bg(e.header)
            .border_color(e.border)
            .child(
                h_flex()
                    .h_full()
                    .items_center()
                    .gap(px(14.))
                    .when(collapsed, |this| {
                        this.child(
                            h_flex()
                                .h(px(20.))
                                .items_center()
                                .pr(px(8.))
                                .border_r_1()
                                .border_color(e.border)
                                // The macOS window buttons sit here (see `main.rs`).
                                .when(cfg!(target_os = "macos"), |this| this.pl(px(48.)))
                                .child(
                                    echo::icon_button(
                                        "sidebar-expand",
                                        Ico::PanelLeft,
                                        e.muted,
                                        &e,
                                    )
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.sidebar_open = true;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                    })
                    .child(match leading {
                        Some(leading) => h_flex()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(leading),
                        None => h_flex().child(
                            div()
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
        let tint = if toast.is_error {
            lb.attention_text
        } else {
            lb.success_text
        };
        let data = self.data.clone();
        Some(
            div().p(px(12.)).self_center().max_w(px(680.)).child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .max_w(px(656.))
                    .px(px(16.))
                    .py(px(11.))
                    .rounded(metric::GROUP_RADIUS)
                    .bg(lb.status_fill(tint))
                    .border_1()
                    .border_color(lb.status_stroke(tint))
                    .shadow_md()
                    .child(ui::icon(
                        if toast.is_error {
                            Ico::TriangleAlert
                        } else {
                            Ico::CircleCheck
                        },
                        px(16.),
                        tint,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(px(580.))
                            .text_size(ty::SECONDARY)
                            .text_color(lb.text)
                            .child(toast.message),
                    )
                    .child(
                        div()
                            .id("toast-dismiss")
                            .cursor_pointer()
                            .child(ui::icon(Ico::X, px(14.), lb.text_secondary))
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| data.dismiss_toast(cx))
                            }),
                    ),
            ),
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if matches!(
            self.data.read(cx).auth_state,
            crate::state::AuthState::LoggedOut
        ) {
            return self.login.clone().into_any_element();
        }
        let section = self.data.read(cx).section;
        let (title, leading, toolbar, page) = self.page_parts(section, window, cx);
        let lb = cx.lb().clone();
        let toast = self.render_toast(cx);
        let sidebar_open = self.sidebar_open;

        h_flex()
            .size_full()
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
                    .child(self.render_toolbar(title, leading, toolbar, cx))
                    .child(div().flex_1().min_h_0().relative().child(page))
                    .children(toast),
            )
            .into_any_element()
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

/// Lets an element move the window, like the title bar does.
pub fn drag_region<
    E: gpui_kit::StatefulInteractiveElement + gpui_kit::InteractiveElement + IntoElement,
>(
    element: E,
) -> E {
    let element = element.window_control_area(WindowControlArea::Drag);
    if cfg!(target_os = "linux") {
        element.on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
    } else {
        element
    }
}
