use super::{MeetingListKind, MeetingsPage};
use crate::pages::folders::{FolderNote, FolderPage, FolderView, NoteFolder};
use getnotic_core::{Meeting, MeetingFolder};
use gpui_kit::component::button::Button;
use gpui_kit::{App, AppContext as _, Context};

impl From<MeetingFolder> for NoteFolder {
    fn from(folder: MeetingFolder) -> Self {
        Self {
            id: folder.id,
            name: folder.name,
            note_ids: folder.meeting_ids.into_iter().collect(),
        }
    }
}

impl MeetingsPage {
    pub(super) fn load_folders(&mut self, cx: &mut Context<Self>) {
        if self.folders.is_some() || self.folders_loading {
            return;
        }
        let kind = self.list_kind;
        let token = (kind == MeetingListKind::Official)
            .then(getnotic_engine::secrets::getnotic_token)
            .flatten();
        if kind == MeetingListKind::Official && token.is_none() {
            self.folders = Some(Vec::new());
            return;
        }
        self.folders_loading = true;
        let library = self.data.read(cx).library.clone();
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result: anyhow::Result<Vec<NoteFolder>> = cx
                .background_spawn(async move {
                    if kind == MeetingListKind::Local {
                        library
                            .list_meeting_folders()
                            .map(|folders| folders.into_iter().map(NoteFolder::from).collect())
                    } else {
                        getnotic_ai::getnotic_api::GetNoticApi::new(base, token.unwrap())
                            .list_note_folders()
                            .map(|folders| {
                                folders
                                    .into_iter()
                                    .map(|folder| NoteFolder {
                                        id: folder.id,
                                        name: folder.name,
                                        note_ids: folder
                                            .notes
                                            .into_iter()
                                            .map(|note| note.id)
                                            .collect(),
                                    })
                                    .collect()
                            })
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.list_kind != kind {
                    return;
                }
                this.folders_loading = false;
                match result {
                    Ok(folders) => {
                        if this.folder_view.id().is_some_and(|selected| {
                            !folders.iter().any(|folder| folder.id == selected)
                        }) {
                            this.folder_view = FolderView::Folders;
                        }
                        this.folders = Some(folders);
                    }
                    Err(error) => {
                        log::warn!("could not load meeting folders: {error:#}");
                        this.folders = Some(Vec::new());
                        this.data.update(cx, |data, cx| {
                            data.show_error(getnotic_i18n::tr("Could not load folders."), cx)
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn meeting_matches_folder(&self, meeting: &Meeting) -> bool {
        let Some(folder_id) = self.folder_view.id() else {
            return true;
        };
        let Some(folder) = self
            .folders
            .as_deref()
            .and_then(|folders| folders.iter().find(|folder| folder.id == folder_id))
        else {
            return false;
        };
        folder_contains(folder, self.list_kind, meeting)
    }

    fn reload_folders(&mut self, cx: &mut Context<Self>) {
        self.folders = None;
        self.folders_loading = false;
        self.load_folders(cx);
        cx.notify();
    }
}

impl FolderPage for MeetingsPage {
    fn new_folder_button(id: &'static str, label: &'static str, _cx: &App) -> Button {
        Self::history_button(id, crate::ui::Ico::Plus).label(label)
    }

    fn folders(&self) -> &[NoteFolder] {
        self.folders.as_deref().unwrap_or_default()
    }
    fn folder_page(&mut self) -> &mut usize {
        &mut self.folder_page
    }
    fn folder_view(&self) -> &FolderView {
        &self.folder_view
    }
    fn select_folder_view(&mut self, view: FolderView, cx: &mut Context<Self>) {
        self.folder_view = view;
        self.history_page = 1;
        cx.notify();
    }
    fn folders_loading(&self) -> bool {
        self.folders_loading
    }
    fn require_folder_access(&self, cx: &mut App) -> bool {
        self.list_kind == MeetingListKind::Local
            || self.data.update(cx, |data, cx| data.require_login(cx))
    }
    fn folder_notes(&self, cx: &App) -> Vec<FolderNote> {
        let notes = match self.list_kind {
            MeetingListKind::Local => self.data.read(cx).meetings.as_slice(),
            MeetingListKind::Official => self.remote_meetings.as_deref().unwrap_or_default(),
        };
        notes
            .iter()
            .filter(|m| {
                self.list_kind == MeetingListKind::Official || m.server_meeting_id.is_none()
            })
            .filter_map(|m| folder_note(self.list_kind, m))
            .collect()
    }
    fn save_folder(
        &mut self,
        id: Option<String>,
        name: String,
        add: Vec<String>,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let kind = self.list_kind;
        let open_saved = id.is_some() || !add.is_empty();
        let library = self.data.read(cx).library.clone();
        let token = (kind == MeetingListKind::Official)
            .then(getnotic_engine::secrets::getnotic_token)
            .flatten();
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let api = if kind == MeetingListKind::Official {
                        Some(getnotic_ai::getnotic_api::GetNoticApi::new(
                            base,
                            token.ok_or_else(|| anyhow::anyhow!("not signed in"))?,
                        ))
                    } else {
                        None
                    };
                    let folder_id = if kind == MeetingListKind::Local {
                        match id.as_deref() {
                            Some(id) => {
                                library.rename_meeting_folder(id, &name)?;
                                id.to_string()
                            }
                            None => library.create_meeting_folder(&name, None)?.id,
                        }
                    } else {
                        let api = api
                            .as_ref()
                            .ok_or_else(|| anyhow::anyhow!("official folder API is unavailable"))?;
                        match id.as_deref() {
                            Some(id) => {
                                api.rename_note_folder(id, &name)?;
                                id.to_string()
                            }
                            None => api.create_note_folder(&name, None)?,
                        }
                    };

                    for (ids, included) in [(add, true), (remove, false)] {
                        for note_id in ids {
                            if let Some(api) = &api {
                                api.set_note_folder_membership(&folder_id, &note_id, included)?;
                            } else {
                                library.set_meeting_folder_membership(
                                    &folder_id,
                                    uuid::Uuid::parse_str(&note_id)?,
                                    included,
                                )?;
                            }
                        }
                    }
                    Ok::<String, anyhow::Error>(folder_id)
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(id) if this.list_kind == kind => {
                    this.folder_view = FolderView::saved(id, open_saved);
                    this.history_page = 1;
                    this.reload_folders(cx);
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!("could not save meeting folder: {error:#}");
                    if this.list_kind == kind {
                        this.reload_folders(cx);
                    }
                    this.data.update(cx, |data, cx| {
                        data.show_error(getnotic_i18n::tr("Could not save folder."), cx)
                    });
                }
            });
        })
        .detach();
        Ok(())
    }

    fn delete_folder(&mut self, id: String, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let kind = self.list_kind;
        let library = self.data.read(cx).library.clone();
        let token = getnotic_engine::secrets::getnotic_token();
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if kind == MeetingListKind::Local {
                        library.delete_meeting_folder(&id)
                    } else {
                        getnotic_ai::getnotic_api::GetNoticApi::new(
                            base,
                            token.ok_or_else(|| anyhow::anyhow!("not signed in"))?,
                        )
                        .delete_note_folder(&id)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) if this.list_kind == kind => {
                    this.folder_view = FolderView::Folders;
                    this.reload_folders(cx);
                }
                Ok(()) => {}
                Err(error) => {
                    log::warn!("could not delete meeting folder: {error:#}");
                    this.data.update(cx, |data, cx| {
                        data.show_error(getnotic_i18n::tr("Could not delete folder."), cx)
                    });
                }
            });
        })
        .detach();
        Ok(())
    }

