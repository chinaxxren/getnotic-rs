//! The EchoMind meeting list (`MeetingHistoryPage.tsx`): a full-width table
//! of 标题 · 时间 · 操作, ten rows a page, with rename and delete dialogs.
//! Clicking a row opens the meeting.

use chrono::Local;
use getnotic_core::Meeting;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};

use super::{Entry, MeetingsPage};
use crate::i18n::h_flex;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::echo::{self, Echo};
use crate::ui::{self, Ico};
use uuid::Uuid;

const PAGE_SIZE: usize = 10;

impl MeetingsPage {
    /// Search, upload and the window utilities, right of the 我的笔记 title.
    pub(super) fn history_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let e = echo::echo(cx);
        let data = self.data.clone();
        let hover = e.primary_hover;
        h_flex()
            .gap(px(12.))
            .items_center()
            .child(
                Input::new(&self.search)
                    .w(px(192.))
                    .prefix(ui::icon(Ico::Search, px(14.), e.muted))
                    .cleanable(true),
            )
            .child(
                h_flex()
                    .id("meeting-upload-file")
                    .gap(px(6.))
                    .items_center()
                    .px(px(14.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(e.primary)
                    .text_color(e.primary_text)
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(ui::icon(Ico::CloudUpload, px(14.), e.primary_text))
                    .child(getnotic_i18n::tr("Upload File"))
                    .on_click(move |_, window, cx| {
                        super::list::choose_recordings(data.clone(), window, cx)
                    }),
            )
            .child(echo::utilities(&self.data, false, cx))
            .into_any_element()
    }

    /// The selected model source decides whether this list comes from the
    /// official server or the local library.
    fn history_meetings(&self) -> Vec<Meeting> {
        if self.model_source.is_official() {
            let query = self.query.to_lowercase();
            return self
                .remote_meetings
                .clone()
                .unwrap_or_default()
                .into_iter()
                .filter(|meeting| {
                    query.is_empty() || note_title(&meeting.title).to_lowercase().contains(&query)
                })
                .collect();
        }
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Meeting {
                    meeting,
                    live: false,
                } if is_nonofficial(meeting) => Some((**meeting).clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn render_history(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.model_source.is_official() {
            self.load_remote_meetings(cx);
        }
        let e = echo::echo(cx);
        let mono: SharedString = cx.theme().mono_font_family.clone();
        let meetings = self.history_meetings();
        let total = meetings.len();
        let pages = total.div_ceil(PAGE_SIZE).max(1);
        let page = self.history_page.clamp(1, pages);
        let (loaded, importing) = {
            let data = self.data.read(cx);
            (
                if self.model_source.is_official() {
                    self.remote_meetings.is_some()
                } else {
                    data.meetings_loaded
                },
                data.importing.first().cloned(),
            )
        };

        let mut rows: Vec<AnyElement> = meetings
            .iter()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
            .enumerate()
            .map(|(ix, meeting)| self.render_history_row(ix, meeting, &e, mono.clone(), cx))
            .collect();
        let row_count = rows.len();
        if row_count > 0 {
            rows.extend((row_count..PAGE_SIZE).map(|ix| {
                h_flex()
                    .id(("history-row-empty", ix))
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(ix > 0, |this| {
                        this.border_t_1().border_color(e.border.opacity(0.6))
                    })
                    .into_any_element()
            }));
        }

        let column = |width: f32, label: &'static str| {
            h_flex()
                .w(relative(width))
                .flex_none()
                .items_center()
                .child(label)
        };
        let header = h_flex()
            .flex_none()
            .px(px(24.))
            .py(px(12.))
            .border_b_1()
            .border_color(e.border)
            .bg(e.header)
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(e.secondary)
            .child(column(5. / 10., getnotic_i18n::tr("Title")))
            .child(
                h_flex()
                    .w(relative(3. / 10.))
                    .flex_none()
                    .justify_center()
                    .child(getnotic_i18n::tr("Time")),
            )
            .child(
                div()
                    .w(relative(2. / 10.))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .child(getnotic_i18n::tr("Actions")),
            );

        let body: AnyElement = if rows.is_empty() {
            let message =
                if self.remote_meetings_error.is_some() && self.model_source.is_official() {
                    self.remote_meetings_error.as_deref().unwrap_or_default()
                } else if !loaded {
                    if self.model_source.is_official() {
                        getnotic_i18n::tr("Loading official meetings\u{2026}")
                    } else {
                        getnotic_i18n::tr("Loading my notes\u{2026}")
                    }
                } else if self.query.is_empty() {
                    getnotic_i18n::tr("No notes yet")
                } else {
                    getnotic_i18n::tr("No matching notes found")
                }
                .to_string();
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(e.muted)
                .child(ui::icon(Ico::FileText, px(32.), e.muted.opacity(0.6)))
                .child(message)
                .when(
                    self.model_source.is_official() && self.remote_meetings_error.is_some(),
                    |this| {
                        this.child(
                            Button::new("history-retry-official")
                                .outline()
                                .small()
                                .label(getnotic_i18n::tr("Retry"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.remote_meetings = None;
                                    this.remote_meetings_error = None;
                                    this.load_remote_meetings(cx);
                                    cx.notify();
                                })),
                        )
                    },
                )
                .into_any_element()
        } else {
            v_flex()
                .id("history-rows")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element()
        };

        let footer = h_flex()
            .flex_none()
            .h(px(48.))
            .px(px(24.))
            .items_center()
            .justify_between()
            .border_t_1()
            .border_color(e.border)
            .bg(e.header)
            .text_size(px(12.))
            .child(
                div()
                    .font_family(mono.clone())
                    .text_color(e.secondary)
                    .child(getnotic_i18n::format(
                        "Page {page} / {pages} · {per_page} per page · {total} records",
                        &[
                            ("page", page.to_string()),
                            ("pages", pages.to_string()),
                            ("per_page", PAGE_SIZE.to_string()),
                            ("total", total.to_string()),
                        ],
                    )),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(step_button(
                        "history-prev",
                        getnotic_i18n::tr("Previous page"),
                        Ico::ChevronLeft,
                        true,
                        page > 1,
                        page.saturating_sub(1),
                        &e,
                        cx,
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
                                .font_family(mono.clone())
                                .bg(e.primary)
                                .text_color(e.primary_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(page.to_string()),
                        ),
                    )
                    .child(step_button(
                        "history-next",
                        getnotic_i18n::tr("Next page"),
                        Ico::ChevronRight,
                        false,
                        page < pages,
                        page + 1,
                        &e,
                        cx,
                    )),
            );

        let drop_target = e.accent;
        let drop_data = self.data.clone();
        v_flex()
            .id("meetings-history")
            .size_full()
            .bg(e.page)
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(drop_target.opacity(0.06)))
            .on_drop(move |paths: &ExternalPaths, _, cx| {
                let files: Vec<_> = paths
                    .paths()
                    .iter()
                    .filter(|p| getnotic_core::import::is_importable(p))
                    .cloned()
                    .collect();
                drop_data.update(cx, |data, cx| data.import_recordings(files, cx));
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(px(1024.))
                    .mx_auto()
                    .px(px(32.))
                    .py(px(24.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(e.border)
                            .bg(e.card)
                            .overflow_hidden()
                            .child(header)
                            .when_some(importing, |this, name| {
                                this.child(
                                    h_flex()
                                        .flex_none()
                                        .gap(px(8.))
                                        .px(px(24.))
                                        .py(px(10.))
                                        .items_center()
                                        .border_b_1()
                                        .border_color(e.border)
                                        .text_size(px(12.))
                                        .text_color(e.secondary)
                                        .child(Spinner::new().xsmall())
                                        .child(
                                            getnotic_i18n::tr("Importing %@…")
                                                .replacen("%@", &name, 1),
                                        ),
                                )
                            })
                            .child(body)
                            .child(footer),
                    ),
            )
            .into_any_element()
    }

    fn render_history_row(
        &mut self,
        ix: usize,
        meeting: &Meeting,
        e: &Echo,
        mono: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = meeting.id;
        let title = history_title(meeting);
        let date = self.history_date(meeting);
        let hover = echo::hex(if cx.lb().dark { 0x242428 } else { 0xF5F7FA });
        let accent = e.accent;
        let group = SharedString::from(format!("history-row-{ix}"));
        let data = self.data.clone();
        let page = cx.entity();
        let menu_meeting = meeting.clone();
        h_flex()
            .id(("history-row", ix))
            .group(group.clone())
            .flex_1()
            .min_h_0()
            .w_full()
            .px(px(24.))
            .py(px(14.))
            .items_center()
            .text_size(px(12.))
            .cursor_pointer()
            .when(ix > 0, |this| {
                this.border_t_1().border_color(e.border.opacity(0.6))
            })
            .hover(move |style| style.bg(hover))
            .child(
                h_flex()
                    .w(relative(5. / 10.))
                    .flex_none()
                    .min_w_0()
                    .pr(px(16.))
                    .items_center()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.text)
                            .group_hover(group, move |style| style.text_color(accent))
                            .child(title),
                    ),
            )
            .child(
                h_flex()
                    .w(relative(3. / 10.))
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_family(mono)
                    .text_color(e.secondary)
                    .child(date),
            )
            .child(
                h_flex()
                    .w(relative(2. / 10.))
                    .flex_none()
                    .justify_end()
                    .gap(px(8.))
                    .items_center()
                    // The menu acts on its own, not as a row click.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(("history-more", ix))
                            .ghost()
                            .xsmall()
                            .icon(ui::violet_icon(Ico::Ellipsis))
                            .tooltip(getnotic_i18n::tr("More actions"))
                            .dropdown_menu(move |menu, _, _| {
                                let rename_data = data.clone();
                                let delete_data = data.clone();
                                let rename_page = page.clone();
                                let delete_page = page.clone();
                                let rename_meeting = menu_meeting.clone();
                                let delete_meeting = menu_meeting.clone();
                                menu.item(
                                    PopupMenuItem::new(getnotic_i18n::tr("Rename"))
                                        .icon(ui::violet_icon(Ico::Pencil))
                                        .on_click(move |_, window, cx| {
                                            open_rename(
                                                rename_page.clone(),
                                                rename_data.clone(),
                                                &rename_meeting,
                                                window,
                                                cx,
                                            )
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new(getnotic_i18n::tr("Delete"))
                                        .icon(ui::violet_icon(Ico::Trash))
                                        .on_click(move |_, window, cx| {
                                            open_delete(
                                                delete_page.clone(),
                                                delete_data.clone(),
                                                &delete_meeting,
                                                window,
                                                cx,
                                            )
                                        }),
                                )
                            }),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.select(id, window, cx)))
            .into_any_element()
    }

    fn history_date(&self, meeting: &Meeting) -> String {
        meeting
            .started_at
            .with_timezone(&Local)
            .format_localized("%m-%d %A, %H:%M", getnotic_i18n::date_locale())
            .to_string()
    }

    fn load_remote_meetings(&mut self, cx: &mut Context<Self>) {
        if self.remote_meetings.is_some()
            || self.remote_meetings_loading
            || self.remote_meetings_error.is_some()
        {
            return;
        }
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            self.remote_meetings_error =
                Some(getnotic_i18n::tr("Sign in to view official meetings").into());
            return;
        };
        self.remote_meetings_loading = true;
        self.remote_meetings_error = None;
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_ai::getnotic_api::GetNoticApi::new(base, token).list_meetings()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.remote_meetings = Some(match result {
                    Ok(meetings) => {
                        let local = this.data.read(cx).meetings.clone();
                        meetings
                            .into_iter()
                            .map(|meeting| {
                                remote_meeting(
                                    meeting.id,
                                    meeting.title,
                                    meeting.created_at,
                                    &local,
                                )
                            })
                            .collect()
                    }
                    Err(err) => {
                        log::warn!("could not load official meetings: {err:#}");
                        this.remote_meetings_error =
                            Some(getnotic_i18n::tr("Could not load official meetings. Check your network or sign-in status.").into());
                        this.remote_meetings_loading = false;
                        cx.notify();
                        return;
                    }
                });
                this.remote_meetings_loading = false;
                cx.notify();
            });
        })
        .detach();
    }
}

