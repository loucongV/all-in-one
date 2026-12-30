//! Buffer, editor-tab, split-pane, external disk hot-reload, index sync, navigation history,
//! and AST selection expand/shrink lifecycle for `CodeWorkbenchView`.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use aio_code::ide_core::LanguageId;
use aio_code::ide_lsp::types::VirtualDocument;
use aio_code::{
    CodeWorkspaceState, NavHistory, NavLocation, SavedCursor, SubprojectKey, load_file_text,
    reload_file_if_changed, save_file_text, scan_gutter_nav_markers, strip_workspace_prefix,
};
use gpui::{App, AppContext as _, Context, Entity, Window};
use gpui_base::input::{GutterColumn, LineDecorationCollection, Position};
use gpui_component::input::{EditorState, InputEvent};

use super::editing;
use super::lsp::{
    CodeDefinitionProvider, CodeHoverProvider, GutterNavDecorationProvider, SharedGutterNavMarkers,
    SharedOpenedDoc, build_show_document_handler,
};
use super::{CodeWorkbenchView, EditorPane, MarkdownViewMode, OpenBuffer, SplitDirection};

impl CodeWorkbenchView {
    /// Creates a configured GPUI `EditorState` entity together with its gutter navigation
    /// decorations, shared by both on-disk files and virtual LSP dependency documents.
    #[allow(clippy::too_many_arguments)]
    fn create_editor_entity(
        &self,
        path_key: PathBuf,
        language: &LanguageId,
        initial_text: String,
        readonly: bool,
        saved_cursor: Option<SavedCursor>,
        lsp_doc: &SharedOpenedDoc,
        gutter_nav_markers: &SharedGutterNavMarkers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<EditorState>, LineDecorationCollection) {
        let factory = self.highlighter_factory.clone();
        let lang_str = language.as_str().to_owned();
        let def_provider = Rc::new(CodeDefinitionProvider {
            file_path: path_key,
            language: language.clone(),
        });
        let hover_provider = Rc::new(CodeHoverProvider {
            kernel: Arc::clone(&self.kernel),
            runtime: self.runtime.clone(),
            doc: Arc::clone(lsp_doc),
        });
        let show_document =
            build_show_document_handler(cx.entity().downgrade(), Arc::clone(lsp_doc));
        let editor_tab_size = editing::tab_size_for_language(language);
        let soft_wrap = self.soft_wrap;

        let editor = cx.new(|cx| {
            let mut state = EditorState::new(window, cx)
                .line_number(true)
                .folding(true)
                .searchable(true)
                .soft_wrap(soft_wrap)
                .indent_guides(true)
                .tab_size(editor_tab_size)
                .context_menu(false)
                .gutter_order([
                    GutterColumn::FoldIcons,
                    GutterColumn::Icons,
                    GutterColumn::LineNumbers,
                    GutterColumn::Decorations,
                ]);
            state.set_highlighter_factory(factory, cx);
            state.set_highlighter(lang_str, cx);
            state.set_readonly(readonly, cx);
            state.lsp_mut().definition_provider = Some(def_provider);
            state.lsp_mut().hover_provider = Some(hover_provider);
            state.lsp_mut().show_document = Some(show_document);
            state
        });

        let gutter_nav_decorations = editor.update(cx, |state, cx| {
            state.set_value(initial_text, window, cx);
            if let Some(cur) = saved_cursor {
                state.set_cursor_position(
                    Position {
                        line: cur.line,
                        character: cur.col,
                    },
                    window,
                    cx,
                );
                if cur.scroll_y > 0.0 {
                    state.set_scroll_y_f64(cur.scroll_y, cx);
                }
            }
            state.create_line_decorations_collection(
                Rc::new(GutterNavDecorationProvider {
                    markers: Arc::clone(gutter_nav_markers),
                }),
                cx,
            )
        });

        (editor, gutter_nav_decorations)
    }

