//! Folder navigation and dialogs shared by voice and text notes. Each page owns its storage.
use std::collections::HashSet;

use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, black, div, px, white,
};

use crate::theme::{metric, ty};
use crate::ui::{self, Ico};

fn folder_action_button(id: &'static str, icon: Ico, label: &'static str, cx: &App) -> Button {
    Button::new(id)
        .debug_selector(|| id.into())
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(white())
                .hover(black())
                .active(black()),
        )
        // GPUI blends a custom variant's idle fill with transparency.
        .bg(black())
        .small()
        .h(metric::CONTROL_HEIGHT)
        .rounded(metric::ROW_RADIUS)
        .icon(Icon::new(icon).text_color(white()))
        .label(label)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FolderView {
    Notes,
    Folders,
    Folder(String),
}

impl FolderView {
    pub fn compact_toolbar(&self, window: &Window) -> bool {
        // A folder title and its edit action need more room than the two tabs.
        let width = if self.id().is_some() {
            px(1000.)
        } else {
            px(800.)
        };
        window.viewport_size().width < metric::SIDEBAR_WIDTH + width
    }

    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Folder(id) => Some(id),
            _ => None,
        }
    }

    pub fn saved(id: String, open: bool) -> Self {
        if open {
            Self::Folder(id)
        } else {
            Self::Folders
        }
    }
}

#[derive(Clone)]
pub(super) struct NoteFolder {
    pub id: String,
    pub name: String,
    pub note_ids: HashSet<String>,
}

#[derive(Clone)]
pub(super) struct FolderNote {
    pub id: String,
    pub title: String,
}

