//! GetNotic's document workspace. The document library is deliberately kept
//! outside the meeting library; only this adapter knows how to host Quiet.md's
//! editor in the application shell.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::Datelike as _;
use getnotic_document_core::model::{Align, BlockKind, Document};
use getnotic_document_core::store::{Entry, Meta, Store, TRASH_DAYS, TrashEntry};
use getnotic_document_core::time::now;
use getnotic_document_editor::{Editor, EditorEvent};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, Context, Entity,
    Focusable as _, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollDelta, ScrollEvent, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};

use super::Page;
use super::folders::{FolderNote, FolderPage, FolderView, NoteFolder};
use crate::state::{AppData, AskScope, Section};
use crate::theme::{LbThemeExt as _, metric, ty};
use crate::ui::{self, Ico, list_table};

pub(super) fn write_markdown_export(
    doc: &Document,
    library_root: &Path,
    path: &Path,
    replace_markdown: bool,
) -> anyhow::Result<usize> {
    use std::io::Write as _;

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if !replace_markdown && path.symlink_metadata().is_ok() {
        anyhow::bail!("Markdown destination already exists");
    }
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("document");
    let assets = format!("{stem}.assets");
    let exported = getnotic_document_core::markdown::export(
        doc,
        &getnotic_document_core::markdown::Options {
            library_root: Some(library_root),
            assets: Some(&assets),
            ..Default::default()
        },
    );
    if !exported.files.is_empty() {
        let directory = parent.join(&assets);
        match std::fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error)
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    && directory.symlink_metadata()?.is_dir() => {}
            Err(error) => return Err(error.into()),
        }
        for (source, relative) in &exported.files {
            use getnotic_document_core::store::{EXPORT_FILE_LIMIT, export_path_in, read_bounded};
            let source = export_path_in(library_root, &source.to_string_lossy())
                .ok_or_else(|| anyhow::anyhow!("asset is outside the document library"))?;
            let bytes = read_bounded(&source, EXPORT_FILE_LIMIT)?;
            let destination = parent.join(relative);
            let mut file = tempfile::NamedTempFile::new_in(&directory)?;
            file.write_all(&bytes)?;
            if let Err(error) = file.persist_noclobber(&destination) {
                // Re-export can reuse a matching file but cannot overwrite another export's assets.
                if error.error.kind() != std::io::ErrorKind::AlreadyExists
                    || !destination.symlink_metadata()?.is_file()
                    || read_bounded(&destination, bytes.len() as u64)? != bytes
                {
                    return Err(error.into());
                }
            }
        }
    }
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(exported.text.as_bytes())?;
    if replace_markdown {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(exported.missing)
}

pub struct DocumentsPage {
    data: Entity<AppData>,
    store: Option<Rc<RefCell<Store>>>,
    entries: Vec<Entry>,
    folders: Vec<NoteFolder>,
    filter: FolderView,
    list_page: usize,
    folder_page: usize,
    trash_entries: Vec<TrashEntry>,
    show_trash: bool,
    editing: bool,
    selected: Option<String>,
    draft: Option<Meta>,
    editor: Option<Entity<Editor>>,
    editor_subscription: Option<Subscription>,
    rename: Option<(String, Entity<InputState>)>,
    rename_subscription: Option<Subscription>,
    search: Entity<InputState>,
    query: String,
    error: Option<SharedString>,
    save_error: Option<SharedString>,
    save_generation: u64,
    was_active: bool,
    floating_title_visible: bool,
    _subscriptions: Vec<Subscription>,
}