fn remote_meeting(
    id: String,
    title: String,
    created_at: Option<i64>,
    local: &[Meeting],
) -> Meeting {
    let started_at = created_at
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .unwrap_or_else(chrono::Utc::now);
    if let Some(mut meeting) = local
        .iter()
        .find(|meeting| meeting.getnotic_meeting_id().as_deref() == Some(id.as_str()))
        .cloned()
    {
        meeting.title = note_title(&title);
        meeting.started_at = started_at;
        return meeting;
    }
    let id_hash = getnotic_core::ids::fnv1a64(&id) as u128;
    let namespace_hash = getnotic_core::ids::fnv1a64(&format!("getnotic-official:{id}")) as u128;
    let local_id = Uuid::from_u128(namespace_hash << 64 | id_hash);
    let mut meeting = Meeting::new(
        &note_title(&title),
        "GetNotic",
        started_at,
        &format!("meetings/official/{local_id}"),
    );
    meeting.id = local_id;
    meeting.ended_at = Some(meeting.started_at);
    meeting.set_getnotic_meeting_id(&id);
    meeting
}

fn is_nonofficial(meeting: &Meeting) -> bool {
    meeting.getnotic_meeting_id().is_none()
}

fn history_title(meeting: &Meeting) -> String {
    note_title(&meeting.title)
}