    fn save_folder_memberships(
        &mut self,
        note_id: String,
        add_folder_id: Option<String>,
        remove_folder_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let kind = self.list_kind;
        let library = self.data.read(cx).library.clone();
        let token = getnotic_engine::secrets::getnotic_token();
        let base = getnotic_core::config::Config::global().base_url();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if kind == MeetingListKind::Local {
                        let id = uuid::Uuid::parse_str(&note_id)?;
                        for folder_id in remove_folder_ids {
                            library.set_meeting_folder_membership(&folder_id, id, false)?;
                        }
                        if let Some(folder_id) = add_folder_id {
                            library.set_meeting_folder_membership(&folder_id, id, true)?;
                        }
                        Ok::<(), anyhow::Error>(())
                    } else {
                        let id = note_id;
                        let api = getnotic_ai::getnotic_api::GetNoticApi::new(
                            base,
                            token.ok_or_else(|| anyhow::anyhow!("not signed in"))?,
                        );
                        for folder_id in remove_folder_ids {
                            api.set_note_folder_membership(&folder_id, &id, false)?;
                        }
                        if let Some(folder_id) = add_folder_id {
                            api.set_note_folder_membership(&folder_id, &id, true)?;
                        }
                        Ok(())
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) if this.list_kind == kind => this.reload_folders(cx),
                Ok(()) => {}
                Err(error) => {
                    log::warn!("could not save meeting folder memberships: {error:#}");
                    if this.list_kind == kind {
                        this.reload_folders(cx);
                    }
                    this.data.update(cx, |data, cx| {
                        data.show_error(getnotic_i18n::tr("Could not update folder."), cx)
                    });
                }
            });
        })
        .detach();
        Ok(())
    }
}

