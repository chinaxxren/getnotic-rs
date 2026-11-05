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
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, ExternalPaths, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, relative,
};
use std::collections::HashMap;

use super::{Entry, MeetingsPage};
use crate::i18n::h_flex;
use crate::state::AppData;
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::echo::{self, Echo};
use crate::ui::{self, Ico};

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
                    .small()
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
            .child(echo::utilities(&self.data, cx))
            .into_any_element()
    }

    /// Finished meetings matching the search, newest first.
    fn history_meetings(&self) -> Vec<Meeting> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Meeting {
                    meeting,
                    live: false,
                } => Some((**meeting).clone()),
                _ => None,
            })
            .collect()
    }

    pub(super) fn render_history(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.load_remote_titles(cx);
        let e = echo::echo(cx);
        let mono: SharedString = cx.theme().mono_font_family.clone();
        let meetings = self.history_meetings();
        let total = meetings.len();
        let pages = total.div_ceil(PAGE_SIZE).max(1);
        let page = self.history_page.clamp(1, pages);
        let (loaded, importing) = {
            let data = self.data.read(cx);
            (data.meetings_loaded, data.importing.first().cloned())
        };

        let rows: Vec<AnyElement> = meetings
            .iter()
            .skip((page - 1) * PAGE_SIZE)
            .take(PAGE_SIZE)
            .enumerate()
            .map(|(ix, meeting)| self.render_history_row(ix, meeting, &e, mono.clone(), cx))
            .collect();

        let column = |width: f32, icon: Ico, label: &'static str| {
            h_flex()
                .w(relative(width))
                .gap(px(6.))
                .items_center()
                .child(ui::icon(icon, px(14.), e.muted))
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
            .child(column(8. / 12., Ico::FileText, getnotic_i18n::tr("Title")))
            .child(column(3. / 12., Ico::Calendar, "时间"))
            .child(div().flex_1().flex().justify_end().child("操作"));

        let body: AnyElement = if rows.is_empty() {
            let message = if !loaded {
                "正在读取我的笔记…"
            } else if self.query.is_empty() {
                "暂无我的笔记"
            } else {
                "未找到匹配的我的笔记"
            };
            v_flex()
                .h(px(256.))
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_size(px(12.))
                .text_color(e.muted)
                .child(ui::icon(Ico::FileText, px(32.), e.muted.opacity(0.6)))
                .child(message)
                .into_any_element()
        } else {
            v_flex()
                .id("history-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows)
                .into_any_element()
        };

        let chip_hover = e.nav_hover;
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
                    .child(format!(
                        "第 {page} / {pages} 页 · 每页 {PAGE_SIZE} 条 · 共 {total} 条记录"
                    )),
            )
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(step_button(
                        "history-prev",
                        "上一页",
                        Ico::ChevronLeft,
                        true,
                        page > 1,
                        page.saturating_sub(1),
                        &e,
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .px(px(4.))
                            .children((1..=pages).map(|n| {
                                let active = n == page;
                                div()
                                    .id(("history-page", n))
                                    .size(metric::CONTROL_HEIGHT)
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(mono.clone())
                                    .cursor_pointer()
                                    .when(active, |this| {
                                        this.bg(e.primary)
                                            .text_color(e.primary_text)
                                            .font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .when(!active, |this| {
                                        this.text_color(e.nav_text)
                                            .hover(move |style| style.bg(chip_hover))
                                    })
                                    .child(n.to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.history_page = n;
                                        cx.notify();
                                    }))
                            })),
                    )
                    .child(step_button(
                        "history-next",
                        "下一页",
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
        let title = history_title(meeting, self.remote_titles.as_ref());
        let date = meeting
            .started_at
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string();
        let stage = self.data.read(cx).processing.get(&id).cloned();
        let hover = echo::hex(if cx.lb().dark { 0x242428 } else { 0xF5F7FA });
        let accent = e.accent;
        let group = SharedString::from(format!("history-row-{ix}"));
        let data = self.data.clone();
        let menu_meeting = meeting.clone();
        let badge = stage.map(|stage| super::list::stage_badge(&stage, id, self.data.clone(), cx));

        h_flex()
            .id(("history-row", ix))
            .group(group.clone())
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
                    .w(relative(8. / 12.))
                    .min_w_0()
                    .pr(px(16.))
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .bg(accent.opacity(0.8)),
                    )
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
                div()
                    .w(relative(3. / 12.))
                    .text_size(px(11.5))
                    .font_family(mono)
                    .text_color(e.secondary)
                    .child(date),
            )
            .child(
                h_flex()
                    .flex_1()
                    .justify_end()
                    .gap(px(8.))
                    .items_center()
                    // The menu and badge act on their own, not as a row click.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(badge)
                    .child(
                        Button::new(("history-more", ix))
                            .ghost()
                            .xsmall()
                            .icon(Icon::new(Ico::Ellipsis))
                            .tooltip("更多操作")
                            .dropdown_menu(move |menu, _, _| {
                                let rename_data = data.clone();
                                let delete_data = data.clone();
                                let rename_meeting = menu_meeting.clone();
                                let delete_meeting = menu_meeting.clone();
                                menu.item(
                                    PopupMenuItem::new("修改名字")
                                        .icon(Icon::new(Ico::Pencil))
                                        .on_click(move |_, window, cx| {
                                            open_rename(
                                                rename_data.clone(),
                                                &rename_meeting,
                                                window,
                                                cx,
                                            )
                                        }),
                                )
                                .separator()
                                .item(
                                    PopupMenuItem::new("删除")
                                        .icon(Icon::new(Ico::Trash))
                                        .on_click(move |_, window, cx| {
                                            open_delete(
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

    fn load_remote_titles(&mut self, cx: &mut Context<Self>) {
        if self.remote_titles.is_some() || self.remote_titles_loading {
            return;
        }
        let Some(token) = getnotic_engine::secrets::getnotic_token() else {
            return;
        };
        self.remote_titles_loading = true;
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    getnotic_ai::getnotic_api::GetNoticApi::new(base, token)
                        .list_meetings()
                        .map(|meetings| {
                            meetings
                                .into_iter()
                                .map(|meeting| (meeting.id.to_string(), meeting.title))
                                .collect::<HashMap<_, _>>()
                        })
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.remote_titles = Some(result.unwrap_or_else(|err| {
                    log::warn!("could not load GetNotic meeting titles: {err:#}");
                    HashMap::new()
                }));
                this.remote_titles_loading = false;
                cx.notify();
            });
        })
        .detach();
    }
}

fn history_title(meeting: &Meeting, remote_titles: Option<&HashMap<String, String>>) -> String {
    match meeting.getnotic_meeting_id() {
        Some(id) => remote_titles
            .and_then(|titles| titles.get(&id))
            .map_or_else(|| "New Note".into(), |title| note_title(title)),
        None => note_title(&meeting.title),
    }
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
    use super::{history_title, note_title};
    use getnotic_core::Meeting;
    use std::collections::HashMap;

    #[test]
    fn history_prefers_api_title_and_defaults_missing_remote_title() {
        let mut meeting = Meeting::new("Local name", "Zoom", chrono::Utc::now(), "meeting");
        meeting.set_getnotic_meeting_id("42");
        let titles = HashMap::from([("42".into(), "Server title".into())]);

        assert_eq!(history_title(&meeting, Some(&titles)), "Server title");
        assert_eq!(history_title(&meeting, None), "New Note");
    }

    #[test]
    fn generated_recording_labels_are_shown_as_new_note() {
        assert_eq!(note_title("Recording at 02:31"), "New Note");
        assert_eq!(note_title("  "), "New Note");
        assert_eq!(note_title("Client planning"), "Client planning");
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
fn open_rename(data: Entity<AppData>, meeting: &Meeting, window: &mut Window, cx: &mut App) {
    let id = meeting.id;
    let current = meeting.display_title();
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder("输入新的会议名称...")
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
                    .child("修改会议名称"),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(e.secondary)
                            .child("会议名称 (文本)"),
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
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("rename-save")
                            .primary()
                            .label("保存")
                            .disabled(empty)
                            .on_click(move |_, window, cx| {
                                let title = save_input.read(cx).value().to_string();
                                save_data.update(cx, |data, cx| data.rename_meeting(id, title, cx));
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

/// 确认删除我的笔记？
fn open_delete(data: Entity<AppData>, meeting: &Meeting, window: &mut Window, cx: &mut App) {
    let id = meeting.id;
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
                                    .child("确认删除我的笔记？"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(e.secondary)
                                    .child(format!("确定要删除「{title}」吗？此操作无法撤销。")),
                            ),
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
                            .label("取消")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("history-delete-confirm")
                            .danger()
                            .label("确认删除")
                            .on_click(move |_, window, cx| {
                                data.update(cx, |data, cx| data.delete_meeting(id, cx));
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}