pub(super) trait FolderPage: Sized + 'static {
    fn folders(&self) -> &[NoteFolder];
    fn folder_page(&mut self) -> &mut usize;
    fn folder_view(&self) -> &FolderView;
    fn select_folder_view(&mut self, view: FolderView, cx: &mut Context<Self>);
    fn folder_notes(&self, cx: &App) -> Vec<FolderNote>;
    fn require_folder_access(&self, _cx: &mut App) -> bool {
        true
    }
    fn folders_loading(&self) -> bool {
        false
    }
    fn save_folder(
        &mut self,
        id: Option<String>,
        name: String,
        add: Vec<String>,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()>;
    fn delete_folder(&mut self, id: String, cx: &mut Context<Self>) -> anyhow::Result<()>;
    fn save_folder_memberships(
        &mut self,
        note_id: String,
        add_folder_id: Option<String>,
        remove_folder_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()>;

    fn folder_memberships(
        &self,
        row_index: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = cx.entity();
        let echo = crate::ui::echo::echo(cx);
        let memberships = self
            .folders()
            .iter()
            .filter(|folder| folder.note_ids.contains(key))
            .enumerate()
            .map(|(index, folder)| {
                let id = folder.id.clone();
                let page = page.clone();
                Button::new(format!(
                    "meeting-folder-membership-{row_index}-{}",
                    folder.id
                ))
                .text()
                .debug_selector(|| format!("folder-link-{row_index}-{index}"))
                .xsmall()
                .max_w_full()
                .accessibility_label(folder.name.clone())
                .child(
                    div()
                        // GPUI needs a stateful label to apply hover styles during text layout.
                        .id("folder-link-label")
                        .text_color(echo.text)
                        .hover(|style| style.text_color(echo.accent).underline())
                        .child(folder.name.clone()),
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    page.update(cx, |page, cx| {
                        page.select_folder_view(FolderView::Folder(id.clone()), cx);
                    });
                })
            });
        h_flex()
            .min_w_0()
            .gap(px(6.))
            .flex_wrap()
            .children(memberships)
            .into_any_element()
    }

    fn history_tabs(&self, notes_label: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let selected_index = usize::from(*self.folder_view() != FolderView::Notes);
        let echo = crate::ui::echo::echo(cx);
        let active_bg = echo.card;
        let hover_bg = echo.nav_hover;
        h_flex()
            .id("meeting-history-tabs")
            .gap(px(4.))
            .items_center()
            .children(
                [notes_label, "Folders"]
                    .into_iter()
                    .enumerate()
                    .map(|(index, label)| {
                        let selected = index == selected_index;
                        let page = cx.entity();
                        let title = getnotic_i18n::tr(label);
                        Button::new(("meeting-history-tab", index))
                            .debug_selector(|| label.into())
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .color(cx.theme().transparent)
                                    .foreground(echo.text)
                                    .hover(hover_bg)
                                    .active(active_bg),
                            )
                            .h(metric::CONTROL_HEIGHT)
                            .px(px(10.))
                            .rounded(px(6.))
                            .selected(selected)
                            .toggled(selected)
                            .accessibility_label(title)
                            .child(
                                div()
                                    .text_size(ty::SECTION)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| {
                                    page.select_folder_view(
                                        if index == 1 {
                                            FolderView::Folders
                                        } else {
                                            FolderView::Notes
                                        },
                                        cx,
                                    );
                                });
                            })
                    }),
            )
            .into_any_element()
    }

    fn folder_heading(&self, notes_label: &'static str, cx: &mut Context<Self>) -> AnyElement {
        if let Some(id) = self.folder_view().id() {
            let selected_folder = self.folders().iter().find(|folder| folder.id == id);
            let back_page = cx.entity();
            h_flex()
                .min_w_0()
                .max_w(px(240.))
                .min_h(metric::CONTROL_HEIGHT)
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new("meeting-folder-back")
                        .debug_selector(|| "meeting-folder-back".into())
                        .ghost()
                        .size(metric::CONTROL_HEIGHT)
                        .accessibility_label(getnotic_i18n::tr("Folders"))
                        .child(Icon::new(Ico::ArrowLeft).size(px(16.)))
                        .on_click(move |_, _, cx| {
                            back_page.update(cx, |page, cx| {
                                page.select_folder_view(FolderView::Folders, cx);
                            });
                        }),
                )
                .when_some(selected_folder, |row, folder| {
                    row.child(
                        div()
                            .debug_selector(|| "current-folder-title".into())
                            .min_w_0()
                            .truncate()
                            .text_size(ty::SECTION)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::ui::echo::echo(cx).text)
                            .child(folder.name.clone()),
                    )
                })
                .into_any_element()
        } else {
            self.history_tabs(notes_label, cx)
        }
    }

    fn new_folder_button(id: &'static str, label: &'static str, cx: &App) -> Button {
        folder_action_button(id, Ico::Plus, label, cx)
    }

    fn folder_action(&self, cx: &mut Context<Self>) -> Option<Button> {
        let (button, folder) = match self.folder_view() {
            FolderView::Notes => return None,
            FolderView::Folders => (
                Self::new_folder_button(
                    "meeting-folder-create",
                    getnotic_i18n::tr("New folder"),
                    cx,
                ),
                None,
            ),
            FolderView::Folder(id) => {
                let folder = self.folders().iter().find(|folder| &folder.id == id)?;
                (
                    folder_action_button(
                        "meeting-folder-edit",
                        Ico::Pencil,
                        getnotic_i18n::tr("Edit folder"),
                        cx,
                    ),
                    Some(folder.clone()),
                )
            }
        };
        let page = cx.entity();
        Some(button.on_click(move |_, window, cx| {
            open_folder_name_dialog(page.clone(), folder.clone(), None, window, cx)
        }))
    }

    fn folder_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let total = self.folders().len();
        let count_cell = || div().flex_none().w(px(80.)).text_center();
        let actions_cell = || h_flex().flex_none().w(px(52.)).justify_center();
        let header = crate::ui::list_table::header_row(cx)
            .debug_selector(|| "folder-columns".into())
            .gap(px(12.))
            .child(div().flex_1().child(getnotic_i18n::tr("Folder name")))
            .child(count_cell().child(getnotic_i18n::tr("Note count")))
            .child(actions_cell().child(getnotic_i18n::tr("Actions")));
        let list = v_flex().flex_1().min_h_0().w_full().child(header);
        if total == 0 {
            return list
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .text_size(ty::SECONDARY)
                        .text_color(cx.theme().muted_foreground)
                        .child(ui::violet_icon(Ico::Folder).size(px(28.)))
                        .child(getnotic_i18n::tr(if self.folders_loading() {
                            "Loading folders…"
                        } else {
                            "No folders yet"
                        })),
                )
                .into_any_element();
        }
        let pagination =
            crate::ui::list_table::Pagination::with_page_size(self.folder_page(), total, 15);
        let folders = &self.folders()[pagination.range()];
        let page = cx.entity();
        let rows = folders.iter().enumerate().map(|(index, folder)| {
            let open_page = page.clone();
            let folder_id = folder.id.clone();
            let rename_page = page.clone();
            let rename_folder = folder.clone();
            let delete_page = page.clone();
            let delete_folder = folder.clone();
            let actions = crate::ui::list_table::more_actions_button(
                ("meeting-folder-actions", index),
                move |menu, _, _| {
                    let rename_page = rename_page.clone();
                    let rename_folder = rename_folder.clone();
                    let delete_page = delete_page.clone();
                    let delete_folder = delete_folder.clone();
                    menu.item(
                        PopupMenuItem::new(getnotic_i18n::tr("Edit folder"))
                            .icon(ui::violet_icon(Ico::Pencil))
                            .on_click(move |_, window, cx| {
                                open_folder_name_dialog(
                                    rename_page.clone(),
                                    Some(rename_folder.clone()),
                                    None,
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(getnotic_i18n::tr("Delete folder"))
                            .icon(ui::violet_icon(Ico::Trash))
                            .on_click(move |_, window, cx| {
                                open_delete_folder_dialog(
                                    delete_page.clone(),
                                    delete_folder.clone(),
                                    window,
                                    cx,
                                )
                            }),
                    )
                },
            );
            h_flex()
                .flex_1()
                .min_h(metric::CONTROL_HEIGHT)
                .px(px(24.))
                .items_center()
                .gap(px(12.))
                .when(index > 0, |this| {
                    crate::ui::list_table::row_divider(this, cx)
                })
                .child(
                    Button::new(("meeting-folder-open", index))
                        .debug_selector(|| format!("meeting-folder-open-{index}"))
                        .ghost()
                        .px_0()
                        .h(metric::CONTROL_HEIGHT)
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .text_color(crate::ui::echo::echo(cx).text)
                        .accessibility_label(folder.name.clone())
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap(px(8.))
                                .items_center()
                                .justify_start()
                                .child(ui::violet_icon(Ico::Folder).size(px(16.)))
                                .child(
                                    div()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(folder.name.clone()),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            open_page.update(cx, |page, cx| {
                                page.select_folder_view(FolderView::Folder(folder_id.clone()), cx);
                            });
                        }),
                )
                .child(
                    count_cell()
                        .text_size(ty::CAPTION)
                        .text_color(cx.theme().muted_foreground)
                        .child(getnotic_i18n::format(
                            if folder.note_ids.len() == 1 {
                                "{0} note"
                            } else {
                                "{0} notes"
                            },
                            &[("0", folder.note_ids.len().to_string())],
                        )),
                )
                .child(actions_cell().child(actions))
                .into_any_element()
        });
        list.child(pagination.rows("meeting-folder-list", rows.collect(), cx))
            .child(pagination.footer(None, cx, |page, target, _| *page.folder_page() = target))
            .into_any_element()
    }

    fn folder_membership_action(
        page: Entity<Self>,
        note: FolderNote,
        menu: PopupMenu,
    ) -> PopupMenu {
        menu.item(
            PopupMenuItem::new(getnotic_i18n::tr("Add to folder")).on_click(
                move |_, window, cx| {
                    open_add_to_folder_dialog(page.clone(), note.clone(), window, cx);
                },
            ),
        )
    }
}