fn folder_contains(folder: &NoteFolder, kind: MeetingListKind, meeting: &Meeting) -> bool {
    folder_meeting_key(kind, meeting).is_some_and(|id| folder.note_ids.contains(&id))
}

pub(super) fn folder_note(kind: MeetingListKind, meeting: &Meeting) -> Option<FolderNote> {
    Some(FolderNote {
        id: folder_meeting_key(kind, meeting)?,
        title: meeting.display_title(),
    })
}

fn folder_meeting_key(kind: MeetingListKind, meeting: &Meeting) -> Option<String> {
    match kind {
        MeetingListKind::Local => Some(meeting.id.to_string()),
        MeetingListKind::Official => meeting.getnotic_meeting_id(),
    }
}

#[cfg(test)]
mod tests {
    use crate::theme::metric;
    use crate::ui;
    use chrono::Utc;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{black, px};

    use super::*;

    fn has_bottom_border(view: &mut gpui::VisualTestContext, selector: &'static str) -> bool {
        let bounds = view.debug_bounds(selector).unwrap();
        view.update(|window, _| {
            let scaled = bounds.scale(window.scale_factor());
            window.painted_quads().iter().any(|quad| {
                quad.bounds.left() == scaled.left()
                    && quad.bounds.right() == scaled.right()
                    && quad.bounds.bottom() == scaled.bottom()
                    && quad.bounds.size.height.0 <= 1.1
                    && quad.background.as_solid().is_some()
            })
        })
    }

    fn check_folder_links(view: &mut gpui::VisualTestContext) {
        let first = view.debug_bounds("folder-link-0-0").unwrap();
        let second = view.debug_bounds("folder-link-0-1").unwrap();
        let outside = gpui_kit::point(first.left() - px(12.), first.center().y);
        for target in [None, Some(first), Some(second), None] {
            let point = target.map_or(outside, |bounds| bounds.center());
            view.simulate_mouse_move(point, None, Default::default());
            view.update(|window, cx| {
                window.draw(cx).clear(cx);
                let lines = window.painted_underlines();
                for bounds in [first, second] {
                    let area = bounds.scale(window.scale_factor());
                    let line = lines
                        .iter()
                        .find(|line| area.contains(&line.bounds.center()));
                    assert_eq!(
                        line.map(|line| line.color),
                        (target == Some(bounds)).then_some(ui::echo::echo(cx).accent)
                    );
                }
            });
        }
    }

    fn button_appearance(
        view: &mut gpui::VisualTestContext,
        selector: &'static str,
    ) -> impl PartialEq + std::fmt::Debug + use<> {
        let bounds = view.debug_bounds(selector).unwrap();
        assert_eq!(bounds.size.height, metric::CONTROL_HEIGHT);
        let outside = gpui_kit::point(px(1.), px(1.));
        let states = [false, true, false].map(|hovered| {
            view.simulate_mouse_move(
                if hovered { bounds.center() } else { outside },
                None,
                Default::default(),
            );
            let style = view.update(|window, cx| {
                window.draw(cx).clear(cx);
                let scaled = bounds.scale(window.scale_factor());
                window
                    .painted_quads()
                    .into_iter()
                    .filter(|q| {
                        q.bounds.contains(&scaled.center())
                            && q.bounds.size.height == scaled.size.height
                    })
                    .map(|q| {
                        (
                            q.background,
                            q.border_color,
                            q.border_widths,
                            q.corner_radii,
                        )
                    })
                    .collect::<Vec<_>>()
            });
            assert!(!style.is_empty());
            if selector == "meeting-folder-edit" {
                assert_eq!(style[0].0.as_solid(), Some(black()));
            }
            assert_eq!(view.debug_bounds(selector).unwrap(), bounds);
            style
        });
        (bounds.top(), states)
    }