impl DocumentsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_store(Store::open(), window, cx)
    }

    pub(crate) fn with_store(
        store: anyhow::Result<Store>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let data = AppData::global(cx);
        let (store, error): (Option<Rc<RefCell<Store>>>, Option<SharedString>) = match store {
            Ok(store) => {
                let warning = store.warnings.first().map(|warning| {
                    getnotic_i18n::format("Document library notice: {0}", &[("0", warning.clone())])
                        .into()
                });
                for warning in &store.warnings {
                    log::warn!("document library: {warning}");
                }
                (Some(Rc::new(RefCell::new(store))), warning)
            }
            Err(err) => {
                log::error!("document library could not open: {err:#}");
                (
                    None,
                    Some(format!("Could not open document library: {err:#}").into()),
                )
            }
        };
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(getnotic_i18n::tr("Search documents…"))
        });
        let subscriptions =
            vec![
                cx.subscribe_in(&search, window, |page, input, event: &InputEvent, _, cx| {
                    if let InputEvent::Change = event {
                        page.query = input.read(cx).value().to_string();
                        page.list_page = 1;
                        cx.notify();
                    }
                }),
            ];
        let was_active = data.read(cx).section == crate::state::Section::Documents;
        let mut page = Self {
            data,
            store,
            entries: Vec::new(),
            folders: Vec::new(),
            filter: FolderView::Notes,
            list_page: 1,
            folder_page: 1,
            trash_entries: Vec::new(),
            show_trash: false,
            editing: false,
            selected: None,
            draft: None,
            editor: None,
            editor_subscription: None,
            rename: None,
            rename_subscription: None,
            search,
            query: String::new(),
            error,
            save_error: None,
            save_generation: 0,
            was_active,
            floating_title_visible: true,
            _subscriptions: subscriptions,
        };
        page._subscriptions
            .push(cx.observe(&page.data, |page, _, cx| {
                let active = page.data.read(cx).section == crate::state::Section::Documents;
                let leaving = page.was_active && !active;
                page.was_active = active;
                if leaving {
                    if let Err(error) = page.save_selected(cx) {
                        page.save_error =
                            Some(format!("Could not save document: {error:#}").into());
                        page.data.update(cx, |data, cx| {
                            data.section = crate::state::Section::Documents;
                            cx.notify();
                        });
                        cx.notify();
                    }
                }
            }));
        page._subscriptions.push(cx.on_app_quit(|page, cx| {
            if page.rename.is_some() {
                page.finish_rename(true, cx);
            }
            if let Err(error) = page.save_selected(cx) {
                log::error!("could not save document while quitting: {error:#}");
                if let (Some(editor), Some(store)) = (&page.editor, &page.store)
                    && let Err(recovery_error) =
                        store.borrow_mut().recover_later(&editor.read(cx).core.doc)
                {
                    log::error!("could not preserve unsaved document: {recovery_error:#}");
                }
            }
            async {}
        }));
        page.reload();
        page
    }

    fn reload(&mut self) {
        self.entries = self
            .store
            .as_ref()
            .map_or_else(Vec::new, |store| store.borrow_mut().list());
        let mut memberships = std::collections::HashMap::<_, std::collections::HashSet<_>>::new();
        for entry in &self.entries {
            for id in entry.meta.folder_ids() {
                memberships.entry(id).or_default().insert(entry.id.clone());
            }
        }
        self.folders = self.store.as_ref().map_or_else(Vec::new, |store| {
            store
                .borrow()
                .list_folders()
                .into_iter()
                .map(|folder| NoteFolder {
                    note_ids: memberships.remove(folder.id.as_str()).unwrap_or_default(),
                    id: folder.id,
                    name: folder.name,
                })
                .collect()
        });
        self.entries
            .sort_by(|a, b| b.meta.modified.cmp(&a.meta.modified));
        log::info!(
            "document library refreshed root={} entries={} folders={}",
            Store::root_dir().display(),
            self.entries.len(),
            self.folders.len()
        );
        if let FolderView::Folder(id) = &self.filter
            && !self.folders.iter().any(|folder| &folder.id == id)
        {
            self.filter = FolderView::Folders;
        }
    }

    pub(crate) fn selected_document_id(&self) -> Option<&str> {
        if self.editing {
            self.selected.as_deref()
        } else {
            None
        }
    }

    fn folder_store(&self) -> anyhow::Result<std::cell::RefMut<'_, Store>> {
        self.store
            .as_ref()
            .map(|store| store.borrow_mut())
            .ok_or_else(|| anyhow::anyhow!(getnotic_i18n::tr("Document library unavailable")))
    }

    fn clear_editor(&mut self) {
        self.save_generation = self.save_generation.wrapping_add(1);
        self.selected = None;
        self.editor = None;
        self.editor_subscription = None;
        self.draft = None;
    }

    fn reload_trash(&mut self) {
        self.trash_entries = self
            .store
            .as_ref()
            .map_or_else(Vec::new, |store| store.borrow_mut().list_trash());
    }

    fn sync_links(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(editor)) = (self.selected.clone(), self.editor.clone()) else {
            return;
        };
        let docs = self
            .entries
            .iter()
            .map(|entry| getnotic_document_editor::editor::links::DocRef {
                id: entry.id.clone(),
                title: entry.title.clone(),
                icon: entry.icon.clone(),
                modified: entry.meta.modified,
                opened: entry.meta.opened,
            })
            .collect();
        let backlinks = self
            .entries
            .iter()
            .filter(|entry| entry.id != id)
            .filter_map(|entry| {
                let lines = entry
                    .links
                    .iter()
                    .filter(|link| link.target == id)
                    .cloned()
                    .collect::<Vec<_>>();
                (!lines.is_empty()).then(|| getnotic_document_editor::editor::links::Backlink {
                    id: entry.id.clone(),
                    lines,
                })
            })
            .collect();
        let hidden = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .is_some_and(|entry| entry.meta.refs_hidden);
        editor.update(cx, |editor, cx| {
            editor.set_links(id, docs, backlinks, hidden, cx)
        });
    }

    fn update_meta(&mut self, update: impl FnOnce(&mut Meta), cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            update(draft);
            return;
        }
        let (Some(id), Some(store)) = (self.selected.clone(), self.store.clone()) else {
            return;
        };
        // Release the write borrow before reload reads the same store.
        let result = store.borrow_mut().update_meta(&id, update);
        match result {
            Ok(()) => {
                self.reload();
                self.sync_links(cx);
            }
            Err(err) => {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not update document settings: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
            }
        }
        cx.notify();
    }

    fn scroll_to_ordinal(&mut self, ordinal: usize, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let mut target = None;
        let mut index = 0;
        editor.read(cx).core.doc.for_each_block(|block| {
            if index == ordinal {
                target = Some(block.id);
            }
            index += 1;
        });
        if let Some(target) = target {
            editor.update(cx, |editor, cx| editor.scroll_to_block(target, cx));
        }
    }

    fn duplicate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(id), Some(store)) =
            (&self.editor, &self.selected, self.store.clone())
        else {
            return;
        };
        let mut document = editor.read(cx).core.doc.clone();
        let title = if document.title.text.trim().is_empty() {
            getnotic_i18n::tr("Untitled").to_string()
        } else {
            document.title.text.trim().to_string()
        };
        document.title = getnotic_document_core::model::RichText::plain(getnotic_i18n::format(
            "{0} copy",
            &[("0", title)],
        ));
        let width = self
            .entries
            .iter()
            .find(|entry| entry.id == *id)
            .map(|entry| entry.meta.width)
            .unwrap_or_default();
        let created = store.borrow_mut().create_from(&document);
        match created {
            Ok(new_id) => {
                if let Err(err) = store
                    .borrow_mut()
                    .update_meta(&new_id, |meta| meta.width = width)
                {
                    self.error = Some(
                        getnotic_i18n::format(
                            "Could not update document settings: {0}",
                            &[("0", format!("{err:#}"))],
                        )
                        .into(),
                    );
                }
                self.reload();
                self.data
                    .update(cx, |data, cx| data.mark_library_changed(cx));
                self.open(new_id, window, cx);
            }
            Err(err) => {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not duplicate document: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
                cx.notify();
            }
        }
    }

    fn save_selected(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let (Some(id), Some(editor), Some(store)) = (&self.selected, &self.editor, &self.store)
        else {
            return Ok(());
        };
        self.save_generation = self.save_generation.wrapping_add(1);
        let doc = &editor.read(cx).core.doc;
        if let Some(meta) = &self.draft {
            // Inline objects use non-whitespace markers; keep them and non-text blocks.
            if doc.title.text.trim().is_empty()
                && doc.icon.is_none()
                && doc.cover.is_none()
                && doc.blocks.iter().all(|block| {
                    block.kind == BlockKind::Text
                        && block.text.text.trim().is_empty()
                        && block.children.is_empty()
                        && block.align == Align::Left
                        && block.bg.is_none()
                })
            {
                return Ok(());
            }
            store.borrow_mut().save_draft(id, doc, meta.clone())?;
            self.draft = None;
            self.reload();
            self.sync_links(cx);
        } else {
            store.borrow_mut().save(id, doc)?;
        }
        self.save_error = None;
        self.data
            .update(cx, |data, cx| data.mark_library_changed(cx));
        Ok(())
    }

    pub(crate) fn save_before_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.rename.is_some() {
            self.finish_rename(true, cx);
        }
        if let Err(err) = self.save_selected(cx) {
            self.save_error = Some(
                getnotic_i18n::format(
                    "Could not save document: {0}. Use Command/Ctrl+S to retry.",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
            cx.notify();
            return false;
        }
        self.save_error = None;
        true
    }

    fn ask_document(&mut self, cx: &mut Context<Self>) {
        let (Some(id), Some(editor)) = (self.selected.clone(), self.editor.clone()) else {
            return;
        };
        if let Err(error) = self.save_selected(cx) {
            self.save_error = Some(format!("{error:#}").into());
        } else if self.draft.is_none() {
            let title = editor.read(cx).core.doc.title.text.clone();
            self.data.update(cx, |data, cx| {
                data.open_scoped_ask(AskScope::Document(id), title, cx);
            });
        }
        cx.notify();
    }

    fn start_rename(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.title.clone())
        else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(title));
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        input.update(cx, |input, cx| input.select_all(window, cx));
        self.rename_subscription =
            Some(
                cx.subscribe_in(&input, window, |page, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        page.finish_rename(true, cx);
                    }
                }),
            );
        self.rename = Some((id, input));
        cx.notify();
    }

    fn finish_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some((id, input)) = self.rename.take() else {
            return;
        };
        self.rename_subscription = None;
        if !commit {
            cx.notify();
            return;
        }
        let title = input.read(cx).value().to_string();
        let old_title = self
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.title.as_str());
        if old_title == Some(title.as_str()) {
            cx.notify();
            return;
        }
        if self.selected.as_deref() == Some(id.as_str()) {
            if let Some(editor) = &self.editor {
                editor.update(cx, |editor, cx| editor.set_title(&title, cx));
            }
            if let Err(err) = self.save_selected(cx) {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not save document: {0}. Use Command/Ctrl+S to retry.",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
            } else {
                self.reload();
            }
        } else if let Some(store) = &self.store {
            if let Err(err) = store.borrow_mut().rename(&id, &title) {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not rename document: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
            } else {
                self.reload();
                self.data
                    .update(cx, |data, cx| data.mark_library_changed(cx));
            }
        }
        if self.selected.as_deref() == Some(id.as_str())
            && let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id)
        {
            entry.title = title;
        }
        self.sync_links(cx);
        cx.notify();
    }

    pub(crate) fn open(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id.as_str()) {
            self.data.update(cx, |data, _| data.track_document(id));
            self.editing = true;
            self.floating_title_visible = true;
            cx.notify();
            return;
        }
        if self.rename.is_some() {
            self.finish_rename(true, cx);
        }
        if let Err(err) = self.save_selected(cx) {
            self.error = Some(
                getnotic_i18n::format(
                    "Could not save document before switching: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        if !self.entries.iter().any(|entry| entry.id == id) {
            self.reload();
        }
        let Some(store) = self.store.as_ref() else {
            return;
        };
        let (doc, meta) = match (
            store.borrow().load_for_edit(&id, false),
            self.entries
                .iter()
                .find(|e| e.id == id)
                .map(|e| e.meta.clone()),
        ) {
            (Ok(doc), Some(meta)) => (doc, meta),
            (Err(err), _) => {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not open document: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            (_, None) => return,
        };
        if let Some(meta) = store.borrow_mut().touch(&id)
            && let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id)
        {
            entry.meta = meta;
        }
        self.draft = None;
        self.open_editor(id, doc, meta, window, cx);
    }

    fn open_editor(
        &mut self,
        id: String,
        doc: Document,
        meta: Meta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            let mut editor = Editor::new(doc, meta.modified, meta.width, window, cx);
            editor.cat_pinned = !meta.catalogue_closed;
            editor.created = meta.created;
            editor.info = meta.info;
            editor.set_read_only(meta.reading, cx);
            editor
        });
        self.editor_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            move |page, editor, event: &EditorEvent, window, cx| match event {
                EditorEvent::Changed => {
                    page.save_generation = page.save_generation.wrapping_add(1);
                    let generation = page.save_generation;
                    cx.spawn(async move |this, cx| {
                        smol::Timer::after(std::time::Duration::from_millis(600)).await;
                        let _ = this.update(cx, |page, cx| {
                            if page.save_generation != generation {
                                return;
                            }
                            page.save_editor_event(cx);
                        });
                    })
                    .detach();
                }
                EditorEvent::Save => {
                    page.save_editor_event(cx);
                }
                EditorEvent::Search(query) => {
                    page.query = query.clone();
                    page.list_page = 1;
                    page.search
                        .update(cx, |search, cx| search.set_value(query, window, cx));
                    cx.notify();
                }
                EditorEvent::OpenDoc(target) => page.open(target.clone(), window, cx),
                EditorEvent::OpenDocAt(target, ordinal) => {
                    page.open(target.clone(), window, cx);
                    if page.selected.as_deref() == Some(target.as_str()) {
                        page.scroll_to_ordinal(*ordinal, cx);
                    }
                }
                EditorEvent::Duplicate => page.duplicate(window, cx),
                EditorEvent::Catalogue(pinned) => {
                    page.update_meta(|meta| meta.catalogue_closed = !pinned, cx);
                }
                EditorEvent::Mode(reading) => {
                    page.update_meta(|meta| meta.reading = *reading, cx);
                    editor.update(cx, |editor, cx| editor.set_read_only(*reading, cx));
                }
                EditorEvent::Info(info) => page.update_meta(|meta| meta.info = *info, cx),
                EditorEvent::HideRefs => page.update_meta(|meta| meta.refs_hidden = true, cx),
                EditorEvent::Toast => {}
            },
        ));
        self.save_generation = self.save_generation.wrapping_add(1);
        self.data
            .update(cx, |data, _| data.track_document(id.clone()));
        self.selected = Some(id);
        self.editing = true;
        self.floating_title_visible = true;
        self.editor = Some(editor);
        self.reload();
        self.sync_links(cx);
        cx.notify();
    }

    fn save_editor_event(&mut self, cx: &mut Context<Self>) {
        if self.save_before_window_close(cx) {
            self.reload();
            self.sync_links(cx);
            cx.notify();
        }
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.finish_rename(true, cx);
        }
        if let Err(err) = self.save_selected(cx) {
            self.error = Some(
                getnotic_i18n::format(
                    "Could not save document before creating another: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        if self.store.is_none() {
            return;
        }
        if self.filter == FolderView::Folders {
            self.filter = FolderView::Notes;
        }
        let target_folder = self.filter.id().map(str::to_owned);
        self.list_page = 1;
        let timestamp = now();
        let meta = Meta {
            created: timestamp,
            modified: timestamp,
            opened: timestamp,
            folder_id: target_folder,
            ..Default::default()
        };
        self.draft = Some(meta.clone());
        self.open_editor(
            uuid::Uuid::new_v4().to_string(),
            Document::default(),
            meta,
            window,
            cx,
        );
    }

    fn confirm_delete(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(420.))
                .title(
                    div()
                        .text_size(ty::COLUMN_TITLE)
                        .font_weight(FontWeight::BOLD)
                        .child(getnotic_i18n::tr("Delete document?")),
                )
                .child(div().text_size(ty::BODY).child(getnotic_i18n::tr(
                    "The document will be moved to the trash and can be restored for 30 days.",
                )))
                .footer(
                    gpui_kit::component::h_flex()
                        .w_full()
                        .gap_2()
                        .justify_end()
                        .child(
                            ui::controls::bordered(
                                "document-delete-cancel",
                                getnotic_i18n::tr("Cancel"),
                            )
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("document-delete-confirm")
                                .danger()
                                .label(getnotic_i18n::tr("Delete"))
                                .on_click({
                                    let page = page.clone();
                                    let id = id.clone();
                                    move |_, window, cx| {
                                        page.update(cx, |page, cx| page.delete(id.clone(), cx));
                                        window.close_dialog(cx);
                                    }
                                }),
                        ),
                )
        });
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        if self.rename.is_some() {
            self.finish_rename(true, cx);
        }
        if self.selected.as_deref() == Some(&id) {
            if let Err(err) = self.save_selected(cx) {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not save document before deleting: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
                cx.notify();
                return;
            }
            self.save_generation = self.save_generation.wrapping_add(1);
        }
        let Some(store) = self.store.as_ref() else {
            return;
        };
        if let Err(err) = store.borrow_mut().delete(&id, None) {
            self.error = Some(
                getnotic_i18n::format(
                    "Could not delete document: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
        } else {
            if self.selected.as_deref() == Some(&id) {
                self.editing = false;
                self.clear_editor();
            }
            self.reload();
            self.sync_links(cx);
            self.data
                .update(cx, |data, cx| data.mark_library_changed(cx));
        }
        cx.notify();
    }

    fn restore(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let result = store.borrow_mut().restore(&id);
        match result {
            Ok(moved) => {
                if moved {
                    self.error = Some(
                        getnotic_i18n::tr(
                            "The original location no longer exists; the document was restored to the top level.",
                        )
                        .into(),
                    );
                }
                self.reload();
                self.reload_trash();
                self.sync_links(cx);
                self.data
                    .update(cx, |data, cx| data.mark_library_changed(cx));
            }
            Err(err) => {
                self.error = Some(
                    getnotic_i18n::format(
                        "Could not restore document: {0}",
                        &[("0", format!("{err:#}"))],
                    )
                    .into(),
                );
            }
        }
        cx.notify();
    }

    fn confirm_purge(&mut self, id: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        let (title, detail, action) = if id.is_some() {
            (
                "Permanently delete this document?",
                "This action cannot be undone.",
                "Delete permanently",
            )
        } else {
            (
                "Empty Trash?",
                "All documents in the Trash will be permanently deleted. This action cannot be undone.",
                "Empty Trash",
            )
        };
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(420.))
                .title(
                    div()
                        .text_size(ty::COLUMN_TITLE)
                        .font_weight(FontWeight::BOLD)
                        .child(getnotic_i18n::tr(title)),
                )
                .child(div().text_size(ty::BODY).child(getnotic_i18n::tr(detail)))
                .footer(
                    gpui_kit::component::h_flex()
                        .w_full()
                        .gap_2()
                        .justify_end()
                        .child(
                            ui::controls::bordered(
                                "document-purge-cancel",
                                getnotic_i18n::tr("Cancel"),
                            )
                            .debug_selector(|| "document-purge-cancel".into())
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("document-purge-confirm")
                                .debug_selector(|| "document-purge-confirm".into())
                                .danger()
                                .label(getnotic_i18n::tr(action))
                                .on_click({
                                    let page = page.clone();
                                    let id = id.clone();
                                    move |_, window, cx| {
                                        window.close_dialog(cx);
                                        page.update(cx, |page, cx| page.purge(id.as_deref(), cx));
                                    }
                                }),
                        ),
                )
        });
    }

    fn purge(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        let Some(store) = &self.store else { return };
        let result = match id {
            Some(id) => store.borrow_mut().purge(id),
            None => store.borrow_mut().empty_trash(),
        };
        if id.is_none() {
            self.reload_trash();
            self.data.update(cx, |data, cx| match result {
                Ok(()) => data.show_message(getnotic_i18n::tr("Trash emptied"), cx),
                Err(err) => data.show_error(
                    getnotic_i18n::format(
                        "Could not empty Trash: {0}",
                        &[("0", format!("{err:#}"))],
                    ),
                    cx,
                ),
            });
        } else if let Err(err) = result {
            self.error = Some(
                getnotic_i18n::format(
                    "Could not permanently delete document: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
        } else {
            self.reload_trash();
        }
        cx.notify();
    }

    pub(crate) fn open_trash(&mut self, cx: &mut Context<Self>) {
        if self.show_trash {
            self.reload_trash();
            cx.notify();
            return;
        }
        if let Err(err) = self.save_selected(cx) {
            self.save_error = Some(
                getnotic_i18n::format(
                    "Could not save document before switching: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        self.reload_trash();
        self.show_trash = true;
        self.editing = false;
        self.clear_editor();
        cx.notify();
    }

    pub(crate) fn trash_content(&self, cx: &mut Context<Self>) -> AnyElement {
        self.render_trash_list(cx)
    }

    pub(crate) fn is_showing_trash(&self) -> bool {
        self.show_trash
    }

    fn return_from_detail(page: &Entity<Self>, cx: &mut App) {
        let data = page.read(cx).data.clone();
        if !page.update(cx, |page, cx| {
            if !page.save_before_window_close(cx) {
                return false;
            }
            if page.draft.is_some() {
                page.clear_editor();
            }
            page.editing = false;
            page.show_trash = false;
            cx.notify();
            true
        }) {
            return;
        }
        data.update(cx, |data, cx| data.go_back(Section::Documents, cx));
    }

    pub(crate) fn show_list(&mut self, cx: &mut Context<Self>) {
        if !self.editing {
            if self.show_trash {
                self.show_trash = false;
                cx.notify();
            }
            return;
        }
        if let Err(err) = self.save_selected(cx) {
            self.save_error = Some(
                getnotic_i18n::format(
                    "Could not save document before switching: {0}",
                    &[("0", format!("{err:#}"))],
                )
                .into(),
            );
            cx.notify();
            return;
        }
        self.editing = false;
        self.show_trash = false;
        self.save_error = None;
        if self.draft.is_some() {
            self.clear_editor();
        }
        cx.notify();
    }

    fn export_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        let Some(doc) = self
            .editor
            .as_ref()
            .map(|editor| editor.read(cx).core.doc.clone())
        else {
            return;
        };
        let title = if doc.title.text.trim().is_empty() {
            "Untitled"
        } else {
            doc.title.text.trim()
        };
        let file_name = title.replace(['/', '\\', ':'], "_");
        let directory = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|path| path.is_dir())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&directory, Some(&format!("{file_name}.md")));
        let library_root = Store::root_dir();
        let data = self.data.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let result = cx
                .background_spawn(
                    async move { write_markdown_export(&doc, &library_root, &path, true) },
                )
                .await;
            match result {
                Err(err) => data.update(cx, |data, cx| {
                    data.show_error(
                        getnotic_i18n::format(
                            "Could not export Markdown: {0}",
                            &[("0", format!("{err:#}"))],
                        ),
                        cx,
                    )
                }),
                Ok(missing) if missing > 0 => data.update(cx, |data, cx| {
                    data.show_error(
                        getnotic_i18n::format(
                            "Exported with {0} missing assets.",
                            &[("0", missing.to_string())],
                        ),
                        cx,
                    )
                }),
                Ok(_) => {}
            }
        })
        .detach();
    }

    // shortcut: PDF omits complex blocks/assets; port Quiet.md's HTML print path for full-fidelity export.
    fn export_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        let doc = editor.read(cx).core.doc.clone();
        let title = if doc.title.text.trim().is_empty() {
            "Untitled".to_string()
        } else {
            doc.title.text.trim().to_string()
        };
        let file_name = title.replace(['/', '\\', ':'], "_");
        let directory = std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|path| path.is_dir())
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        let receiver = cx.prompt_for_new_path(&directory, Some(&format!("{file_name}.pdf")));
        let markdown = getnotic_document_core::markdown::export(&doc, &Default::default()).text;
        let data = self.data.clone();
        cx.spawn_in(window, async move |_, cx| {
            let Ok(Ok(Some(path))) = receiver.await else {
                return;
            };
            let document_title = title.clone();
            let result = cx
                .background_spawn(async move {
                    let pdf = crate::pages::meetings::pdf::summary_pdf(&document_title, &markdown)?;
                    std::fs::write(path, pdf)?;
                    anyhow::Ok(())
                })
                .await;
            if let Err(err) = result {
                data.update(cx, |data, cx| {
                    data.show_error(
                        getnotic_i18n::format(
                            "Could not export PDF: {0}",
                            &[("0", format!("{err:#}"))],
                        ),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.is_none() {
            return;
        }
        let page = cx.entity();
        window.open_dialog(cx, move |dialog, _, cx| {
            let lb = cx.lb();
            let formats = [
                (getnotic_i18n::tr("Text"), ".md, .markdown, .mark, .txt, .xml"),
                ("Word", ".doc, .docx, .docm"),
                ("PowerPoint", ".ppt, .pps, .pot, .pptx, .pptm, .ppsx, .ppsm"),
                ("Excel", ".xls, .xlsx, .xlsm, .xlsb"),
                ("OpenDocument", ".odt, .ods, .odp"),
                (getnotic_i18n::tr("Other"), ".rtf, .epub, .csv, .pdf"),
            ];
            let row = |label: &'static str, extensions: &'static str| {
                h_flex()
                    .items_start()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .child(div().w(px(112.)).flex_shrink_0().child(label))
                    .child(div().min_w_0().child(extensions))
            };
            dialog
                .w(px(540.))
                .title(
                    div()
                        .text_size(ty::COLUMN_TITLE)
                        .font_weight(FontWeight::BOLD)
                        .child(getnotic_i18n::tr("Import document")),
                )
                .child(
                    v_flex()
                        .gap_2()
                        .text_size(ty::BODY)
                        .child(div().text_color(lb.text).font_weight(FontWeight::SEMIBOLD).child(getnotic_i18n::tr("Supported file formats")))
                        .child(
                            v_flex()
                                .rounded(px(8.))
                                .border_1()
                                .border_color(lb.separator)
                                .overflow_hidden()
                                .child(
                                    row(getnotic_i18n::tr("Format"), getnotic_i18n::tr("Extensions"))
                                        .bg(lb.group_fill)
                                        .text_color(lb.text)
                                        .font_weight(FontWeight::SEMIBOLD),
                                )
                                .children(formats.map(|(label, extensions)| {
                                    row(label, extensions)
                                        .border_t_1()
                                        .border_color(lb.separator)
                                        .text_color(lb.text)
                                })),
                        )
                        .child(
                            div().text_color(lb.text_secondary).child(getnotic_i18n::tr(
                                "XML must be DocxXML. Scanned PDF pages use the optional local PP-OCRv6 model.",
                            )),
                        ),
                )
                .footer(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_end()
                        .child(
                            ui::controls::bordered("document-import-cancel", getnotic_i18n::tr("Cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("document-import-choose")
                                .primary()
                                .icon(gpui_kit::component::Icon::new(Ico::Folder))
                                .label(getnotic_i18n::tr("Choose files"))
                                .on_click({
                                    let page = page.clone();
                                    move |_, window, cx| {
                                        window.close_dialog(cx);
                                        page.update(cx, |page, cx| page.pick_import_files(window, cx));
                                    }
                                }),
                        ),
                )
        });
    }

    fn pick_import_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = self.store.as_ref() else {
            return;
        };
        let store = store.clone();
        let library_paths = self.data.read(cx).library.paths().clone();
        let receiver = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(getnotic_i18n::tr("Import document").into()),
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else {
                return;
            };
            let mut failures = 0;
            let mut first_error = None;
            for path in paths {
                let ext = path
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let converted = if getnotic_document_editor::import::can_convert(&path) {
                    let path = path.clone();
                    let library_paths = library_paths.clone();
                    Some(
                        cx.background_spawn(async move {
                            log::info!("document import started file={}", path.display());
                            match getnotic_document_editor::import::converted(&path) {
                                Err(error)
                                    if getnotic_document_editor::import::needs_pdf_ocr(&error) =>
                                {
                                    log::info!(
                                        "document import using local PDF OCR file={}",
                                        path.display()
                                    );
                                    getnotic_document_editor::import::converted_pdf_with_ocr(
                                        &path,
                                        &library_paths,
                                    )
                                }
                                result => result,
                            }
                        })
                        .await,
                    )
                } else {
                    None
                };
                if page
                    .update_in(cx, |page, _, cx| {
                        let imported = if let Some(doc) = converted {
                            doc.and_then(|doc| store.borrow_mut().create_from(&doc))
                        } else if ext == "xml" {
                            store.borrow_mut().import(&path)
                        } else if matches!(ext.as_str(), "md" | "markdown" | "txt" | "mark") {
                            match std::fs::read(&path) {
                                Ok(bytes)
                                    if !String::from_utf8_lossy(&bytes)
                                        .trim_start_matches('\u{feff}')
                                        .trim()
                                        .is_empty() =>
                                {
                                    getnotic_document_editor::import::markdown(&path)
                                        .and_then(|doc| store.borrow_mut().create_from(&doc))
                                }
                                Ok(_) => Err(anyhow::anyhow!(getnotic_i18n::tr(
                                    "Cannot import an empty Markdown file"
                                ))),
                                Err(err) => Err(err.into()),
                            }
                        } else {
                            Err(anyhow::anyhow!(getnotic_i18n::format(
                                "Unsupported document format: {0}",
                                &[("0", ext.clone())],
                            )))
                        };
                        if imported.is_ok() {
                            page.data
                                .update(cx, |data, cx| data.mark_library_changed(cx));
                        }
                        if let Err(err) = imported {
                            log::error!(
                                "document import failed file={} error={err:#}",
                                path.display()
                            );
                            failures += 1;
                            first_error.get_or_insert_with(|| {
                                let name = path.file_name().unwrap_or(path.as_os_str());
                                format!("{}: {err:#}", name.to_string_lossy())
                            });
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = page.update_in(cx, |page, _, cx| {
                if let Some(error) = first_error {
                    let message = if failures == 1 {
                        getnotic_i18n::format("Could not import document: {0}", &[("0", error)])
                    } else {
                        getnotic_i18n::format(
                            "Documents not imported: {0}. First error: {1}",
                            &[("0", failures.to_string()), ("1", error)],
                        )
                    };
                    page.data
                        .update(cx, |data, cx| data.show_error(message, cx));
                }
                page.reload();
                page.sync_links(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.show_trash {
            return self.render_trash_list(cx);
        }
        let surface = crate::ui::list_table::surface(cx);
        if self.filter == FolderView::Folders {
            return surface.child(self.folder_list(cx)).into_any_element();
        }
        let query = self.query.trim().to_lowercase();
        let selected = self.selected.clone();
        let filter = &self.filter;
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| {
                let in_filter = filter
                    .id()
                    .is_none_or(|id| entry.meta.folder_ids().any(|folder| folder == id));
                in_filter
                    && (query.is_empty()
                        || entry.title.to_lowercase().contains(&query)
                        || entry.body.to_lowercase().contains(&query))
            })
            .collect();
        log::info!(
            "document list rendered filter={:?} query={:?} rows={}",
            filter,
            query,
            entries.len()
        );
        let mono = cx.theme().mono_font_family.clone();
        let page = cx.entity();
        let pagination = list_table::Pagination::new(&mut self.list_page, entries.len());
        let rows = entries[pagination.range()]
            .iter()
            .copied()
            .enumerate()
            .map(|(ix, entry)| {
                let id = entry.id.clone();
                let rename_id = id.clone();
                let active = selected.as_deref() == Some(id.as_str());
                let rename_input = self
                    .rename
                    .as_ref()
                    .filter(|(rename_id, _)| rename_id == &id)
                    .map(|(_, input)| input.clone());
                let renaming = rename_input.is_some();
                let folder_note = document_note(entry);
                let title: SharedString = folder_note.title.clone().into();
                let title_cell = match rename_input {
                    Some(input) => gpui_kit::component::v_flex()
                        .w_full()
                        .gap(px(4.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(Input::new(&input).small())
                        .child(
                            gpui_kit::component::h_flex()
                                .gap(px(4.))
                                .child(
                                    Button::new(format!("document-rename-save-{id}"))
                                        .small()
                                        .primary()
                                        .label(getnotic_i18n::tr("Save"))
                                        .on_click({
                                            let page = page.clone();
                                            move |_, _, cx| {
                                                page.update(cx, |page, cx| {
                                                    page.finish_rename(true, cx)
                                                })
                                            }
                                        }),
                                )
                                .child(
                                    Button::new(format!("document-rename-cancel-{id}"))
                                        .small()
                                        .outline()
                                        .label(getnotic_i18n::tr("Cancel"))
                                        .on_click({
                                            let page = page.clone();
                                            move |_, _, cx| {
                                                page.update(cx, |page, cx| {
                                                    page.finish_rename(false, cx)
                                                })
                                            }
                                        }),
                                ),
                        )
                        .into_any_element(),
                    None => div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.lb().text)
                        .child(title)
                        .into_any_element(),
                };
                let modified = i64::try_from(entry.meta.modified)
                    .ok()
                    .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
                    .map(|date| date.with_timezone(&chrono::Local))
                    .map(|date| {
                        date.with_timezone(&chrono::Local)
                            .format_localized("%m-%d %A, %H:%M", getnotic_i18n::date_locale())
                            .to_string()
                    })
                    .unwrap_or_default();
                let rename_page = page.clone();
                let delete_page = page.clone();
                let delete_id = id.clone();
                let folder_page = page.clone();
                let rename_delete = crate::ui::list_table::rename_delete_menu(
                    move |_, window, cx| {
                        rename_page.update(cx, |page, cx| {
                            page.start_rename(rename_id.clone(), window, cx)
                        });
                    },
                    move |_, window, cx| {
                        delete_page.update(cx, |page, cx| {
                            page.confirm_delete(delete_id.clone(), window, cx)
                        });
                    },
                );
                let actions = crate::ui::list_table::more_actions_button(
                    format!("document-more-{id}"),
                    move |menu, window, cx| {
                        let menu = Self::folder_membership_action(
                            folder_page.clone(),
                            folder_note.clone(),
                            menu,
                        );
                        rename_delete(menu, window, cx)
                    },
                );
                crate::ui::list_table::row_with_memberships(
                    ("document-row", ix),
                    title_cell,
                    self.folder_memberships(ix, &id, cx),
                    crate::ui::list_table::time_label(modified, mono.clone(), cx),
                    h_flex()
                        .debug_selector(|| format!("document-actions-{ix}"))
                        .child(actions),
                    active,
                    ix > 0,
                    true,
                    cx,
                )
                .when(renaming, |row| row.min_h(px(72.)))
                .cursor_pointer()
                .on_click({
                    let page = page.clone();
                    move |_, window, cx| {
                        page.update(cx, |page, cx| page.open(id.clone(), window, cx))
                    }
                })
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let has_rows = !rows.is_empty();
        let header = crate::ui::list_table::header_with_memberships(cx);
        let body: AnyElement = if !has_rows {
            v_flex()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .child(
                    if !query.is_empty() {
                        ui::empty_state(
                            Ico::Search,
                            getnotic_i18n::tr("No matching notes found"),
                            "",
                            cx,
                        )
                    } else if filter.id().is_some() {
                        ui::empty_state(
                            Ico::Folder,
                            getnotic_i18n::tr("This folder is empty"),
                            "",
                            cx,
                        )
                    } else {
                        ui::empty_state(
                            Ico::FileText,
                            getnotic_i18n::tr("No documents yet"),
                            getnotic_i18n::tr("Create a document to start writing."),
                            cx,
                        )
                    }
                    .w_full(),
                )
                .into_any_element()
        } else {
            pagination
                .rows("document-rows", rows, cx)
                .into_any_element()
        };
        surface
            .when(has_rows, |surface| surface.child(header))
            .child(body)
            .when(has_rows, |surface| {
                surface.child(pagination.footer(None, cx, |page, target, cx| {
                    page.finish_rename(true, cx);
                    page.list_page = target;
                }))
            })
            .into_any_element()
    }

    fn render_trash_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let now = chrono::Utc::now().timestamp().max(0) as u64;
        let mono = cx.theme().mono_font_family.clone();
        let page = cx.entity();
        let rows = self
            .trash_entries
            .iter()
            .enumerate()
            .map(|(ix, entry)| {
                let id = entry.id.clone();
                let title: SharedString = if entry.title.trim().is_empty() {
                    getnotic_i18n::tr("Untitled").into()
                } else {
                    entry.title.clone().into()
                };
                let deleted = i64::try_from(entry.deleted)
                    .ok()
                    .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
                    .map(|date| {
                        getnotic_i18n::format(
                            "{month}-{day}",
                            &[
                                ("month", date.month().to_string()),
                                ("day", date.day().to_string()),
                            ],
                        )
                    })
                    .unwrap_or_default();
                let days_left = entry
                    .deleted
                    .saturating_add(TRASH_DAYS * 86_400)
                    .saturating_sub(now)
                    .div_ceil(86_400);
                let restore_id = id.clone();
                let purge_id = id.clone();
                let restore_page = page.clone();
                let purge_page = page.clone();
                let actions = crate::ui::list_table::more_actions_button(
                    format!("document-trash-more-{id}"),
                    move |menu, _, _| {
                        let restore_page = restore_page.clone();
                        let purge_page = purge_page.clone();
                        let restore_id = restore_id.clone();
                        let purge_id = purge_id.clone();
                        menu.item(
                            PopupMenuItem::new(getnotic_i18n::tr("Restore"))
                                .icon(ui::violet_icon(Ico::Undo2))
                                .on_click(move |_, _, cx| {
                                    restore_page
                                        .update(cx, |page, cx| page.restore(restore_id.clone(), cx))
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(getnotic_i18n::tr("Delete permanently"))
                                .icon(ui::violet_icon(Ico::Trash))
                                .on_click(move |_, window, cx| {
                                    purge_page.update(cx, |page, cx| {
                                        page.confirm_purge(Some(purge_id.clone()), window, cx)
                                    })
                                }),
                        )
                    },
                );
                crate::ui::list_table::row(
                    ("document-trash-row", ix),
                    div()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.lb().text)
                        .child(title),
                    crate::ui::list_table::time_label(
                        getnotic_i18n::format(
                            "{0} · {1} days left",
                            &[("0", deleted), ("1", days_left.to_string())],
                        ),
                        mono.clone(),
                        cx,
                    ),
                    actions,
                    false,
                    ix > 0,
                    false,
                    cx,
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        let body = gpui_kit::component::v_flex()
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .children(rows)
            .when(self.trash_entries.is_empty(), |list| {
                list.child(div().flex_1().child(ui::empty_state(
                    Ico::Trash,
                    getnotic_i18n::tr("Trash is empty"),
                    getnotic_i18n::tr("Deleted documents stay here for 30 days."),
                    cx,
                )))
            });
        crate::ui::list_table::surface(cx)
            .child(
                gpui_kit::component::h_flex()
                    .px(px(24.))
                    .py(px(8.))
                    .justify_end()
                    .child(
                        Button::new("document-empty-trash")
                            .debug_selector(|| "document-empty-trash".into())
                            .outline()
                            .small()
                            .disabled(self.trash_entries.is_empty())
                            .label(getnotic_i18n::tr("Empty Trash"))
                            .on_click(move |_, window, cx| {
                                page.update(cx, |page, cx| page.confirm_purge(None, window, cx));
                            }),
                    ),
            )
            .child(crate::ui::list_table::header(cx))
            .child(body)
            .into_any_element()
    }
}

fn document_note(entry: &Entry) -> FolderNote {
    FolderNote {
        id: entry.id.clone(),
        title: if entry.title.trim().is_empty() {
            getnotic_i18n::tr("Untitled").to_owned()
        } else {
            entry.title.clone()
        },
    }
}

impl FolderPage for DocumentsPage {
    fn folders(&self) -> &[NoteFolder] {
        &self.folders
    }
    fn folder_page(&mut self) -> &mut usize {
        &mut self.folder_page
    }
    fn folder_view(&self) -> &FolderView {
        &self.filter
    }

    fn select_folder_view(&mut self, view: FolderView, cx: &mut Context<Self>) {
        if (self.rename.is_some() || self.draft.is_some() || self.editing)
            && !self.save_before_window_close(cx)
        {
            return;
        }
        self.show_trash = false;
        self.editing = false;
        self.clear_editor();
        self.filter = view;
        self.list_page = 1;
        self.reload();
        cx.notify();
    }

    fn folder_notes(&self, _: &App) -> Vec<FolderNote> {
        self.entries.iter().map(document_note).collect()
    }

    fn save_folder(
        &mut self,
        id: Option<String>,
        name: String,
        add: Vec<String>,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let folder = self
            .folder_store()?
            .save_folder(id.as_deref(), &name, &add, &remove)?;
        self.select_folder_view(
            FolderView::saved(folder.id, id.is_some() || !add.is_empty()),
            cx,
        );
        Ok(())
    }

    fn delete_folder(&mut self, id: String, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let result = self
            .folder_store()
            .and_then(|mut store| store.delete_folder(&id));
        if result.is_err() {
            self.data.update(cx, |data, cx| {
                data.show_error(getnotic_i18n::tr("Could not delete folder."), cx)
            });
            return result;
        }
        self.select_folder_view(FolderView::Folders, cx);
        Ok(())
    }

    fn save_folder_memberships(
        &mut self,
        note_id: String,
        add: Option<String>,
        remove: Vec<String>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.folder_store()?
            .change_folders(&note_id, add.as_deref(), &remove)?;
        self.reload();
        cx.notify();
        Ok(())
    }
}

impl Page for DocumentsPage {
    fn title(&self, _cx: &App) -> SharedString {
        getnotic_i18n::tr("Text notes").into()
    }

    fn leading(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editing && !self.show_trash {
            return Some(self.folder_heading("Text notes", cx));
        }
        if !self.editing || self.selected.is_none() {
            return None;
        }
        let page = cx.entity();
        Some(
            super::back_button("document-back", cx.lb().text)
                .on_click(move |_, _, cx| Self::return_from_detail(&page, cx))
                .into_any_element(),
        )
    }

    fn toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = cx.entity();
        let e = crate::ui::echo::echo(cx);
        let compact = self.filter.compact_toolbar(window);
        let compact_import = compact && self.filter.id().is_some();
        let toolbar = div().flex().min_w_0().items_center().gap(px(8.));
        let toolbar = toolbar.when(
            !self.editing && !self.show_trash && self.filter != FolderView::Folders,
            |toolbar| {
                toolbar.child(
                    Input::new(&self.search)
                        .w(if compact { px(140.) } else { px(192.) })
                        .prefix(ui::icon(Ico::Search, px(14.), e.muted))
                        .cleanable(true),
                )
            },
        );
        let toolbar = toolbar.when(!self.editing, |toolbar| {
            toolbar
                .when(self.show_trash, |toolbar| {
                    toolbar.child(
                        Button::new("document-return-from-trash")
                            .outline()
                            .small()
                            .h(metric::CONTROL_HEIGHT)
                            .border_color(e.border)
                            .bg(e.card)
                            .text_color(e.text)
                            .label(getnotic_i18n::tr("My documents"))
                            .on_click({
                                let page = page.clone();
                                move |_, _, cx| page.update(cx, |page, cx| page.show_list(cx))
                            }),
                    )
                })
                .when(!self.show_trash, |toolbar| {
                    toolbar
                        .child(
                            Button::new("document-new")
                                .outline()
                                .small()
                                .h(metric::CONTROL_HEIGHT)
                                .border_color(e.border)
                                .bg(e.card)
                                .text_color(e.text)
                                .label(getnotic_i18n::tr("New note"))
                                .on_click({
                                    let page = page.clone();
                                    move |_, window, cx| {
                                        page.update(cx, |page, cx| page.create(window, cx))
                                    }
                                }),
                        )
                        .child(
                            Button::new("document-import")
                                .outline()
                                .small()
                                .h(metric::CONTROL_HEIGHT)
                                .border_color(e.border)
                                .bg(e.card)
                                .text_color(e.text)
                                .when(compact_import, |button| {
                                    button
                                        .w(metric::CONTROL_HEIGHT)
                                        .icon(ui::violet_icon(Ico::Upload))
                                        .accessibility_label(getnotic_i18n::tr("Local import"))
                                        .tooltip(getnotic_i18n::tr("Local import"))
                                })
                                .when(!compact_import, |button| {
                                    button.label(getnotic_i18n::tr("Local import"))
                                })
                                .on_click({
                                    let page = page.clone();
                                    move |_, window, cx| {
                                        page.update(cx, |page, cx| page.import(window, cx))
                                    }
                                }),
                        )
                        .children(
                            self.folder_action(cx)
                                .map(|button| button.disabled(self.store.is_none())),
                        )
                })
        });
        let toolbar = toolbar.when(self.editing, |toolbar| {
            toolbar.when(self.selected.is_some(), |toolbar| {
                let can_ask = self.editor.as_ref().is_some_and(|editor| {
                    let doc = &editor.read(cx).core.doc;
                    !doc.title.text.trim().is_empty() || !doc.plain_text().trim().is_empty()
                });
                toolbar.child(
                    Button::new("document-more")
                        .ghost()
                        .small()
                        .h(metric::CONTROL_HEIGHT)
                        .icon(ui::icon(Ico::Ellipsis, px(16.), e.text))
                        .tooltip(getnotic_i18n::tr("More actions"))
                        .dropdown_menu(move |menu, _, _| {
                            let ask = page.clone();
                            let markdown = page.clone();
                            let pdf = page.clone();
                            menu.when(can_ask, |menu| {
                                menu.item(
                                    PopupMenuItem::new(getnotic_i18n::tr("Ask this note"))
                                        .on_click(move |_, _, cx| {
                                            ask.update(cx, |page, cx| page.ask_document(cx));
                                        }),
                                )
                            })
                            .item(
                                PopupMenuItem::new(getnotic_i18n::tr("Export Markdown")).on_click(
                                    move |_, window, cx| {
                                        markdown.update(cx, |page, cx| {
                                            page.export_markdown(window, cx)
                                        });
                                    },
                                ),
                            )
                            .item(
                                PopupMenuItem::new(getnotic_i18n::tr("Export PDF")).on_click(
                                    move |_, window, cx| {
                                        pdf.update(cx, |page, cx| page.export_pdf(window, cx));
                                    },
                                ),
                            )
                        }),
                )
            })
        });
        Some(toolbar.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppHandle;
    use getnotic_core::{Library, LibraryPaths, Settings};

    #[gpui::test]
    fn text_note_folders_share_the_picker_and_keep_prior_memberships(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let (id, _) = store.create().unwrap();
        let old = store
            .create_folder("Archive of quarterly reviews and working notes")
            .unwrap();
        store.set_folder(&id, Some(&old.id)).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            cx.set_global(AppHandle(data));
        });
        let mut documents = None;
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
            documents = Some(page.clone());
            let host = crate::shell::PageWithToolbar::new(page, cx);
            gpui_kit::component::Root::new(host, window, cx)
        });
        let page = documents.unwrap();
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        let click = |view: &mut gpui::VisualTestContext, selector| {
            let bounds = view
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            view.simulate_click(bounds.center(), Default::default());
            view.run_until_parked();
            view.update(|window, cx| window.draw(cx).clear(cx));
        };
        view.simulate_resize(gpui_kit::size(px(720.), px(640.)));
        view.update(|window, cx| window.draw(cx).clear(cx));
        assert!(view.debug_bounds("Text notes").unwrap().bottom() <= metric::TOOLBAR_HEIGHT);
        assert_eq!(
            view.debug_bounds("note-columns").unwrap().top(),
            metric::TOOLBAR_HEIGHT
        );
        click(&mut view, "folder-link-0-0");
        assert!(view.debug_bounds("meeting-folder-edit").unwrap().right() <= px(720.));
        view.update(|_, cx| assert_eq!(page.read(cx).filter.id(), Some(old.id.as_str())));
        click(&mut view, "meeting-folder-back");
        click(&mut view, "meeting-folder-create");
        view.simulate_input("Work");
        click(&mut view, "meeting-folder-note-0");
        click(&mut view, "meeting-folder-save");
        view.update(|_, cx| assert_eq!(page.read(cx).entries[0].meta.folder_ids().count(), 2));
        click(&mut view, "meeting-folder-edit");
        click(&mut view, "meeting-folder-note-0");
        click(&mut view, "meeting-folder-save");
        assert!(view.debug_bounds("folder-link-0-0").is_none());
        click(&mut view, "meeting-folder-back");
        click(&mut view, "Text notes");
        click(&mut view, "document-actions-0");
        view.simulate_keystrokes("down enter");
        view.update(|window, cx| window.draw(cx).clear(cx));
        click(&mut view, "folder-choice-1");
        click(&mut view, "folder-membership-save");
        assert!(view.debug_bounds("folder-link-0-1").is_some());
        let persisted = Store::open_at(root.path().join("documents"))
            .unwrap()
            .list();
        assert_eq!(persisted[0].meta.folder_ids().count(), 2);
        assert_eq!(persisted[0].id, id);
        click(&mut view, "document-actions-0");
        view.simulate_keystrokes("down enter");
        view.update(|window, cx| window.draw(cx).clear(cx));
        click(&mut view, "meeting-folder-membership-new");
        view.simulate_input("Project");
        click(&mut view, "meeting-folder-save");
        view.update(|_, cx| {
            let page = page.read(cx);
            let project = page.folders.iter().find(|f| f.name == "Project").unwrap();
            assert!(project.note_ids.contains(&id));
            assert_eq!(page.filter.id(), Some(project.id.as_str()));
            let mut store = page.folder_store().unwrap();
            for i in page.folders.len()..16 {
                store.create_folder(&format!("Folder {i}")).unwrap();
            }
        });
        click(&mut view, "meeting-folder-back");
        assert!(view.debug_bounds("meeting-folder-open-14").is_some());
        assert!(view.debug_bounds("meeting-folder-open-15").is_none());
        list_table::click_control(&mut view, "history-next");
        assert!(view.debug_bounds("meeting-folder-open-0").is_some());
        assert!(view.debug_bounds("meeting-folder-open-1").is_none());
        view.update(|_, cx| {
            page.update(cx, |page, cx| {
                page.delete_folder(page.folders[15].id.clone(), cx).unwrap();
            });
        });
        view.update(|window, cx| window.draw(cx).clear(cx));
        assert!(view.debug_bounds("meeting-folder-open-14").is_some());
        view.update(|_, cx| assert_eq!(page.read(cx).folder_page, 1));
    }

    #[gpui::test]
    fn document_and_trash_lists_fill_the_pane(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let store = Store::open_at(root.path().join("documents")).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            cx.set_global(AppHandle(data));
        });
        let mut documents = None;
        let window = cx.add_window(|window, cx| {
            let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
            documents = Some(page.clone());
            gpui_kit::component::Root::new(page, window, cx)
        });
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        crate::ui::list_table::assert_fills_pane(&mut view);
        assert!(view.debug_bounds("history-footer").is_none());
        let documents = documents.unwrap();
        view.update(|_, cx| {
            documents.update(cx, |page, cx| {
                {
                    let mut store = page.folder_store().unwrap();
                    for i in 0..11 {
                        let (id, _) = store.create().unwrap();
                        store.rename(&id, &format!("Note {i}")).unwrap();
                    }
                }
                page.reload();
                cx.notify();
            });
        });
        list_table::assert_fills_pane(&mut view);
        assert!(view.debug_bounds("document-actions-9").is_some());
        assert!(view.debug_bounds("document-actions-10").is_none());
        list_table::click_control(&mut view, "history-next");
        assert!(view.debug_bounds("document-actions-0").is_some());
        assert!(view.debug_bounds("document-actions-1").is_none());
        view.update(|window, cx| {
            let search = documents.read(cx).search.clone();
            search.update(cx, |input, cx| input.replace_all("Note", window, cx));
        });
        view.run_until_parked();
        view.update(|window, cx| window.draw(cx).clear(cx));
        view.update(|_, cx| assert_eq!(documents.read(cx).query, "Note"));
        assert!(view.debug_bounds("document-actions-9").is_some());
        view.update(|_, cx| documents.update(cx, |page, cx| page.open_trash(cx)));
        crate::ui::list_table::assert_fills_pane(&mut view);
    }

    #[gpui::test]
    fn empty_trash_requires_confirmation_and_refreshes_the_list(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let (id, _) = store.create().unwrap();
        store.delete(&id, None).unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            crate::theme::apply(false, None, cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            cx.set_global(AppHandle(data));
        });
        let window = cx.add_window(|window, cx| {
            let documents = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
            let settings =
                cx.new(|cx| super::super::settings::SettingsPage::new(window, documents, cx));
            gpui_kit::component::Root::new(settings, window, cx)
        });
        let mut view = gpui::VisualTestContext::from_window(window.into(), cx);
        view.simulate_resize(gpui::size(px(800.), px(760.)));
        view.update(|window, cx| window.draw(cx).clear(cx));
        let click = |view: &mut gpui::VisualTestContext, selector| {
            let bounds = view
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            view.simulate_click(bounds.center(), Default::default());
            view.run_until_parked();
            view.update(|window, cx| window.draw(cx).clear(cx));
        };
        let trash_len = || {
            Store::open_at(root.path().join("documents"))
                .unwrap()
                .list_trash()
                .len()
        };
        click(&mut view, "settings-trash");
        click(&mut view, "document-empty-trash");
        assert_eq!(trash_len(), 1);
        click(&mut view, "document-purge-cancel");
        assert_eq!(trash_len(), 1);
        click(&mut view, "document-empty-trash");
        click(&mut view, "document-purge-confirm");
        assert_eq!(trash_len(), 0);
        click(&mut view, "document-empty-trash");
        assert!(view.debug_bounds("document-purge-confirm").is_none());
    }

    #[test]
    fn markdown_export_copies_images_to_a_named_sibling_directory() {
        let root = tempfile::tempdir().unwrap();
        let library = root.path().join("library");
        std::fs::create_dir_all(library.join("assets")).unwrap();
        let image = library.join("assets/photo.png");
        image::RgbImage::from_pixel(2, 2, image::Rgb([12, 34, 56]))
            .save(&image)
            .unwrap();
        let doc = Document {
            blocks: vec![getnotic_document_core::model::Block::new(
                BlockKind::Image {
                    src_kind: "src".into(),
                    src: image.to_string_lossy().into_owned(),
                    width: None,
                    height: None,
                    caption: Some("Photo".into()),
                    crop: None,
                },
                Default::default(),
            )],
            ..Default::default()
        };
        let markdown = root.path().join("Story notes.md");
        assert_eq!(
            write_markdown_export(&doc, &library, &markdown, false).unwrap(),
            0
        );
        let text = std::fs::read_to_string(&markdown).unwrap();
        assert!(text.contains("![Photo](Story%20notes.assets/photo.png)"));
        let asset = root.path().join("Story notes.assets/photo.png");
        assert_eq!(
            std::fs::read(&asset).unwrap(),
            std::fs::read(&image).unwrap()
        );
        assert!(write_markdown_export(&doc, &library, &markdown, false).is_err());
        assert_eq!(
            write_markdown_export(&doc, &library, &markdown, true).unwrap(),
            0
        );
        std::fs::write(&asset, b"unrelated file").unwrap();
        assert!(write_markdown_export(&doc, &library, &markdown, true).is_err());
        assert_eq!(std::fs::read(&asset).unwrap(), b"unrelated file");
        assert_eq!(std::fs::read_to_string(&markdown).unwrap(), text);
    }

    #[gpui::test]
    fn changing_reading_mode_saves_metadata_and_refreshes_documents(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let (id, _) = store.create().unwrap();
        cx.update(|cx| {
            gpui_kit::init(cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Documents, cx));
            cx.set_global(AppHandle(data));
        });
        let page = cx
            .add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
                page.update(cx, |page, cx| page.open(id.clone(), window, cx));
                let editor = page.read(cx).editor.clone().unwrap();
                editor.update(cx, |_, cx| cx.emit(EditorEvent::Mode(true)));
                page
            })
            .unwrap();
        cx.update(|cx| {
            let page = page.read(cx);
            assert!(
                page.entries
                    .iter()
                    .any(|entry| entry.id == id && entry.meta.reading)
            );
        });
        let reopened = Store::open_at(root.path().join("documents")).unwrap();
        assert!(
            reopened
                .search_entries()
                .unwrap()
                .iter()
                .any(|entry| entry.id == id && entry.meta.reading)
        );
    }

    #[gpui::test]
    fn new_note_is_only_saved_after_editing(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let folder = store.create_folder("Work").unwrap();
        let filter = FolderView::Folder(folder.id.clone());
        cx.update(|cx| {
            gpui_kit::init(cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            data.update(cx, |data, cx| data.navigate(Section::Documents, cx));
            cx.set_global(AppHandle(data));
        });
        cx.add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
                page.update(cx, |page, cx| {
                    page.select_folder_view(filter, cx);
                    page.create(window, cx);
                });
                assert!(page.read(cx).editing);
                let store = page.read(cx).store.clone().unwrap();
                page.update(cx, |page, cx| page.save_editor_event(cx));
                assert!(store.borrow().search_entries().unwrap().is_empty());
                DocumentsPage::return_from_detail(&page, cx);
                assert!(!page.read(cx).editing);
                assert!(store.borrow().search_entries().unwrap().is_empty());

                page.update(cx, |page, cx| page.create(window, cx));
                assert!(store.borrow().search_entries().unwrap().is_empty());
                let editor = page.read(cx).editor.clone().unwrap();
                editor.update(cx, |editor, cx| editor.set_title("Only a title", cx));
                DocumentsPage::return_from_detail(&page, cx);
                let entries = store.borrow().search_entries().unwrap();
                assert_eq!(entries.len(), 1);
                assert_eq!(entries[0].title, "Only a title");
                assert_eq!(entries[0].meta.folder_id, Some(folder.id));

                page.update(cx, |page, cx| page.create(window, cx));
                let editor = page.read(cx).editor.clone().unwrap();
                editor.update(cx, |editor, _| {
                    editor.core.doc.blocks =
                        vec![getnotic_document_core::model::Block::text("Only a body")];
                });
                page.update(cx, |page, cx| page.save_editor_event(cx));
                DocumentsPage::return_from_detail(&page, cx);
                let entries = store.borrow().search_entries().unwrap();
                assert_eq!(entries.len(), 2);
                assert!(
                    entries
                        .iter()
                        .any(|entry| entry.body.trim() == "Only a body")
                );
            })
            .unwrap();
    }

    #[gpui::test]
    fn document_from_downloads_returns_to_downloads(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let (id, _) = store.create().unwrap();
        let (second, _) = store.create().unwrap();
        let data = cx.update(|cx| {
            gpui_kit::init(cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            cx.set_global(AppHandle(data.clone()));
            data
        });
        cx.add_window(|_, _| gpui_kit::Empty)
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
                data.update(cx, |data, cx| {
                    data.navigate(Section::Downloads, cx);
                    data.open_document(id.clone(), cx);
                });
                page.update(cx, |page, cx| {
                    page.open(id.clone(), window, cx);
                    page.open(second, window, cx);
                });
                DocumentsPage::return_from_detail(&page, cx);
                assert_eq!(data.read(cx).section, Section::Documents);
                let restored = data.update(cx, |data, _| data.document_focus.take());
                assert_eq!(restored.as_deref(), Some(id.as_str()));
                page.update(cx, |page, cx| page.open(restored.unwrap(), window, cx));
                DocumentsPage::return_from_detail(&page, cx);
                assert_eq!(data.read(cx).section, Section::Downloads);
            })
            .unwrap();
    }

    #[gpui::test]
    fn returning_from_document_detail_saves_and_shows_list(cx: &mut gpui_kit::TestAppContext) {
        let root = tempfile::tempdir().unwrap();
        let library = Library::open(LibraryPaths::new(root.path().join("meetings"))).unwrap();
        let mut store = Store::open_at(root.path().join("documents")).unwrap();
        let (id, _) = store.create().unwrap();
        let data = cx.update(|cx| {
            gpui_kit::init(cx);
            let data = cx.new(|_| AppData::new(library, Settings::default()));
            cx.set_global(AppHandle(data.clone()));
            data.update(cx, |data, cx| {
                data.document_focus = Some(id.clone());
                data.navigate(Section::Documents, cx);
            });
            data
        });
        let window = cx.add_window(|_, _| gpui_kit::Empty);
        window
            .update(cx, |_, window, cx| {
                let page = cx.new(|cx| DocumentsPage::with_store(Ok(store), window, cx));
                page.update(cx, |page, cx| page.open(id.clone(), window, cx));
                assert!(page.read(cx).editing);
                let editor = page.read(cx).editor.clone().unwrap();
                editor.update(cx, |editor, cx| editor.set_title("Edited note", cx));

                DocumentsPage::return_from_detail(&page, cx);

                assert!(!page.read(cx).editing);
                assert_eq!(data.read(cx).section, Section::Documents);
                assert!(data.read(cx).document_focus.is_none());
                let store = page.read(cx).store.as_ref().unwrap().borrow();
                assert_eq!(
                    store.load_for_edit(&id, false).unwrap().title.text,
                    "Edited note"
                );
            })
            .unwrap();
    }
}

impl Render for DocumentsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if getnotic_document_editor::theme::set_dark(crate::theme::is_dark(
            self.data.read(cx).settings.app_theme,
            window.appearance(),
        )) {
            if let Some(editor) = &self.editor {
                editor.update(cx, |editor, cx| editor.refresh_theme(cx));
            }
        }
        let editing = !self.show_trash && self.editing && self.editor.is_some();
        let content = if editing {
            self.editor
                .clone()
                .expect("editing requires an open document")
                .into_any_element()
        } else {
            self.render_list(cx)
        };
        let is_save_error = self.save_error.is_some();
        let error = self.save_error.clone().or_else(|| self.error.clone());
        let page = cx.entity();
        let selected_title = self.selected.as_ref().and_then(|id| {
            self.entries
                .iter()
                .find(|entry| &entry.id == id)
                .map(|entry| entry.title.clone())
        });
        let title_visible = self.floating_title_visible;
        let floating_title = selected_title.map(|title| {
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .max_w(px(560.))
                        .min_w_0()
                        .px(px(16.))
                        .py(px(8.))
                        .bg(cx.lb().window)
                        .border_1()
                        .border_color(cx.lb().separator)
                        .rounded(px(6.))
                        .text_center()
                        .text_size(ty::BODY)
                        .text_color(cx.lb().text)
                        .truncate()
                        .child(title),
                )
                .opacity(if self.floating_title_visible { 1. } else { 0. })
                .with_animation(
                    "floating-document-title",
                    Animation::new(std::time::Duration::from_millis(180)),
                    move |this, delta| this.opacity(if title_visible { delta } else { 1. - delta }),
                )
        });
        let error_notice = error.map(|error| {
            div()
                .absolute()
                .bottom(px(16.))
                .left(px(280.))
                .max_w(px(600.))
                .bg(cx.lb().elevated)
                .border_1()
                .border_color(cx.lb().separator)
                .rounded(px(8.))
                .px(px(12.))
                .py(px(8.))
                .child(
                    gpui_kit::component::h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_size(ty::SECONDARY)
                                .text_color(cx.lb().attention_text)
                                .child(error),
                        )
                        .when(is_save_error, |row| {
                            row.child(
                                Button::new("document-save-retry")
                                    .small()
                                    .primary()
                                    .label(getnotic_i18n::tr("Retry"))
                                    .on_click({
                                        let page = page.clone();
                                        move |_, _, cx| {
                                            page.update(cx, |page, cx| {
                                                if let Err(err) = page.save_selected(cx) {
                                                    page.save_error = Some(
                                                        getnotic_i18n::format(
                                                            "Could not save document: {0}. Use Command/Ctrl+S to retry.",
                                                            &[("0", format!("{err:#}"))],
                                                        )
                                                        .into(),
                                                    );
                                                }
                                                cx.notify();
                                            });
                                        }
                                    }),
                            )
                        })
                        .when(!is_save_error, |row| {
                            row.child(
                                ui::controls::bordered("document-error-dismiss", "×").on_click(
                                    move |_, _, cx| {
                                        page.update(cx, |page, cx| {
                                            page.error = None;
                                            cx.notify();
                                        });
                                    },
                                ),
                            )
                        }),
                )
        });
        gpui_kit::component::v_flex()
            .size_full()
            .bg(cx.lb().window)
            .child(
                div()
                    .relative()
                    .size_full()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                        let dy = match event.delta {
                            ScrollDelta::Pixels(point) => f32::from(point.y),
                            ScrollDelta::Lines(point) => point.y,
                        };
                        if dy < 0. {
                            this.floating_title_visible = false;
                        } else if dy > 0. {
                            this.floating_title_visible = true;
                        }
                        cx.notify();
                    }))
                    .child(content)
                    .when(editing, |this| {
                        this.when_some(floating_title, |this, title| this.child(title))
                    }),
            )
            .when_some(error_notice, |d, error| d.child(error))
    }
}