fn open_add_to_folder_dialog<P: FolderPage>(
    page: Entity<P>,
    note: FolderNote,
    window: &mut Window,
    cx: &mut App,
) {
    let folders = page.read(cx).folders().to_vec();
    let dialog = cx.new(|_| AddToFolderDialog::new(page, note, folders));
    window.open_dialog(cx, move |modal, _, cx| {
        let state = dialog.read(cx);
        let unchanged = state.destination.is_none() && state.unchecked_folder_ids.is_empty();
        let save_dialog = dialog.clone();
        modal
            .w(px(420.))
            .title(
                div()
                    .text_size(ty::COLUMN_TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(getnotic_i18n::tr("Add to folder")),
            )
            .child(dialog.clone())
            .footer(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("meeting-folder-membership-cancel")
                            .outline()
                            .h(metric::CONTROL_HEIGHT)
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("meeting-folder-membership-save")
                            .debug_selector(|| "folder-membership-save".into())
                            .disabled(unchanged)
                            .primary()
                            .h(metric::CONTROL_HEIGHT)
                            .label(getnotic_i18n::tr("Save"))
                            .on_click(move |_, window, cx| {
                                save_dialog.update(cx, |dialog, cx| dialog.save(window, cx));
                            }),
                    ),
            )
    });
}