    #[gpui::test]
    fn folder_header_switches_between_create_and_edit(cx: &mut gpui_kit::TestAppContext) {
        use crate::state::{AppData, AppHandle, AuthState};

        let root = tempfile::tempdir().unwrap();
        let library =
            getnotic_core::Library::open(getnotic_core::LibraryPaths::new(root.path())).unwrap();
        let mut note = library
            .create_meeting("Budget", "Test", Utc::now())
            .unwrap();
        note.ended_at = Some(note.started_at);
        library.save_meeting(&note).unwrap();
        let folder = library
            .create_meeting_folder("Planning and quarterly review for all teams", Some(note.id))
            .unwrap();
        let other = library
            .create_meeting_folder("2026", Some(note.id))
            .unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, getnotic_core::Settings::default()));
            data.update(cx, |data, _| data.meetings_loaded = true);
            cx.set_global(AppHandle(data));
        });
        let mut meetings = None;
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|cx| {
                let mut page = MeetingsPage::new(window, cx);
                page.list_kind = MeetingListKind::Local;
                page.folders = Some(vec![folder.into(), other.into()]);
                page
            });
            meetings = Some(page.clone());
            let host = crate::shell::PageWithToolbar::new(page, cx);
            gpui_kit::component::Root::new(host, window, cx)
        });
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        view.update(|window, cx| window.draw(cx).clear(cx));
        let start = view.debug_bounds("meetings-empty-start").unwrap();
        let live = view.debug_bounds("meeting-live-transcription").unwrap();
        assert_eq!(start.size.height, metric::CONTROL_HEIGHT);
        assert_eq!(start.size.height, live.size.height);
        view.update(|_, cx| {
            AppData::global(cx).update(cx, |data, cx| {
                data.meetings = vec![note];
                cx.notify();
            });
        });
        let click = |view: &mut gpui::VisualTestContext, selector| {
            let bounds = view
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            view.simulate_click(bounds.center(), Default::default());
            view.run_until_parked();
            view.update(|window, cx| window.draw(cx).clear(cx));
        };
        let open_folders = |view: &mut gpui::VisualTestContext| {
            let live = button_appearance(view, "meeting-live-transcription");
            click(view, "Folders");
            assert!(view.debug_bounds("meeting-live-transcription").is_none());
            let tools = view.debug_bounds("page-tools").unwrap();
            let create = view.debug_bounds("meeting-folder-create").unwrap();
            assert_eq!(tools.left(), create.left());
            assert_eq!(live, button_appearance(view, "meeting-folder-create"));
        };
        for (width, scale) in [(720., 1.), (1440., 2.)] {
            view.simulate_scale_factor_change(scale);
            view.simulate_resize(gpui_kit::size(px(width), px(760.)));
            view.update(|window, cx| window.draw(cx).clear(cx));
            let page = view.debug_bounds("list-surface").unwrap();
            let notes = view.debug_bounds("Local notes").unwrap();
            let folders = view.debug_bounds("Folders").unwrap();
            let tools = view.debug_bounds("page-tools").unwrap();
            let rows = view.debug_bounds("history-rows").unwrap();
            let footer = view.debug_bounds("history-footer").unwrap();
            assert_eq!(page.top(), metric::TOOLBAR_HEIGHT);
            assert!(notes.bottom() <= page.top());
            assert_eq!(notes.top(), folders.top());
            assert!(folders.right() <= tools.left());
            assert!(
                view.debug_bounds("meeting-live-transcription")
                    .unwrap()
                    .right()
                    <= page.right()
            );
            assert_eq!(view.debug_bounds("note-columns").unwrap().top(), page.top());
            assert_eq!(footer.bottom(), page.bottom());
            view.update(|window, cx| {
                let mut lines = Vec::new();
                for quad in window.painted_quads() {
                    if quad.bounds.size.width != page.size.width.scale(scale)
                        || quad.bounds.top() < page.top().scale(scale)
                        || quad.bounds.top() >= footer.top().scale(scale)
                    {
                        continue;
                    }
                    for (y, stroke) in [
                        (quad.bounds.top(), quad.border_widths.top),
                        (quad.bounds.bottom(), quad.border_widths.bottom),
                    ] {
                        if stroke > px(0.).scale(scale) && !lines.contains(&y) {
                            assert_eq!(stroke, px(1.).scale(1.));
                            assert!(quad.border_color.a < cx.theme().border.a);
                            lines.push(y);
                        }
                    }
                }
                assert_eq!(lines.len(), 0); // Separators are painted as background quads.
            });
            for section in [rows, footer] {
                assert_eq!(section.left(), page.left());
                assert_eq!(section.right(), page.right());
            }
            check_folder_links(&mut view);
        }
        view.simulate_scale_factor_change(1.);
        view.simulate_resize(gpui_kit::size(px(720.), px(640.)));
        view.update(|_, cx| {
            AppData::global(cx).update(cx, |data, cx| {
                for _ in 0..10 {
                    let mut extra = data.meetings[0].clone();
                    extra.id = uuid::Uuid::new_v4();
                    data.meetings.push(extra);
                }
                cx.notify();
            });
        });
        view.update(|window, cx| window.draw(cx).clear(cx));
        ui::list_table::click_control(&mut view, "history-next");
        assert!(view.debug_bounds("folder-link-0-1").is_none());
        ui::list_table::click_control(&mut view, "history-prev");
        click(&mut view, "folder-link-0-1");
        click(&mut view, "meeting-folder-back");
        click(&mut view, "Local notes");
        assert!(view.debug_bounds("meeting-folder-create").is_none());
        open_folders(&mut view);
        assert!(!has_bottom_border(&mut view, "Folders"));
        assert!(has_bottom_border(&mut view, "folder-columns"));
        let page = view.debug_bounds("list-surface").unwrap();
        let folders = view.debug_bounds("meeting-folder-list").unwrap();
        assert_eq!(
            view.debug_bounds("folder-columns").unwrap().top(),
            page.top()
        );
        assert!(view.debug_bounds("meeting-folder-create").unwrap().bottom() <= page.top());
        assert_eq!(folders.size.width, page.size.width);
        let footer = view.debug_bounds("history-footer").unwrap();
        assert_eq!(folders.bottom(), footer.top());
        assert_eq!(footer.bottom(), page.bottom());
        let first = view.debug_bounds("meeting-folder-open-0").unwrap();
        let second = view.debug_bounds("meeting-folder-open-1").unwrap();
        assert!((second.top() - first.top() - folders.size.height / 15.).abs() <= px(1.));
        view.update(|_, cx| {
            meetings.as_ref().unwrap().update(cx, |page, cx| {
                let folders = page.folders.as_mut().unwrap();
                folders.extend((2..16).map(|i| NoteFolder {
                    id: format!("folder-{i}"),
                    name: format!("Folder {i}"),
                    note_ids: Default::default(),
                }));
                cx.notify();
            });
        });
        for (width, height) in [(1440., 900.), (720., 640.)] {
            view.simulate_resize(gpui_kit::size(px(width), px(height)));
            view.update(|window, cx| window.draw(cx).clear(cx));
            let last = view.debug_bounds("meeting-folder-open-14").unwrap();
            let rows = view.debug_bounds("meeting-folder-list").unwrap();
            assert!(last.bottom() <= rows.bottom());
            assert!(rows.bottom() - last.bottom() < rows.size.height / 30.);
            assert!(view.debug_bounds("meeting-folder-open-15").is_none());
        }
        ui::list_table::click_control(&mut view, "history-next");
        assert_eq!(view.debug_bounds("meeting-folder-open-0").unwrap(), first);
        assert!(view.debug_bounds("meeting-folder-open-1").is_none());
        click(&mut view, "meeting-folder-open-0");
        view.update(|_, cx| {
            assert_eq!(
                meetings.as_ref().unwrap().read(cx).folder_view.id(),
                Some("folder-15")
            );
        });
        click(&mut view, "meeting-folder-back");
        assert!(view.debug_bounds("meeting-folder-open-1").is_none());
        ui::list_table::click_control(&mut view, "history-prev");
        assert_eq!(
            view.debug_bounds("Folders").unwrap().size.height,
            metric::CONTROL_HEIGHT
        );
        click(&mut view, "meeting-folder-open-0");
        let name = view.debug_bounds("current-folder-title").unwrap();
        let tools = view.debug_bounds("page-tools").unwrap();
        assert!(
            name.size.width > px(0.) && name.right() <= tools.left(),
            "{name:?} {tools:?}"
        );
        assert!(name.bottom() <= metric::TOOLBAR_HEIGHT);
        assert!(
            view.debug_bounds("meeting-folder-back").unwrap().bottom() <= metric::TOOLBAR_HEIGHT
        );
        let edit = view.debug_bounds("meeting-folder-edit").unwrap();
        assert!(
            edit.right() <= page.right(),
            "{name:?} {tools:?} {edit:?} {page:?}"
        );
        assert!(view.debug_bounds("meeting-folder-create").is_none());
        assert!(view.debug_bounds("meeting-live-transcription").is_some());
        button_appearance(&mut view, "meeting-folder-edit");
        click(&mut view, "meeting-folder-edit");
        assert!(view.debug_bounds("Edit folder").is_some());
        click(&mut view, "meeting-folder-cancel");
        click(&mut view, "meeting-folder-back");
        view.update(|window, cx| {
            crate::theme::apply(true, Some(window), cx);
            window.draw(cx).clear(cx);
        });
        click(&mut view, "Local notes");
        check_folder_links(&mut view);
        open_folders(&mut view);
        click(&mut view, "meeting-folder-create");
        assert!(view.debug_bounds("New folder").is_some());
        assert_eq!(
            view.debug_bounds("meeting-folder-save")
                .unwrap()
                .size
                .height,
            metric::CONTROL_HEIGHT
        );
        view.simulate_input("Empty");
        click(&mut view, "meeting-folder-save");
        assert!(view.debug_bounds("meeting-folder-create").is_some());
        click(&mut view, "meeting-folder-create");
        view.simulate_input("Finance");
        click(&mut view, "meeting-folder-note-0");
        click(&mut view, "meeting-folder-save");
        assert!(view.debug_bounds("meeting-folder-edit").is_some());
        view.update(|_, cx| {
            let data = AppData::global(cx);
            let folders = data.read(cx).library.list_meeting_folders().unwrap();
            assert!(
                folders
                    .iter()
                    .any(|f| f.name == "Empty" && f.meeting_ids.is_empty())
            );
            assert!(
                folders
                    .iter()
                    .any(|f| f.name == "Finance" && f.meeting_ids.len() == 1)
            );
            data.update(cx, |data, _| data.auth_state = AuthState::LoggedOut);
            meetings.unwrap().update(cx, |page, cx| {
                page.set_list_kind(MeetingListKind::Official, cx)
            });
        });
        view.update(|window, cx| window.draw(cx).clear(cx));
        assert!(view.debug_bounds("Official notes").unwrap().bottom() <= metric::TOOLBAR_HEIGHT);
        assert!(view.debug_bounds("Local notes").is_none());
        assert!(
            view.debug_bounds("Folders").unwrap().right()
                <= view.debug_bounds("page-tools").unwrap().left()
        );
        open_folders(&mut view);
        assert!(view.debug_bounds("folder-columns").is_some());
        let data = view.update(|_, cx| AppData::global(cx));
        let mut events = view.events(&data);
        click(&mut view, "meeting-folder-create");
        assert_eq!(
            events.try_recv().unwrap(),
            crate::state::AppEvent::ShowLogin
        );
        assert!(view.debug_bounds("New folder").is_none());
        click(&mut view, "Official notes");
        assert!(view.debug_bounds("meeting-live-transcription").is_some());
        assert!(view.debug_bounds("meeting-folder-create").is_none());
        assert!(view.debug_bounds("folder-columns").is_none());
        let login = view.debug_bounds("history-login-official").unwrap();
        assert_eq!(login.size.width, px(120.));
        assert_eq!(
            login.center().x,
            view.debug_bounds("list-surface").unwrap().center().x
        );
        click(&mut view, "history-login-official");
        assert_eq!(
            events.try_recv().unwrap(),
            crate::state::AppEvent::ShowLogin
        );
    }

    #[test]
    fn folder_memberships_use_local_and_server_ids_for_their_respective_lists() {
        let mut meeting = Meeting::new("Plan", "Test", Utc::now(), "meetings/plan");
        meeting.set_getnotic_meeting_id("42");
        let local = NoteFolder {
            id: "local".into(),
            name: "Local".into(),
            note_ids: [meeting.id.to_string()].into(),
        };
        let official = NoteFolder {
            id: "7".into(),
            name: "Official".into(),
            note_ids: ["42".into()].into(),
        };
        assert!(folder_contains(&local, MeetingListKind::Local, &meeting));
        assert!(!folder_contains(
            &local,
            MeetingListKind::Official,
            &meeting
        ));
        assert!(folder_contains(
            &official,
            MeetingListKind::Official,
            &meeting
        ));
    }
}