fn note_title(title: &str) -> String {
    let trimmed = title.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty()
        || [
            "meeting",
            "manual recording",
            "recording",
            "untitled meeting",
        ]
        .contains(&lower.as_str())
        || lower.starts_with("recording at ")
        || lower.starts_with("meeting ")
    {
        "New Note".into()
    } else {
        title.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::{history_title, is_nonofficial, note_title, remote_meeting};
    use getnotic_core::Meeting;
    #[test]
    fn official_meeting_uses_the_server_title_and_id() {
        let meeting = remote_meeting("42".into(), "Server title".into(), None, &[]);
        assert_eq!(history_title(&meeting), "Server title");
        assert_eq!(meeting.getnotic_meeting_id().as_deref(), Some("42"));
    }

    #[test]
    fn official_meeting_without_a_title_defaults_to_new_note() {
        let meeting = remote_meeting("42".into(), "  ".into(), None, &[]);
        assert_eq!(history_title(&meeting), "New Note");
        assert!(!is_nonofficial(&meeting));
        assert_eq!(
            meeting.id,
            remote_meeting("42".into(), "Other title".into(), None, &[]).id
        );
    }

    #[test]
    fn local_database_meetings_without_server_ids_are_nonofficial() {
        let meeting = Meeting::new("Local", "Zoom", chrono::Utc::now(), "meeting");
        assert!(is_nonofficial(&meeting));
    }

    #[test]
    fn server_meeting_uses_existing_local_identity_when_available() {
        let mut local = Meeting::new("Local title", "Zoom", chrono::Utc::now(), "meeting");
        local.set_getnotic_meeting_id("42");
        let official = remote_meeting("42".into(), "Server title".into(), None, &[local.clone()]);
        assert_eq!(official.id, local.id);
        assert_eq!(official.relative_path, local.relative_path);
        assert_eq!(history_title(&official), "Server title");
    }

    #[test]
    fn generated_recording_labels_are_shown_as_new_note() {
        assert_eq!(note_title("Recording at 02:31"), "New Note");
        assert_eq!(note_title("  "), "New Note");
        assert_eq!(note_title("Client planning"), "Client planning");
    }

    #[test]
    fn official_meeting_uses_api_start_time_in_unix_seconds() {
        let meeting = remote_meeting("42".into(), "Server title".into(), Some(1793804554), &[]);
        assert_eq!(meeting.started_at.timestamp(), 1793804554);
    }

    #[test]
    fn official_meeting_uses_api_created_at_for_the_web_date_column() {
        let meeting = remote_meeting("42".into(), "Server title".into(), Some(1793804554), &[]);
        assert_eq!(meeting.started_at.timestamp(), 1793804554);
    }
}

/// 上一页 / 下一页.
#[allow(clippy::too_many_arguments)]
fn step_button(
    id: &'static str,
    label: &'static str,
    icon: Ico,
    leading: bool,
    enabled: bool,
    target: usize,
    e: &Echo,
    cx: &mut Context<MeetingsPage>,
) -> AnyElement {
    let hover = e.nav_hover;
    let color = e.control_text;
    h_flex()
        .id(id)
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
        .when(leading, |this| this.child(ui::icon(icon, px(14.), color)))
        .child(label)
        .when(!leading, |this| this.child(ui::icon(icon, px(14.), color)))
        .when(!enabled, |this| this.opacity(0.4))
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.history_page = target;
                    cx.notify();
                }))
        })
        .into_any_element()
}