    pub(super) fn ensure_buffer(
        &mut self,
        path: &Path,
        saved_cursor: Option<SavedCursor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        if self.buffers.contains_key(path) {
            return Ok(());
        }
        let ws_root = self
            .active_workspace()
            .map(CodeWorkspaceState::root)
            .unwrap_or_else(|| path.parent().unwrap_or(Path::new("/")).to_path_buf());
        let loaded = load_file_text(&ws_root, path)?;
        let language = self
            .kernel
            .detect_language(path, loaded.text.lines().next());
        let lsp_doc: SharedOpenedDoc = Arc::new(Mutex::new(None));
        let path_owned = path.to_path_buf();
        let gutter_nav_markers: SharedGutterNavMarkers = Arc::new(RwLock::new(
            scan_gutter_nav_markers(&language, &loaded.text),
        ));

        let (editor, gutter_nav_decorations) = self.create_editor_entity(
            path_owned.clone(),
            &language,
            loaded.text.clone(),
            loaded.readonly,
            saved_cursor,
            &lsp_doc,
            &gutter_nav_markers,
            window,
            cx,
        );

        let sub_path = path_owned.clone();
        let sub = cx.subscribe(&editor, move |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(buf) = this.buffers.get_mut(&sub_path)
            {
                // Zero-allocation dirty check (O(1) length mismatch short-circuit) so holding
                // down Backspace never allocates full-file strings per key-repeat.
                let is_dirty = !rope_equals_str(state.read(cx).text(), &buf.saved_text);
                if buf.dirty != is_dirty {
                    buf.dirty = is_dirty;
                    cx.notify();
                }
                buf.selection_stack.clear();

                // Debounce gutter navigation icon rescanning off the UI thread, and only snapshot
                // the text AFTER the debounce timer settles.
                buf.gutter_scan_seq = buf.gutter_scan_seq.wrapping_add(1);
                let seq = buf.gutter_scan_seq;
                let lang = buf.language.clone();
                let markers_slot = Arc::clone(&buf.gutter_nav_markers);
                let path_key = sub_path.clone();
                let runtime = this.runtime.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    let text_snapshot = this
                        .read_with(cx, |view, cx| {
                            view.buffers
                                .get(&path_key)
                                .filter(|b| b.gutter_scan_seq == seq)
                                .map(|b| b.editor.read(cx).text().to_string())
                        })
                        .ok()
                        .flatten();
                    let Some(text_snapshot) = text_snapshot else {
                        return;
                    };
                    let scanned = runtime
                        .spawn_blocking(move || scan_gutter_nav_markers(&lang, &text_snapshot))
                        .await
                        .unwrap_or_default();
                    let _ = this.update(cx, |view, cx| {
                        if view
                            .buffers
                            .get(&path_key)
                            .is_some_and(|b| b.gutter_scan_seq == seq)
                            && let Ok(mut guard) = markers_slot.write()
                            && *guard != scanned
                        {
                            *guard = scanned;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        });

        let lsp_text = loaded.text.clone();
        let lsp_lang = language.clone();
        let lsp_doc_attach = Arc::clone(&lsp_doc);
        let observe_sub = self.observe_editor_selection(path_owned.clone(), &editor, cx);

        self.buffers.insert(
            path_owned.clone(),
            OpenBuffer {
                language,
                editor,
                saved_text: loaded.text,
                dirty: false,
                readonly: loaded.readonly,
                mtime_ms: loaded.mtime_ms,
                disk_len: loaded.disk_len,
                display_title: None,
                description: None,
                virtual_uri: None,
                lsp_doc,
                gutter_nav_markers,
                gutter_scan_seq: 0,
                _gutter_nav_decorations: gutter_nav_decorations,
                selection_stack: Vec::new(),
                last_selection: 0..0,
                last_selection_scroll: gpui::Point::default(),
                _sub: sub,
                _observe_sub: observe_sub,
            },
        );
        self.attach_buffer_to_lsp(path_owned, lsp_text, lsp_lang, lsp_doc_attach, window, cx);
        Ok(())
    }

    pub(super) fn open_loaded_virtual_buffer(
        &mut self,
        subproject: SubprojectKey,
        vdoc: VirtualDocument,
        target_pos: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_current_to_history(cx);
        let key = PathBuf::from(&vdoc.uri);
        if !self.buffers.contains_key(&key) {
            let lsp_doc: SharedOpenedDoc = Arc::new(Mutex::new(None));
            let gutter_nav_markers: SharedGutterNavMarkers = Arc::new(RwLock::new(
                scan_gutter_nav_markers(&vdoc.language_id, &vdoc.text),
            ));

            let (editor, gutter_nav_decorations) = self.create_editor_entity(
                key.clone(),
                &vdoc.language_id,
                vdoc.text.clone(),
                true,
                None,
                &lsp_doc,
                &gutter_nav_markers,
                window,
                cx,
            );
            let sub = cx.subscribe(&editor, |_, _, _: &InputEvent, _| {});

            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();
            let uri_open = vdoc.uri.clone();
            let lang_open = vdoc.language_id.clone();
            let text_open = vdoc.text.clone();
            let lsp_doc_bg = Arc::clone(&lsp_doc);
            cx.spawn(async move |_, _| {
                if let Ok(opened) = runtime
                    .spawn(async move {
                        kernel
                            .lsp_pool()
                            .open_virtual_file(subproject, &uri_open, &lang_open, &text_open)
                            .await
                    })
                    .await
                {
                    *lsp_doc_bg.lock().expect("doc lock") = Some(opened);
                }
            })
            .detach();

            let observe_sub = self.observe_editor_selection(key.clone(), &editor, cx);
            self.buffers.insert(
                key.clone(),
                OpenBuffer {
                    language: vdoc.language_id,
                    editor,
                    saved_text: vdoc.text,
                    dirty: false,
                    readonly: true,
                    mtime_ms: 0.0,
                    disk_len: 0,
                    display_title: Some(vdoc.title),
                    description: vdoc.description,
                    virtual_uri: Some(vdoc.uri),
                    lsp_doc,
                    gutter_nav_markers,
                    gutter_scan_seq: 0,
                    _gutter_nav_decorations: gutter_nav_decorations,
                    selection_stack: Vec::new(),
                    last_selection: 0..0,
                    last_selection_scroll: gpui::Point::default(),
                    _sub: sub,
                    _observe_sub: observe_sub,
                },
            );
        }

        self.dismiss_active_diff();
        let pane = self.active_pane;
        let tab_idx = self.activate_or_append_tab(pane, &key);
        self.scroll_tab_into_view(pane, tab_idx, window, cx);
        self.focus_buffer_at(&key, target_pos, window, cx);
        self.push_current_to_history(cx);
        self.notice = None;
        cx.notify();
    }

    fn activate_or_append_tab(&mut self, pane: EditorPane, path: &Path) -> usize {
        self.pane_mut(pane).activate_or_append(path)
    }

    fn focus_buffer_at(
        &self,
        path: &Path,
        target_pos: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(buf) = self.buffers.get(path) {
            buf.editor.update(cx, |state, cx| {
                if let Some((line, col)) = target_pos {
                    state.set_cursor_position(
                        Position {
                            line,
                            character: col,
                        },
                        window,
                        cx,
                    );
                } else {
                    state.focus(window, cx);
                }
            });
        }
    }

    pub(super) fn tab_scroll_handle(&self, pane: EditorPane) -> &gpui::ScrollHandle {
        &self.pane(pane).tab_scroll
    }

    pub(super) fn scroll_tab_into_view(
        &self,
        pane: EditorPane,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tab_scroll_handle(pane).scroll_to_item(ix);
        // Also scroll on next frame so newly appended tabs are measured before scrolling.
        cx.on_next_frame(window, move |this, _, cx| {
            this.tab_scroll_handle(pane).scroll_to_item(ix);
            cx.notify();
        });
    }

    pub(super) fn ensure_ppt_viewer(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Entity<crate::views::ppt_viewer::PptViewerView> {
        if let Some(existing) = self.ppt_viewers.get(path) {
            return existing.clone();
        }
        let host_path = path.to_path_buf();
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        let display_path = self
            .active_workspace()
            .and_then(|ws| super::strip_workspace_prefix(path, &ws.root()))
            .unwrap_or_else(|| super::format_clean_host_path(path));
        let runtime = self.runtime.clone();
        let weak_code = cx.entity().downgrade();
        let on_fullscreen: crate::views::ppt_viewer::PptFullscreenCallback =
            std::sync::Arc::new(move |snapshot, _window, cx| {
                if let Some(code_view) = weak_code.upgrade() {
                    code_view.update(cx, |_view, cx| {
                        cx.emit(super::CodeWorkbenchEvent::OpenPptFullscreen(
                            snapshot.host_path,
                        ));
                    });
                }
            });
        let viewer = cx.new(|cx| {
            let mut view = crate::views::ppt_viewer::PptViewerView::new(
                host_path,
                title,
                display_path,
                runtime,
                false,
                None,
                cx,
            );
            view.set_on_fullscreen(Some(on_fullscreen));
            view
        });
        self.ppt_viewers.insert(path.to_path_buf(), viewer.clone());
        viewer
    }

    pub fn ppt_viewer_snapshot(
        &self,
        path: &Path,
        cx: &gpui::App,
    ) -> Option<crate::views::ppt_viewer::PptViewerSnapshot> {
        self.ppt_viewers
            .get(path)
            .map(|viewer| viewer.read(cx).snapshot())
    }

    pub fn sync_ppt_viewer_snapshot(
        &mut self,
        snapshot: &crate::views::ppt_viewer::PptViewerSnapshot,
        cx: &mut Context<Self>,
    ) {
        if let Some(viewer) = self.ppt_viewers.get(&snapshot.host_path).cloned() {
            viewer.update(cx, |view, cx| view.apply_snapshot(snapshot, cx));
        }
    }

    pub fn open_file(
        &mut self,
        path: PathBuf,
        pane: EditorPane,
        target_pos: Option<(u32, u32)>,
        record_history: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Canonicalize WSL UNC / `\\?\UNC\` variants back onto the active workspace root
        // so jumping from LSP/ProjectIndex never opens a duplicate tab or breaks breadcrumbs.
        let path = self.normalize_workspace_file_path(path);
        // Always leave Git Diff view when opening a file and invalidate any in-flight async
        // diff load so a late diff response cannot reopen over the freshly opened editor.
        self.dismiss_active_diff();

        if record_history {
            self.push_current_to_history(cx);
        }

        if aio_code::is_ppt_path(&path) {
            self.ensure_ppt_viewer(&path, cx);
            let tab_idx = self.activate_or_append_tab(pane, &path);
            self.active_pane = pane;
            self.scroll_tab_into_view(pane, tab_idx, window, cx);
            if let Some(ws) = self.active_workspace_mut() {
                ws.record_recent(&path.to_string_lossy());
            }
            if record_history {
                self.push_current_to_history(cx);
            }
            self.notice = None;
            self.persist_state(cx);
            cx.notify();
            return;
        }

        let already_open = self.buffers.contains_key(&path);
        let saved_cursor = self
            .active_workspace()
            .and_then(|w| w.cursors.get(&path.to_string_lossy().into_owned()).cloned());
        if let Err(err) = self.ensure_buffer(&path, saved_cursor, window, cx) {
            self.set_notice(err.to_string(), true);
            cx.notify();
            return;
        }
        if already_open {
            self.sync_open_buffers_from_disk(window, cx);
        }

        let tab_idx = self.activate_or_append_tab(pane, &path);
        self.active_pane = pane;
        self.scroll_tab_into_view(pane, tab_idx, window, cx);
        self.focus_buffer_at(&path, target_pos, window, cx);

        if let Some(ws) = self.active_workspace_mut() {
            ws.record_recent(&path.to_string_lossy());
        }
        if record_history {
            self.push_current_to_history(cx);
        }
        self.notice = None;
        self.persist_state(cx);
        cx.notify();
    }

    /// Re-anchors equivalent Windows/WSL UNC path variants (e.g. `\\wsl.localhost\...` vs
    /// `\\?\UNC\wsl.localhost\...` vs `\\wsl$\...`) onto the active workspace root so buffer keys,
    /// tabs, and breadcrumbs stay deduplicated and clean.
    pub(super) fn normalize_workspace_file_path(&self, path: PathBuf) -> PathBuf {
        let Some(ws_root) = self.active_workspace().map(|w| w.root()) else {
            return path;
        };
        if path.starts_with(&ws_root) {
            return path;
        }
        if let Some(rel) = strip_workspace_prefix(&path, &ws_root) {
            let mut anchored = ws_root;
            for seg in rel.split('/').filter(|s| !s.is_empty()) {
                anchored.push(seg);
            }
            return anchored;
        }
        path
    }

    pub fn split_open(
        &mut self,
        path: PathBuf,
        source_pane: EditorPane,
        direction: SplitDirection,
        move_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.split_direction = direction;
        let target_pane = match source_pane {
            EditorPane::Primary => EditorPane::Split,
            EditorPane::Split => EditorPane::Primary,
        };
        let source_tab_count = self.pane(source_pane).tabs.len();
        let target_had_tabs = !self.pane(target_pane).tabs.is_empty();

        self.open_file(path.clone(), target_pane, None, true, window, cx);

        // Only remove from source pane when doing "Split and Move" and it won't collapse the split
        // right back into a single pane.
        if move_tab && (source_tab_count > 1 || target_had_tabs) {
            self.close_tab(&path, source_pane, window, cx);
            self.active_pane = if self.split_pane.tabs.is_empty() {
                EditorPane::Primary
            } else {
                target_pane
            };
            cx.notify();
        }
    }

    pub fn close_tab(
        &mut self,
        path: &Path,
        pane: EditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tabs_matching(pane, |p, _| p == path, window, cx);
    }

    pub fn close_other_tabs(
        &mut self,
        keep_path: &Path,
        pane: EditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tabs_matching(pane, |p, _| p != keep_path, window, cx);
    }

    pub fn close_all_tabs(
        &mut self,
        pane: EditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tabs_matching(pane, |_, _| true, window, cx);
    }

    pub fn close_tabs_to_left(
        &mut self,
        anchor_path: &Path,
        pane: EditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor_idx) = self.pane(pane).index_of(anchor_path) else {
            return;
        };
        self.close_tabs_matching(pane, |_, ix| ix < anchor_idx, window, cx);
    }

    pub fn close_tabs_to_right(
        &mut self,
        anchor_path: &Path,
        pane: EditorPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(anchor_idx) = self.pane(pane).index_of(anchor_path) else {
            return;
        };
        self.close_tabs_matching(pane, |_, ix| ix > anchor_idx, window, cx);
    }

    fn close_tabs_matching(
        &mut self,
        pane: EditorPane,
        should_close: impl Fn(&Path, usize) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let removed = match pane {
            EditorPane::Primary => {
                let removed = prune_pane_tabs(
                    &mut self.primary_pane.tabs,
                    &mut self.primary_pane.active,
                    &should_close,
                );
                if self.primary_pane.tabs.is_empty() && !self.split_pane.tabs.is_empty() {
                    self.primary_pane.promote_from(&mut self.split_pane);
                    self.active_pane = EditorPane::Primary;
                }
                removed
            }
            EditorPane::Split => {
                let removed = prune_pane_tabs(
                    &mut self.split_pane.tabs,
                    &mut self.split_pane.active,
                    &should_close,
                );
                if self.split_pane.tabs.is_empty() {
                    self.active_pane = EditorPane::Primary;
                }
                removed
            }
        };

        if removed.is_empty() {
            return;
        }

        // Drop buffers & PPT viewers no longer referenced by either pane and notify LSP.
        for path in removed {
            let still_open = self.primary_pane.contains(&path) || self.split_pane.contains(&path);
            if !still_open {
                self.ppt_viewers.remove(&path);
                self.markdown_modes.remove(&path);
                if let Some(buf) = self.buffers.remove(&path)
                    && let Some(doc) = buf.lsp_doc.lock().expect("doc lock").clone()
                {
                    let kernel = Arc::clone(&self.kernel);
                    let runtime = self.runtime.clone();
                    runtime.spawn(async move {
                        kernel.lsp_pool().did_close(&doc).await;
                    });
                }
            }
        }

        if let Some(next_path) = self.active_file().cloned()
            && let Some(buf) = self.buffers.get(&next_path)
        {
            buf.editor.update(cx, |state, cx| state.focus(window, cx));
        }

        self.persist_state(cx);
        cx.notify();
    }

    pub fn markdown_mode_for(&self, path: &Path) -> MarkdownViewMode {
        self.markdown_modes
            .get(path)
            .copied()
            .unwrap_or(MarkdownViewMode::Preview)
    }

    pub fn set_markdown_mode(
        &mut self,
        path: PathBuf,
        mode: MarkdownViewMode,
        cx: &mut Context<Self>,
    ) {
        self.markdown_modes.insert(path, mode);
        cx.notify();
    }

    /// Scans all clean (`!dirty`) open buffers off the UI thread and hot-reloads any file
    /// modified externally (e.g. by an AI Agent or Git), preserving cursor & scroll position.
    pub fn sync_open_buffers_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.disk_sync_in_flight {
            return;
        }
        let Some(ws_root) = self.active_workspace().map(CodeWorkspaceState::root) else {
            return;
        };
        let candidates: Vec<(PathBuf, f64, u64)> = self
            .buffers
            .iter()
            .filter(|(_, buf)| !buf.dirty && buf.virtual_uri.is_none())
            .map(|(path, buf)| (path.clone(), buf.mtime_ms, buf.disk_len))
            .collect();
        if candidates.is_empty() {
            return;
        }

        self.disk_sync_in_flight = true;
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let changed = runtime
                .spawn_blocking(move || {
                    let mut out = Vec::new();
                    for (path, mtime_ms, disk_len) in candidates {
                        if let Some(loaded) =
                            reload_file_if_changed(&ws_root, &path, mtime_ms, disk_len)
                        {
                            out.push((path, loaded));
                        }
                    }
                    out
                })
                .await
                .unwrap_or_default();

            let _ = this.update_in(cx, |view, window, cx| {
                view.disk_sync_in_flight = false;
                if changed.is_empty() {
                    return;
                }
                let mut reloaded_any = false;
                for (path, loaded) in changed {
                    if view.apply_reloaded_buffer(&path, loaded, false, window, cx) {
                        reloaded_any = true;
                    }
                }
                if reloaded_any {
                    view.refresh_git(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Explicitly reloads a single buffer from disk (off the UI thread), even if dirty.
    pub fn force_reload_buffer_from_disk(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(viewer) = self.ppt_viewers.get(&path).cloned() {
            viewer.update(cx, |v, cx| v.reload(cx));
            return;
        }
        let Some(ws_root) = self.active_workspace().map(CodeWorkspaceState::root) else {
            return;
        };
        if self
            .buffers
            .get(&path)
            .is_none_or(|buf| buf.virtual_uri.is_some())
        {
            return;
        }
        let runtime = self.runtime.clone();
        let path_bg = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let load_result = runtime
                .spawn_blocking(move || load_file_text(&ws_root, &path_bg))
                .await;
            let _ = this.update_in(cx, |view, window, cx| match load_result {
                Ok(Ok(loaded)) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                    view.apply_reloaded_buffer(&path, loaded, true, window, cx);
                    view.refresh_git(cx);
                    view.set_transient_notice(format!("已从磁盘重新加载 {name}"), 3, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    view.set_notice(format!("重新加载失败: {err}"), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("重新加载异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn apply_reloaded_buffer(
        &mut self,
        path: &Path,
        loaded: aio_code::LoadedFile,
        allow_overwrite_dirty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(buf) = self.buffers.get_mut(path) else {
            return false;
        };
        if buf.dirty && !allow_overwrite_dirty {
            return false;
        }
        buf.mtime_ms = loaded.mtime_ms;
        buf.disk_len = loaded.disk_len;
        if loaded.text == buf.saved_text && !buf.dirty {
            return false;
        }

        let new_text = loaded.text;
        let line_count = new_text.lines().count().max(1) as u32;
        buf.saved_text = new_text.clone();
        buf.dirty = false;
        buf.readonly = loaded.readonly;
        let lsp_doc = buf.lsp_doc.lock().expect("doc lock").clone();

        buf.editor.update(cx, |state, cx| {
            let prev_pos = state.cursor_position();
            let prev_scroll = state.scroll_y_f64();
            state.set_readonly(loaded.readonly, cx);
            state.set_value(new_text.clone(), window, cx);
            let clamped_line = prev_pos.line.min(line_count.saturating_sub(1));
            state.set_cursor_position(
                Position {
                    line: clamped_line,
                    character: prev_pos.character,
                },
                window,
                cx,
            );
            if prev_scroll > 0.0 {
                state.set_scroll_y_f64(prev_scroll, cx);
            }
        });

        if let Some(doc) = lsp_doc {
            let kernel = Arc::clone(&self.kernel);
            let runtime = self.runtime.clone();
            let text_for_lsp = new_text;
            runtime.spawn(async move {
                kernel.lsp_pool().did_save(&doc, &text_for_lsp).await;
            });
        }
        self.refresh_endpoint_index_for_file(path.to_path_buf());
        self.update_project_index_paths(vec![path.to_path_buf()], Vec::new());
        true
    }

    /// Incrementally notifies `ProjectIndex` about saved, reloaded, or removed files so symbol
    /// lookups stay aligned with the live files on disk.
    pub(super) fn update_project_index_paths(&self, changed: Vec<PathBuf>, removed: Vec<PathBuf>) {
        if changed.is_empty() && removed.is_empty() {
            return;
        }
        if let Some(index) = self.workspace_index.read().expect("index lock").clone() {
            index.update(&changed, &removed);
        }
    }

    /// Reconciles `ProjectIndex` against on-disk changes under the active workspace root on a
    /// background thread (e.g. after an Agent turn completes), catching external edits on mounts
    /// like Windows-to-WSL 9P where OS file watchers do not reliably fire.
    pub fn sync_project_index_changes(&self) {
        let Some(index) = self.workspace_index.read().expect("index lock").clone() else {
            return;
        };
        let Some(root) = self.active_workspace().map(CodeWorkspaceState::root) else {
            return;
        };
        if self
            .index_sync_in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let guard = Arc::clone(&self.index_sync_in_flight);
        self.runtime.spawn_blocking(move || {
            let disk_changes = index.disk_changes(&[root]);
            let mut changed = disk_changes.created;
            changed.extend(disk_changes.modified);
            if !changed.is_empty() || !disk_changes.removed.is_empty() {
                index.update(&changed, &disk_changes.removed);
            }
            guard.store(false, Ordering::Release);
        });
    }

    pub fn save_active_file(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get_mut(&path) else {
            return;
        };
        if buf.readonly {
            self.set_notice("外部依赖或只读文件禁止保存", true);
            cx.notify();
            return;
        }
        let current_text = buf.editor.read(cx).value().to_string();
        let lsp_doc = buf.lsp_doc.lock().expect("doc lock").clone();
        match save_file_text(&path, &current_text, Some(buf.mtime_ms), force) {
            Ok(new_mtime) => {
                buf.saved_text = current_text.clone();
                buf.mtime_ms = new_mtime;
                buf.disk_len = current_text.len() as u64;
                buf.dirty = false;
                if let Some(doc) = lsp_doc {
                    let kernel = Arc::clone(&self.kernel);
                    let runtime = self.runtime.clone();
                    runtime.spawn(async move {
                        kernel.lsp_pool().did_save(&doc, &current_text).await;
                    });
                }
                self.refresh_endpoint_index_for_file(path.clone());
                self.update_project_index_paths(vec![path.clone()], Vec::new());
                self.refresh_git(cx);
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.set_transient_notice(format!("已保存 {name}"), 3, cx);
            }
            Err(err) => {
                self.set_notice(err.to_string(), true);
            }
        }
        cx.notify();
    }

    pub fn reload_active_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.active_file().cloned() {
            self.force_reload_buffer_from_disk(path, window, cx);
        }
    }

    pub(super) fn push_current_to_history(&mut self, cx: &App) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get(&path) else {
            return;
        };
        let pos = buf.editor.read(cx).cursor_position();
        self.histories.entry(ws_id).or_default().push(NavLocation {
            path,
            line: pos.line,
            col: pos.character,
        });
    }

    pub fn navigate_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        let loc = self.histories.get_mut(&ws_id).and_then(NavHistory::back);
        if let Some(loc) = loc {
            self.open_file(
                loc.path,
                self.active_pane,
                Some((loc.line, loc.col)),
                false,
                window,
                cx,
            );
        }
    }

    pub fn navigate_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        let loc = self.histories.get_mut(&ws_id).and_then(NavHistory::forward);
        if let Some(loc) = loc {
            self.open_file(
                loc.path,
                self.active_pane,
                Some((loc.line, loc.col)),
                false,
                window,
                cx,
            );
        }
    }

    /// `Alt+Shift+Right`: expands selection along OpenIDEA's Tree-sitter AST ranges.
    pub fn expand_selection(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get_mut(&path) else {
            return;
        };
        let (text, cur_range, cursor) = {
            let state = buf.editor.read(cx);
            (state.value().to_string(), state.selected_range(), state.cursor())
        };
        let ast_ranges = self.kernel.selection_ranges(&buf.language, &text, cursor);
        let next = ast_ranges
            .into_iter()
            .map(|r| {
                let start = pos_to_byte(&text, r.start.line, r.start.col);
                let end = pos_to_byte(&text, r.end.line, r.end.col);
                start..end
            })
            .find(|r| {
                r.start <= cur_range.start
                    && r.end >= cur_range.end
                    && (r.end - r.start) > (cur_range.end - cur_range.start)
            });

        if let Some(target) = next {
            buf.selection_stack.push(cur_range);
            buf.editor.update(cx, |state, cx| {
                state.set_selected_range(target, cx);
            });
            cx.notify();
        }
    }

    /// `Alt+Shift+Left`: shrinks selection back to the previous step.
    pub fn shrink_selection(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get_mut(&path) else {
            return;
        };
        if let Some(prev) = buf.selection_stack.pop() {
            buf.editor.update(cx, |state, cx| {
                state.set_selected_range(prev, cx);
            });
            cx.notify();
        }
    }
}

/// Zero-allocation equality check between a `Rope` and a saved `&str` snapshot.
/// Short-circuits in O(1) on byte-length mismatch (the common case while typing or deleting).
fn rope_equals_str(rope: &ropey::Rope, expected: &str) -> bool {
    if rope.len() != expected.len() {
        return false;
    }
    let mut offset = 0usize;
    for chunk in rope.chunks() {
        let end = offset + chunk.len();
        if expected.get(offset..end) != Some(chunk) {
            return false;
        }
        offset = end;
    }
    offset == expected.len()
}

/// Removes matching tabs from a single pane and selects the nearest remaining active tab.
fn prune_pane_tabs(
    tabs: &mut Vec<PathBuf>,
    active_slot: &mut Option<PathBuf>,
    should_close: &impl Fn(&Path, usize) -> bool,
) -> Vec<PathBuf> {
    let active_pos = active_slot
        .as_ref()
        .and_then(|active| tabs.iter().position(|p| p == active));
    let mut removed = Vec::new();
    let mut kept = Vec::with_capacity(tabs.len());
    for (ix, path) in tabs.drain(..).enumerate() {
        if should_close(&path, ix) {
            removed.push(path);
        } else {
            kept.push(path);
        }
    }
    *tabs = kept;
    if let Some(cur) = active_slot.as_ref()
        && !tabs.contains(cur)
    {
        let idx = active_pos.unwrap_or(0);
        *active_slot = if idx < tabs.len() {
            Some(tabs[idx].clone())
        } else {
            tabs.last().cloned()
        };
    }
    removed
}

/// Converts a 0-based `(line, utf16_col)` position from OpenIDEA AST ranges into a UTF-8 byte offset.
fn pos_to_byte(text: &str, line: u32, col_utf16: u32) -> usize {
    let mut byte_offset = 0usize;
    for (idx, line_str) in text.split('\n').enumerate() {
        if idx as u32 == line {
            let mut u16_acc = 0u32;
            for (local_b, ch) in line_str.char_indices() {
                if u16_acc >= col_utf16 {
                    return byte_offset + local_b;
                }
                u16_acc += ch.len_utf16() as u32;
            }
            return byte_offset + line_str.len();
        }
        byte_offset += line_str.len() + 1;
    }
    text.len()
}