struct AddToFolderDialog<P: FolderPage> {
    page: Entity<P>,
    note: FolderNote,
    folders: Vec<NoteFolder>,
    existing_folder_ids: HashSet<String>,
    unchecked_folder_ids: HashSet<String>,
    destination: Option<String>,
    error: Option<SharedString>,
}

impl<P: FolderPage> AddToFolderDialog<P> {
    fn new(page: Entity<P>, note: FolderNote, folders: Vec<NoteFolder>) -> Self {
        let existing_folder_ids = folders
            .iter()
            .filter(|folder| folder.note_ids.contains(&note.id))
            .map(|folder| folder.id.clone())
            .collect();
        Self {
            page,
            note,
            folders,
            existing_folder_ids,
            unchecked_folder_ids: HashSet::new(),
            destination: None,
            error: None,
        }
    }

    fn folder_checked(&self, folder_id: &str) -> bool {
        if self.existing_folder_ids.contains(folder_id) {
            !self.unchecked_folder_ids.contains(folder_id)
        } else {
            self.destination.as_deref() == Some(folder_id)
        }
    }

    fn toggle_folder(&mut self, folder_id: &str, cx: &mut Context<Self>) {
        self.error = None;
        if self.existing_folder_ids.contains(folder_id) {
            if !self.unchecked_folder_ids.remove(folder_id) {
                self.unchecked_folder_ids.insert(folder_id.to_string());
            }
        } else if self.destination.as_deref() == Some(folder_id) {
            self.destination = None;
        } else {
            self.destination = Some(folder_id.to_string());
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.unchecked_folder_ids.is_empty() && self.destination.is_none() {
            return;
        }
        let result = self.page.update(cx, |page, cx| {
            page.save_folder_memberships(
                self.note.id.clone(),
                self.destination.clone(),
                self.unchecked_folder_ids.iter().cloned().collect(),
                cx,
            )
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(err) => {
                self.error = Some(err.to_string().into());
                cx.notify();
            }
        }
    }
}

impl<P: FolderPage> Render for AddToFolderDialog<P> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.clone();
        let note_id = self.note.id.clone();
        v_flex()
            .gap(px(12.))
            .child(
                div()
                    .text_size(ty::SECONDARY)
                    .font_weight(FontWeight::MEDIUM)
                    .truncate()
                    .child(self.note.title.clone()),
            )
            .child(
                h_flex().child(
                    folder_action_button(
                        "meeting-folder-membership-new",
                        Ico::Plus,
                        getnotic_i18n::tr("New folder"),
                        cx,
                    )
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        open_folder_name_dialog(
                            page.clone(),
                            None,
                            Some(note_id.clone()),
                            window,
                            cx,
                        );
                    }),
                ),
            )
            .child(
                v_flex()
                    .id("meeting-folder-membership-list")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .when(self.folders.is_empty(), |this| {
                        this.child(
                            div()
                                .py(px(10.))
                                .text_size(ty::SECONDARY)
                                .text_color(cx.theme().muted_foreground)
                                .child(getnotic_i18n::tr("No folders yet")),
                        )
                    })
                    .children(self.folders.iter().enumerate().map(|(index, folder)| {
                        let checked = self.folder_checked(&folder.id);
                        let label = folder.name.clone();
                        let folder_id = folder.id.clone();
                        let dialog = cx.entity();
                        let label_dialog = dialog.clone();
                        h_flex()
                            .w_full()
                            .min_h(metric::CONTROL_HEIGHT)
                            .px(px(8.))
                            .items_center()
                            .gap(px(8.))
                            .child(ui::violet_icon(Ico::Folder).size(px(16.)))
                            .child(
                                div()
                                    .id(format!("meeting-folder-membership-label-{folder_id}"))
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(ty::SECONDARY)
                                    .child(label.clone())
                                    .on_click({
                                        let folder_id = folder_id.clone();
                                        move |_, _, cx| {
                                            label_dialog.update(cx, |dialog, cx| {
                                                dialog.toggle_folder(&folder_id, cx);
                                            });
                                        }
                                    }),
                            )
                            .child(
                                Checkbox::new(format!("meeting-folder-membership-{folder_id}"))
                                    .debug_selector(|| format!("folder-choice-{index}"))
                                    .checked(checked)
                                    .accessibility_label(label)
                                    .on_click(move |_, _, cx| {
                                        dialog.update(cx, |dialog, cx| {
                                            dialog.toggle_folder(&folder_id, cx);
                                        });
                                    }),
                            )
                            .into_any_element()
                    })),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_color(cx.theme().danger).child(error))
            })
    }
}