/// 修改会议名称.
fn open_rename(
    page: Entity<MeetingsPage>,
    data: Entity<AppData>,
    meeting: &Meeting,
    window: &mut Window,
    cx: &mut App,
) {
    let id = meeting.id;
    let server_id = meeting.getnotic_meeting_id();
    let current = meeting.display_title();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(crate::i18n::placeholder(
                "Enter a new meeting name…",
                window,
                cx,
            ))
            .default_value(current)
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        let e = echo::echo(cx);
        let empty = input.read(cx).value().trim().is_empty();
        let save_input = input.clone();
        let save_data = data.clone();
        dialog
            .w(px(448.))
            .title(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(e.text)
                    .child(ui::icon(Ico::Pencil, px(16.), e.accent))
                    .child(getnotic_i18n::tr("Rename meeting")),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.secondary)
                            .child(getnotic_i18n::tr("Meeting name (text)")),
                    )
                    .child(Input::new(&input)),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("rename-cancel")
                            .ghost()
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("rename-save")
                            .primary()
                            .label(getnotic_i18n::tr("Save"))
                            .disabled(empty)
                            .on_click({
                                let server_id = server_id.clone();
                                let page = page.clone();
                                move |_, window, cx| {
                                    let title = save_input.read(cx).value().to_string();
                                    if let Some(server_id) = server_id.clone() {
                                        if let Some(token) =
                                            getnotic_engine::secrets::getnotic_token()
                                        {
                                            let base =
                                                getnotic_core::config::Config::global().base_url();
                                            let page = page.clone();
                                            cx.spawn(async move |cx| {
                                                let result = cx
                                                    .background_spawn(async move {
                                                        getnotic_ai::getnotic_api::GetNoticApi::new(
                                                            base, token,
                                                        )
                                                        .rename_meeting(&server_id, &title)
                                                    })
                                                    .await;
                                                match result {
                                                    Ok(()) => {
                                                        let _ = page.update(cx, |page, cx| {
                                                            if page.selected == Some(id) {
                                                                page.selected = None;
                                                                page.selection.clear();
                                                                page.selection_anchor = None;
                                                                page.doc = None;
                                                                page.doc_loading = false;
                                                            }
                                                            page.remote_meetings = None;
                                                            page.remote_meetings_error = None;
                                                            page.load_remote_meetings(cx);
                                                            cx.notify();
                                                        });
                                                    }
                                                    Err(err) => log::warn!(
                                                        "could not rename official meeting: {err:#}"
                                                    ),
                                                }
                                            })
                                            .detach();
                                        }
                                    } else {
                                        save_data.update(cx, |data, cx| {
                                            data.rename_meeting(id, title, cx)
                                        });
                                    }
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}

/// 确认删除我的笔记？
pub(crate) fn open_delete(
    page: Entity<MeetingsPage>,
    data: Entity<AppData>,
    meeting: &Meeting,
    window: &mut Window,
    cx: &mut App,
) {
    let id = meeting.id;
    let server_id = meeting.getnotic_meeting_id();
    let title = meeting.display_title();
    window.open_dialog(cx, move |dialog, _, cx| {
        let e = echo::echo(cx);
        let red = echo::hex(0xDC2626);
        let data = data.clone();
        dialog
            .w(px(384.))
            .close_button(false)
            .child(
                h_flex()
                    .items_start()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(36.))
                            .rounded_full()
                            .bg(red.opacity(0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(ui::icon(Ico::TriangleAlert, px(20.), red)),
                    )
                    .child(
                        v_flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(e.text)
                                    .child(getnotic_i18n::tr("Delete my notes?")),
                            )
                            .child(div().text_size(px(12.)).text_color(e.secondary).child(
                                getnotic_i18n::format(
                                    "Delete “{title}”? This cannot be undone.",
                                    &[("title", title.clone())],
                                ),
                            )),
                    ),
            )
            .footer(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("history-delete-cancel")
                            .ghost()
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("history-delete-confirm")
                            .danger()
                            .label(getnotic_i18n::tr("Confirm delete"))
                            .on_click({
                                let server_id = server_id.clone();
                                let page = page.clone();
                                move |_, window, cx| {
                                    if let Some(server_id) = server_id.clone() {
                                        if let Some(token) =
                                            getnotic_engine::secrets::getnotic_token()
                                        {
                                            let base =
                                                getnotic_core::config::Config::global().base_url();
                                            let page = page.clone();
                                            cx.spawn(async move |cx| {
                                                let result = cx
                                                    .background_spawn(async move {
                                                        getnotic_ai::getnotic_api::GetNoticApi::new(
                                                            base, token,
                                                        )
                                                        .delete_meeting(&server_id)
                                                    })
                                                    .await;
                                                match result {
                                                    Ok(()) => {
                                                        let _ = page.update(cx, |page, cx| {
                                                            page.remote_meetings = None;
                                                            page.remote_meetings_error = None;
                                                            page.load_remote_meetings(cx);
                                                            cx.notify();
                                                        });
                                                    }
                                                    Err(err) => log::warn!(
                                                        "could not delete official meeting: {err:#}"
                                                    ),
                                                }
                                            })
                                            .detach();
                                        }
                                    } else {
                                        data.update(cx, |data, cx| data.delete_meeting(id, cx));
                                    }
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}