fn open_folder_name_dialog<P: FolderPage>(
    page: Entity<P>,
    folder: Option<NoteFolder>,
    preselected: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    if !page.update(cx, |page, cx| page.require_folder_access(cx)) {
        return;
    }
    let (title, submit) = if folder.is_some() {
        ("Edit folder", "Save")
    } else {
        ("New folder", "Create")
    };
    let notes = page.read(cx).folder_notes(cx);
    let dialog = cx.new(|cx| FolderNameDialog::new(page, folder, preselected, notes, window, cx));
    let name = dialog.read(cx).name.clone();
    window.open_dialog(cx, move |modal, _, cx| {
        let empty = dialog.read(cx).name.read(cx).value().trim().is_empty();
        let save_dialog = dialog.clone();
        modal
            .w(px(420.))
            .title(
                div()
                    .debug_selector(|| title.into())
                    .text_size(ty::COLUMN_TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(getnotic_i18n::tr(title)),
            )
            .child(dialog.clone())
            .footer(
                h_flex()
                    .w_full()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("meeting-folder-cancel")
                            .debug_selector(|| "meeting-folder-cancel".into())
                            .outline()
                            .h(metric::CONTROL_HEIGHT)
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("meeting-folder-save")
                            .debug_selector(|| "meeting-folder-save".into())
                            .primary()
                            .disabled(empty)
                            .h(metric::CONTROL_HEIGHT)
                            .label(getnotic_i18n::tr(submit))
                            .on_click(move |_, window, cx| {
                                save_dialog.update(cx, |dialog, cx| dialog.save(window, cx));
                            }),
                    ),
            )
    });
    name.update(cx, |input, cx| input.focus(window, cx));
}

fn open_delete_folder_dialog<P: FolderPage>(
    page: Entity<P>,
    folder: NoteFolder,
    window: &mut Window,
    cx: &mut App,
) {
    window.open_dialog(cx, move |dialog, _, _| {
        let delete_page = page.clone();
        let id = folder.id.clone();
        dialog
            .title(getnotic_i18n::tr("Delete folder"))
            .child(
                v_flex()
                    .gap_3()
                    .child(getnotic_i18n::format(
                        "Delete folder {0}?",
                        &[("0", folder.name.clone())],
                    ))
                    .child(getnotic_i18n::tr(
                        "Notes in this folder will remain in all notes.",
                    )),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("meeting-folder-delete-cancel")
                            .outline()
                            .label(getnotic_i18n::tr("Cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("meeting-folder-delete-confirm")
                            .danger()
                            .label(getnotic_i18n::tr("Delete folder"))
                            .on_click(move |_, window, cx| {
                                if delete_page
                                    .update(cx, |page, cx| page.delete_folder(id.clone(), cx))
                                    .is_ok()
                                {
                                    window.close_dialog(cx);
                                }
                            }),
                    ),
            )
    });
}

struct FolderNameDialog<P: FolderPage> {
    page: Entity<P>,
    folder_id: Option<String>,
    notes: Vec<FolderNote>,
    original_ids: HashSet<String>,
    selected_ids: HashSet<String>,
    name: Entity<InputState>,
    search: Entity<InputState>,
    query: String,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl<P: FolderPage> FolderNameDialog<P> {
    fn new(
        page: Entity<P>,
        folder: Option<NoteFolder>,
        preselected: Option<String>,
        notes: Vec<FolderNote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let value = folder
            .as_ref()
            .map(|folder| folder.name.clone())
            .unwrap_or_default();
        let original_ids = folder
            .as_ref()
            .map(|folder| folder.note_ids.clone())
            .unwrap_or_default();
        let mut selected_ids = original_ids.clone();
        selected_ids.extend(preselected);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let search =
            cx.new(|cx| InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search notes")));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.error = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&search, window, |this, input, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = input.read(cx).value().trim().to_lowercase();
                    cx.notify();
                }
            }),
        ];
        Self {
            page,
            folder_id: folder.map(|folder| folder.id),
            notes,
            original_ids,
            selected_ids,
            name,
            search,
            query: String::new(),
            error: None,
            _subscriptions: subscriptions,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.error = Some(getnotic_i18n::tr("Folder name cannot be empty").into());
            cx.notify();
            return;
        }
        let add = self
            .selected_ids
            .difference(&self.original_ids)
            .cloned()
            .collect();
        let remove = self
            .original_ids
            .difference(&self.selected_ids)
            .cloned()
            .collect();
        let result = self.page.update(cx, |page, cx| {
            page.save_folder(self.folder_id.clone(), name, add, remove, cx)
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(err) => {
                self.error = Some(err.to_string().into());
                cx.notify();
            }
        }
    }
}

impl<P: FolderPage> Render for FolderNameDialog<P> {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let error = self.error.clone();
        let query = self.query.clone();
        let notes = self
            .notes
            .iter()
            .filter(|note| query.is_empty() || note.title.to_lowercase().contains(&query))
            .collect::<Vec<_>>();
        let no_matches = notes.is_empty();
        let empty_label = if query.is_empty() {
            "No notes yet"
        } else {
            "No matches"
        };
        v_flex()
            .gap(px(12.))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(ty::CONTROL)
                            .font_weight(FontWeight::MEDIUM)
                            .child(getnotic_i18n::tr("Folder name")),
                    )
                    .child(Input::new(&self.name)),
            )
            .child(
                div()
                    .text_size(ty::CONTROL)
                    .font_weight(FontWeight::MEDIUM)
                    .child(getnotic_i18n::format(
                        "Add notes ({0})",
                        &[("0", self.selected_ids.len().to_string())],
                    )),
            )
            .child(Input::new(&self.search))
            .child(
                v_flex()
                    .id("meeting-folder-note-picker")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .when(no_matches, |this| {
                        this.child(
                            div()
                                .py(px(10.))
                                .text_size(ty::SECONDARY)
                                .text_color(cx.theme().muted_foreground)
                                .child(getnotic_i18n::tr(empty_label)),
                        )
                    })
                    .children(notes.into_iter().enumerate().map(|(index, note)| {
                        let id = note.id.clone();
                        let checked = self.selected_ids.contains(&id);
                        let label = note.title.clone();
                        let dialog = cx.entity();
                        h_flex()
                            .w_full()
                            .min_h(metric::CONTROL_HEIGHT)
                            .px(px(8.))
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(ty::SECONDARY)
                                    .child(label.clone()),
                            )
                            .child(
                                Checkbox::new(format!("meeting-folder-note-{id}"))
                                    .debug_selector(|| format!("meeting-folder-note-{index}"))
                                    .checked(checked)
                                    .accessibility_label(label)
                                    .on_click(move |checked, _, cx| {
                                        dialog.update(cx, |this, cx| {
                                            if *checked {
                                                this.selected_ids.insert(id.clone());
                                            } else {
                                                this.selected_ids.remove(&id);
                                            }
                                            cx.notify();
                                        });
                                    }),
                            )
                            .into_any_element()
                    })),
            )
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .text_size(px(12.))
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
    }
}
