//! Search Everywhere (`Double Shift` / `Ctrl+Shift+F`), Recent Files (`Ctrl+E`),
//! Go to Line (`Ctrl+G`), overlay dismissal, and keyboard shortcut routing for `CodeWorkbenchView`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use aio_code::{
    CodeKernel, CodeLanguage, EndpointEntry, EndpointIndex, SubprojectKey, detect_subproject_root,
};
use gpui::{App, Context, Focusable as _, Keystroke, Window};
use gpui_component::input::Position;

use super::git;
use super::icons::is_previewable_markup_path;
use super::{
    CodeKeyOutcome, CodeOverlay, CodeWorkbenchEvent, CodeWorkbenchView, EditorPane,
    MarkdownViewMode, SearchEverywhereItem, SearchEverywhereTab, SearchResultKind,
    format_clean_host_path, strip_workspace_prefix,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorSearchAction {
    /// Open or re-invoke `EditorState::open_search` (syncs editor selection & focuses search field).
    Open,
    /// Toggle replace visibility without clobbering a query the user typed inside `SearchPanel`.
    SetReplaceMode(bool),
    /// Leave the active search panel untouched so a custom typed query is never overwritten.
    KeepCurrent,
}

fn decide_editor_search_action(
    session_open: bool,
    current_replace_mode: bool,
    requested_replace_mode: bool,
    editor_focused: bool,
    editor_selection_differs_from_query: bool,
) -> EditorSearchAction {
    if !session_open || editor_focused {
        return EditorSearchAction::Open;
    }
    if current_replace_mode != requested_replace_mode {
        return EditorSearchAction::SetReplaceMode(requested_replace_mode);
    }
    if editor_selection_differs_from_query {
        EditorSearchAction::KeepCurrent
    } else {
        EditorSearchAction::Open
    }
}

impl CodeWorkbenchView {
    pub fn open_search_everywhere(
        &mut self,
        tab: SearchEverywhereTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_workspace().is_none() {
            self.set_transient_notice("请先打开一个工作区", 3, cx);
            cx.notify();
            return;
        }
        self.overlay = Some(CodeOverlay::SearchEverywhere);
        self.search_tab = tab;
        self.search_selection.reset();
        self.overlay_error = None;
        self.search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        self.refresh_search_everywhere(window, cx);
        cx.notify();
    }

    pub fn switch_search_everywhere_tab(
        &mut self,
        tab: SearchEverywhereTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_tab = tab;
        self.search_selection.reset();
        self.refresh_search_everywhere(window, cx);
        cx.notify();
    }

    pub fn refresh_search_everywhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace().cloned() else {
            self.search_results.clear();
            self.search_loading = false;
            return;
        };
        let ws_root = ws.root();
        let query = self.search_input.read(cx).value().trim().to_owned();
        let tab = self.search_tab;
        self.search_seq = self.search_seq.wrapping_add(1);
        let seq = self.search_seq;

        // When query is empty in All/Files mode, immediately show recent files like IDEA!
        // Avoid synchronous `is_file()` syscalls on the UI thread (costly on Windows-to-WSL 9P).
        if query.is_empty() && matches!(tab, SearchEverywhereTab::All | SearchEverywhereTab::Files) {
            self.search_results = ws
                .recent_files
                .iter()
                .map(PathBuf::from)
                .take(25)
                .map(|p| {
                    let title = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                    let rel = strip_workspace_prefix(&p, &ws_root)
                        .unwrap_or_else(|| format_clean_host_path(&p));
                    SearchEverywhereItem {
                        kind: SearchResultKind::File,
                        title,
                        subtitle: rel,
                        badge: "最近".to_owned(),
                        path: p,
                        line: None,
                        col: None,
                    }
                })
                .collect();
            self.search_loading = false;
            cx.notify();
            return;
        }

        if query.is_empty() && tab != SearchEverywhereTab::Endpoints {
            self.search_results.clear();
            self.search_loading = false;
            cx.notify();
            return;
        }

        self.search_loading = true;
        cx.notify();

        let kernel = Arc::clone(&self.kernel);
        let index_holder = Arc::clone(&self.workspace_index);
        let endpoint_holder = Arc::clone(&self.endpoint_index);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let items = runtime
                .spawn_blocking(move || -> Vec<SearchEverywhereItem> {
                    let mut out = Vec::new();
                    let index = index_holder.read().ok().and_then(|g| g.clone());
                    let endpoints = endpoint_holder
                        .read()
                        .ok()
                        .and_then(|g| g.clone())
                        .filter(|e| e.root() == ws_root.as_path());

                    let endpoint_to_item = |ep: EndpointEntry| SearchEverywhereItem {
                        kind: SearchResultKind::Endpoint(ep.method),
                        title: ep.path,
                        subtitle: format!("({}) · {}", ep.file_name, ep.handler),
                        badge: if ep.module.is_empty() {
                            ep.framework.label().to_owned()
                        } else {
                            ep.module
                        },
                        path: ep.file_path,
                        line: Some(ep.line),
                        col: Some(ep.col),
                    };

                    match tab {
                        SearchEverywhereTab::All => {
                            let url_like = query.starts_with('/');
                            if url_like
                                && let Some(ep_idx) = endpoints.as_deref()
                            {
                                for ep in ep_idx.search(&query, 18) {
                                    out.push(endpoint_to_item(ep));
                                }
                            }
                            if let Some(idx) = index.as_deref() {
                                for m in CodeKernel::find_files(idx, &query, 14) {
                                    let p = m.path.to_path_buf();
                                    let title = p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| m.rel_path.clone());
                                    out.push(SearchEverywhereItem {
                                        kind: SearchResultKind::File,
                                        title,
                                        subtitle: m.rel_path,
                                        badge: "文件".to_owned(),
                                        path: p,
                                        line: None,
                                        col: None,
                                    });
                                }
                            }
                            if !url_like
                                && let Some(ep_idx) = endpoints.as_deref()
                            {
                                for ep in ep_idx.search(&query, 12) {
                                    out.push(endpoint_to_item(ep));
                                }
                            }
                            if let Some(idx) = index.as_deref() {
                                for s in CodeKernel::find_symbols(idx, &query, false, 14) {
                                    let subtitle = match s.container {
                                        Some(c) if !c.is_empty() => {
                                            format!("{c} · {}:{}", s.rel_path, s.range.start.line + 1)
                                        }
                                        _ => format!("{}:{}", s.rel_path, s.range.start.line + 1),
                                    };
                                    out.push(SearchEverywhereItem {
                                        kind: SearchResultKind::Symbol,
                                        title: s.name,
                                        subtitle,
                                        badge: format!("{:?}", s.kind),
                                        path: s.path.to_path_buf(),
                                        line: Some(s.range.start.line),
                                        col: Some(s.range.start.col),
                                    });
                                }
                            }
                        }
                        SearchEverywhereTab::Files => {
                            if let Some(idx) = index.as_deref() {
                                for m in CodeKernel::find_files(idx, &query, 40) {
                                    let p = m.path.to_path_buf();
                                    let title = p
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| m.rel_path.clone());
                                    out.push(SearchEverywhereItem {
                                        kind: SearchResultKind::File,
                                        title,
                                        subtitle: m.rel_path,
                                        badge: "文件".to_owned(),
                                        path: p,
                                        line: None,
                                        col: None,
                                    });
                                }
                            }
                        }
                        SearchEverywhereTab::Symbols => {
                            if let Some(idx) = index.as_deref() {
                                for s in CodeKernel::find_symbols(idx, &query, false, 40) {
                                    let subtitle = match s.container {
                                        Some(c) if !c.is_empty() => {
                                            format!("{c} · {}:{}", s.rel_path, s.range.start.line + 1)
                                        }
                                        _ => format!("{}:{}", s.rel_path, s.range.start.line + 1),
                                    };
                                    out.push(SearchEverywhereItem {
                                        kind: SearchResultKind::Symbol,
                                        title: s.name,
                                        subtitle,
                                        badge: format!("{:?}", s.kind),
                                        path: s.path.to_path_buf(),
                                        line: Some(s.range.start.line),
                                        col: Some(s.range.start.col),
                                    });
                                }
                            }
                        }
                        SearchEverywhereTab::Endpoints => {
                            let ep_idx = match endpoints {
                                Some(cached) => cached,
                                None => {
                                    let built = Arc::new(EndpointIndex::scan(&ws_root));
                                    if let Ok(mut guard) = endpoint_holder.write() {
                                        *guard = Some(Arc::clone(&built));
                                    }
                                    built
                                }
                            };
                            for ep in ep_idx.search(&query, 50) {
                                out.push(endpoint_to_item(ep));
                            }
                        }
                        SearchEverywhereTab::Text => {
                            if let Ok((files, _)) =
                                kernel.search_in_files(&ws_root, &query, Vec::new(), 60)
                            {
                                for fm in files {
                                    let p = fm.path.to_path_buf();
                                    for lm in fm.matches {
                                        let col = lm
                                            .ranges
                                            .first()
                                            .map(|(s, _)| s + lm.text_offset)
                                            .unwrap_or(0);
                                        out.push(SearchEverywhereItem {
                                            kind: SearchResultKind::TextMatch,
                                            title: lm.text.trim().to_owned(),
                                            subtitle: format!("{}:{}", fm.rel_path, lm.line + 1),
                                            badge: format!("L{}", lm.line + 1),
                                            path: p.clone(),
                                            line: Some(lm.line),
                                            col: Some(col),
                                        });
                                        if out.len() >= 60 {
                                            break;
                                        }
                                    }
                                    if out.len() >= 60 {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    out
                })
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |view, cx| {
                if view.search_seq == seq {
                    view.search_results = items;
                    view.search_selection.reset();
                    view.search_loading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn confirm_search_everywhere_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_results.is_empty() {
            return;
        }
        let idx = self.search_selection.clamped(self.search_results.len());
        let item = self.search_results[idx].clone();
        self.overlay = None;
        let target_pos = item.line.map(|l| (l, item.col.unwrap_or(0)));
        self.open_file(item.path, self.active_pane, target_pos, true, window, cx);
    }

    pub fn open_recent_files_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_workspace().is_none() {
            return;
        }
        self.overlay = Some(CodeOverlay::RecentFiles);
        self.recent_selection.reset();
        self.overlay_error = None;
        self.recent_filter_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn filtered_recent_files(&self, cx: &App) -> Vec<PathBuf> {
        let Some(ws) = self.active_workspace() else {
            return Vec::new();
        };
        let query = self
            .recent_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let ws_root = ws.root();
        // Avoid per-keystroke synchronous `is_file()` syscalls on the UI thread (blocking on WSL 9P).
        ws.recent_files
            .iter()
            .map(PathBuf::from)
            .filter(|p| {
                if query.is_empty() {
                    return true;
                }
                let rel = strip_workspace_prefix(p, &ws_root)
                    .unwrap_or_else(|| format_clean_host_path(p))
                    .to_lowercase();
                rel.contains(&query)
            })
            .collect()
    }

    pub fn confirm_recent_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.filtered_recent_files(cx);
        if items.is_empty() {
            self.overlay = None;
            cx.notify();
            return;
        }
        let idx = self.recent_selection.clamped(items.len());
        let chosen = items[idx].clone();
        self.overlay = None;
        self.open_file(chosen, self.active_pane, None, true, window, cx);
    }

    pub fn open_goto_line_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_file().is_none() {
            return;
        }
        self.overlay = Some(CodeOverlay::GoToLine);
        self.overlay_error = None;
        self.goto_line_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn confirm_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.goto_line_input.read(cx).value().trim().to_string();
        let mut parts = raw.split(':');
        let Some(line_num) = parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|&n| n >= 1)
        else {
            self.overlay_error = Some("请输入有效行号（如 42 或 42:10）".into());
            cx.notify();
            return;
        };
        let col_num = parts
            .next()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1)
            .saturating_sub(1);

        let Some(path) = self.active_file().cloned() else {
            self.overlay = None;
            return;
        };
        self.dismiss_active_diff();
        self.push_current_to_history(cx);
        self.overlay = None;
        self.overlay_error = None;
        if let Some(buf) = self.buffers.get(&path) {
            buf.editor.update(cx, |st, cx| {
                st.set_cursor_position(
                    Position {
                        line: line_num - 1,
                        character: col_num,
                    },
                    window,
                    cx,
                );
            });
        }
        self.push_current_to_history(cx);
        self.persist_state(cx);
        cx.notify();
    }

    pub fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.overlay_error = None;
        self.build.open_settings_dropdown = None;
        self.build.path_picker = None;
        if let Some(path) = self.active_file().cloned()
            && let Some(buf) = self.buffers.get(&path)
        {
            buf.editor.update(cx, |st, cx| st.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn active_subproject_key(&self) -> Option<SubprojectKey> {
        let path = self.active_file()?;
        if let Some(buf) = self.buffers.get(path)
            && let Some(doc) = buf.lsp_doc.lock().expect("doc lock").as_ref()
        {
            return Some(doc.subproject.clone());
        }
        let ws = self.active_workspace()?;
        let lang = self
            .buffers
            .get(path)
            .map(|b| CodeLanguage::from_language_id(&b.language))
            .unwrap_or(CodeLanguage::Other);
        Some(SubprojectKey {
            root: detect_subproject_root(&ws.root(), path, lang),
            language: lang,
        })
    }

    fn has_non_editor_panel_input_focus(&self, window: &Window, cx: &App) -> bool {
        self.git
            .commit_msg_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self
                .git
                .stash_msg_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .git
                .log_search_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
            || self
                .git
                .log_branch_filter_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    /// Opens (or switches mode on) the built-in in-file Find / Replace bar for the active buffer.
    pub fn open_active_editor_search(
        &mut self,
        replace_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.git.active_diff.is_some() || self.has_non_editor_panel_input_focus(window, cx) {
            return false;
        }
        let Some(path) = self.active_file().cloned() else {
            return false;
        };
        self.open_editor_search_for_path(path, replace_mode, window, cx)
    }

    /// Opens (or switches mode on) the built-in in-file Find / Replace bar for a specific buffer.
    ///
    /// - Automatically switches Markdown `Preview` buffers into `Source` mode so the editor and its
    ///   search bar mount immediately.
    /// - Preserves any custom query already typed inside `SearchPanel` when switching between
    ///   Find (`Ctrl+F`) and Replace (`Ctrl+R` / `Ctrl+H`).
    /// - Gracefully degrades to Find-only on readonly buffers with a transient hint.
    pub fn open_editor_search_for_path(
        &mut self,
        path: PathBuf,
        replace_mode: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(buf) = self.buffers.get(&path) else {
            return false;
        };
        let editor = buf.editor.clone();
        let readonly = buf.readonly;

        if is_previewable_markup_path(&path) && self.markdown_mode_for(&path) == MarkdownViewMode::Preview {
            self.set_markdown_mode(path, MarkdownViewMode::Source, cx);
        }

        let effective_replace = replace_mode && !readonly;
        if replace_mode && readonly {
            self.set_transient_notice("当前文件为只读，已打开查找栏", 3, cx);
        }

        editor.update(cx, |st, cx| {
            let session = st.search_session();
            let editor_focused = st.focus_handle(cx).is_focused(window);
            let selected = st.selected_text().to_string();
            let selection_differs = !selected.is_empty() && selected != session.query;
            match decide_editor_search_action(
                session.open,
                session.replace_mode,
                effective_replace,
                editor_focused,
                selection_differs,
            ) {
                EditorSearchAction::Open => st.open_search(effective_replace, cx),
                EditorSearchAction::SetReplaceMode(mode) => st.set_search_replace_mode(mode, cx),
                EditorSearchAction::KeepCurrent => {}
            }
        });
        cx.notify();
        true
    }

    fn close_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let other_pane = if self.active_pane == EditorPane::Primary {
            EditorPane::Split
        } else {
            EditorPane::Primary
        };
        for pane in [self.active_pane, other_pane] {
            if let Some(path) = self.active_file_in_pane(pane).cloned() {
                self.close_tab(&path, pane, window, cx);
                return;
            }
        }
    }

    fn step_active_editor_search(
        &mut self,
        forward: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.git.active_diff.is_some() || self.has_non_editor_panel_input_focus(window, cx) {
            return false;
        }
        let Some(path) = self.active_file().cloned() else {
            return false;
        };
        let Some(buf) = self.buffers.get(&path) else {
            return false;
        };
        let is_active = buf.editor.read(cx).search_session().is_active();
        if !is_active {
            return false;
        }
        let editor = buf.editor.clone();
        editor.update(cx, |st, cx| {
            if forward {
                let _ = st.next_search_match(cx);
            } else {
                let _ = st.previous_search_match(cx);
            }
        });
        true
    }

    /// IDEA-aligned keystroke dispatcher for `DomainTab::Code`.
    pub fn handle_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> CodeKeyOutcome {
        let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
        let alt = keystroke.modifiers.alt;
        let shift = keystroke.modifiers.shift;
        let key = keystroke.key.as_str();

        // IDEA Double Shift: GPUI emits `Keystroke { key: "shift", modifiers: empty }`
        // natively when bare Shift is pressed and released with no intervening keystroke.
        if !ctrl && !alt && !shift && key == "shift" {
            if self.double_shift.on_bare_shift_tap(Instant::now()) {
                if matches!(self.overlay, Some(CodeOverlay::SearchEverywhere)) {
                    self.switch_search_everywhere_tab(self.search_tab.next(), window, cx);
                } else if self.overlay.is_none() {
                    self.open_search_everywhere(SearchEverywhereTab::All, window, cx);
                }
                return CodeKeyOutcome::Handled;
            }
            return CodeKeyOutcome::Ignored;
        }
        self.double_shift.reset();

        if self.context_menu.is_some() && key == "escape" {
            self.context_menu = None;
            cx.notify();
            return CodeKeyOutcome::Handled;
        }

        // Overlay navigation takes priority when a popup is open.
        if let Some(overlay) = &self.overlay {
            if key == "escape" {
                if matches!(overlay, CodeOverlay::AddWorkspace)
                    && self.workspace_browser.update(cx, |b, cx| b.handle_escape(cx))
                {
                    return CodeKeyOutcome::Handled;
                }
                if matches!(overlay, CodeOverlay::BuildSettings) {
                    if self.build.open_settings_dropdown.is_some() {
                        self.build.open_settings_dropdown = None;
                        cx.notify();
                        return CodeKeyOutcome::Handled;
                    }
                    if self.build.path_picker.is_some() {
                        self.close_build_path_picker(cx);
                        return CodeKeyOutcome::Handled;
                    }
                }
                self.close_overlay(window, cx);
                return CodeKeyOutcome::Handled;
            }
            match overlay {
                CodeOverlay::SearchEverywhere => {
                    if key == "tab" {
                        self.switch_search_everywhere_tab(self.search_tab.next(), window, cx);
                        return CodeKeyOutcome::Handled;
                    }
                    let len = self.search_results.len();
                    if self.search_selection.handle_arrow_key(key, len) {
                        cx.notify();
                        return CodeKeyOutcome::Handled;
                    }
                }
                CodeOverlay::RecentFiles => {
                    let len = self.filtered_recent_files(cx).len();
                    if self.recent_selection.handle_arrow_key(key, len) {
                        cx.notify();
                        return CodeKeyOutcome::Handled;
                    }
                }
                CodeOverlay::RunMavenGoal => {
                    let len = self.filtered_maven_goal_items(cx).len();
                    if self.build.run_goal_selection.handle_arrow_key(key, len) {
                        cx.notify();
                        return CodeKeyOutcome::Handled;
                    }
                }
                CodeOverlay::Locations { items, .. } => {
                    let len = items.len();
                    if self.nav_selection.handle_arrow_key(key, len) {
                        cx.notify();
                        return CodeKeyOutcome::Handled;
                    }
                    if len > 0 && key == "enter" {
                        let idx = self.nav_selection.clamped(len);
                        let chosen = items[idx].clone();
                        self.overlay = None;
                        self.open_location(&chosen.location, chosen.subproject, window, cx);
                        return CodeKeyOutcome::Handled;
                    }
                }
                _ => {}
            }
            return CodeKeyOutcome::Ignored;
        }

        // Active Diff view shortcuts (aligned with IntelliJ IDEA):
        // Escape / Ctrl+W / Ctrl+F4 closes; F7 / Alt+Down next diff; Shift+F7 / Alt+Up prev diff;
        // Ctrl+C copies selection (or caret line); Ctrl+A selects active pane;
        // Ctrl+B / Ctrl+Alt+B / Ctrl+U / Alt+F7 code navigation; F4 jump to source; Ctrl+L quote.
        if self.git.active_diff.is_some() {
            if (!ctrl && !alt && !shift && key == "escape")
                || (ctrl && !alt && !shift && (key.eq_ignore_ascii_case("w") || key == "f4"))
            {
                self.close_diff_view(cx);
                return CodeKeyOutcome::Handled;
            }
            if (!ctrl && !alt && !shift && key == "f7")
                || (alt && !ctrl && !shift && key == "down")
            {
                self.diff_jump_hunk(1, cx);
                return CodeKeyOutcome::Handled;
            }
            if (!ctrl && !alt && shift && key == "f7")
                || (alt && !ctrl && !shift && key == "up")
            {
                self.diff_jump_hunk(-1, cx);
                return CodeKeyOutcome::Handled;
            }
            if !self.has_non_editor_panel_input_focus(window, cx) {
                if ctrl
                    && !alt
                    && !shift
                    && key.eq_ignore_ascii_case("c")
                    && self.diff_copy_selection(cx)
                {
                    return CodeKeyOutcome::Handled;
                }
                if ctrl
                    && !alt
                    && !shift
                    && key.eq_ignore_ascii_case("a")
                    && self.diff_select_all(cx)
                {
                    return CodeKeyOutcome::Handled;
                }
                if ctrl && !alt && !shift && key.eq_ignore_ascii_case("b") {
                    self.diff_trigger_code_navigation(
                        super::lsp::CodeNavMode::DeclarationOrUsages,
                        window,
                        cx,
                    );
                    return CodeKeyOutcome::Handled;
                }
                if ctrl && alt && !shift && key.eq_ignore_ascii_case("b") {
                    self.diff_trigger_code_navigation(
                        super::lsp::CodeNavMode::Implementations,
                        window,
                        cx,
                    );
                    return CodeKeyOutcome::Handled;
                }
                if ctrl && !alt && !shift && key.eq_ignore_ascii_case("u") {
                    self.diff_trigger_code_navigation(super::lsp::CodeNavMode::Super, window, cx);
                    return CodeKeyOutcome::Handled;
                }
                if alt && !ctrl && !shift && key == "f7" {
                    self.diff_trigger_code_navigation(super::lsp::CodeNavMode::Usages, window, cx);
                    return CodeKeyOutcome::Handled;
                }
                if !ctrl && !alt && !shift && key == "f4" && self.diff_jump_to_source(window, cx) {
                    return CodeKeyOutcome::Handled;
                }
                if ctrl
                    && !alt
                    && !shift
                    && key.eq_ignore_ascii_case("l")
                    && self.diff_quote_to_agent(cx)
                {
                    return CodeKeyOutcome::Handled;
                }
            }
        }

        // Ctrl+Enter submits Commit when the Commit message box has focus.
        if ctrl
            && !alt
            && !shift
            && key == "enter"
            && self.git.side_tool == git::CodeSideTool::Commit
            && self
                .git
                .commit_msg_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        {
            self.git_commit(false, window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Alt+1: Project sidebar; Alt+0: Commit tool window; Alt+9: Git Log panel (IDEA defaults).
        if alt && !ctrl && !shift && key == "1" {
            self.git.side_tool = git::CodeSideTool::Project;
            return CodeKeyOutcome::ToggleSidebar;
        }
        if alt && !ctrl && !shift && key == "0" {
            self.git.side_tool = git::CodeSideTool::Commit;
            self.refresh_git(cx);
            cx.emit(CodeWorkbenchEvent::EnsureSidebarOpen);
            cx.notify();
            return CodeKeyOutcome::Handled;
        }
        if alt && !ctrl && !shift && key == "9" {
            self.toggle_git_log_panel(cx);
            return CodeKeyOutcome::Handled;
        }
        if alt && !ctrl && !shift && key == "8" {
            self.toggle_build_panel(cx);
            return CodeKeyOutcome::Handled;
        }
        if alt && !ctrl && !shift && key == "7" {
            cx.emit(CodeWorkbenchEvent::ToggleAgentSplit);
            return CodeKeyOutcome::Handled;
        }
        if alt && !ctrl && !shift && key.eq_ignore_ascii_case("z") {
            self.toggle_soft_wrap(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+L: Quote active selection (or current line) into right-side AI Agent conversation.
        if ctrl && !alt && !shift && key.eq_ignore_ascii_case("l") {
            self.quote_file_to_agent(None, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+B: Go to Definition; Ctrl+Alt+B: Go to Implementation; Ctrl+U: Go to Super.
        if ctrl && !alt && !shift && key == "b" {
            self.trigger_code_navigation(false, window, cx);
            return CodeKeyOutcome::Handled;
        }
        if ctrl && alt && !shift && key == "b" {
            self.trigger_code_navigation(true, window, cx);
            return CodeKeyOutcome::Handled;
        }
        if ctrl && !alt && !shift && key == "u" {
            self.trigger_goto_super(window, cx);
            return CodeKeyOutcome::Handled;
        }
        // Alt+F7: Find Usages / Callers (IDEA default).
        if alt && !ctrl && !shift && key == "f7" {
            self.trigger_find_usages(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+Alt+Left / Ctrl+Alt+Right: cross-file navigation history.
        if ctrl && alt && !shift && key == "left" {
            self.navigate_back(window, cx);
            return CodeKeyOutcome::Handled;
        }
        if ctrl && alt && !shift && key == "right" {
            self.navigate_forward(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+Shift+N: Go to File (IDEA)
        if ctrl && !alt && shift && key.eq_ignore_ascii_case("n") {
            self.open_search_everywhere(SearchEverywhereTab::Files, window, cx);
            return CodeKeyOutcome::Handled;
        }
        // Ctrl+N: Go to Class / Symbol (IDEA)
        if ctrl && !alt && !shift && key.eq_ignore_ascii_case("n") {
            self.open_search_everywhere(SearchEverywhereTab::Symbols, window, cx);
            return CodeKeyOutcome::Handled;
        }
        // Ctrl+\: Go to Endpoint / URL Mapping (IDEA)
        if ctrl && !alt && !shift && key == "\\" {
            self.open_search_everywhere(SearchEverywhereTab::Endpoints, window, cx);
            return CodeKeyOutcome::Handled;
        }
        // Ctrl+Shift+F: Find in Files (IDEA)
        if ctrl && !alt && shift && key.eq_ignore_ascii_case("f") {
            self.open_search_everywhere(SearchEverywhereTab::Text, window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+R (IDEA) / Ctrl+H (Windows & Linux) / Cmd+Option+F (macOS): Find & Replace in file.
        let is_replace_shortcut = (ctrl && !alt && !shift && key.eq_ignore_ascii_case("r"))
            || (!cfg!(target_os = "macos")
                && ctrl
                && !alt
                && !shift
                && key.eq_ignore_ascii_case("h"))
            || (cfg!(target_os = "macos")
                && keystroke.modifiers.platform
                && alt
                && !shift
                && key.eq_ignore_ascii_case("f"));
        if is_replace_shortcut && self.open_active_editor_search(true, window, cx) {
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+F: Find in current file.
        if ctrl
            && !alt
            && !shift
            && key.eq_ignore_ascii_case("f")
            && self.open_active_editor_search(false, window, cx)
        {
            return CodeKeyOutcome::Handled;
        }

        // F3 / Shift+F3: Next / Previous search match in active file.
        if !ctrl
            && !alt
            && key.eq_ignore_ascii_case("f3")
            && self.step_active_editor_search(!shift, window, cx)
        {
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+E: Recent Files.
        if ctrl && !alt && !shift && key == "e" {
            self.open_recent_files_popup(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+G: Go to Line.
        if ctrl && !alt && !shift && key == "g" {
            self.open_goto_line_popup(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+S: Save active file.
        if ctrl && !alt && !shift && key == "s" {
            self.save_active_file(false, cx);
            return CodeKeyOutcome::Handled;
        }

        // Ctrl+W / Ctrl+F4: Close current file tab.
        if ctrl && !alt && !shift && (key.eq_ignore_ascii_case("w") || key == "f4") {
            self.close_active_tab(window, cx);
            return CodeKeyOutcome::Handled;
        }

        // Alt+Shift+Right / Alt+Shift+Left: AST smart expand / shrink selection.
        if !ctrl && alt && shift && key == "right" && self.has_editor_focus(window, cx) {
            self.expand_selection(cx);
            return CodeKeyOutcome::Handled;
        }
        if !ctrl && alt && shift && key == "left" && self.has_editor_focus(window, cx) {
            self.shrink_selection(cx);
            return CodeKeyOutcome::Handled;
        }

        // Escape: close any open in-file Find/Replace bar (active pane first, then split pane)
        // and focus the editor cleanly.
        if !ctrl && !alt && !shift && key == "escape" {
            let other_pane = if self.active_pane == EditorPane::Primary {
                EditorPane::Split
            } else {
                EditorPane::Primary
            };
            for pane in [self.active_pane, other_pane] {
                if let Some(path) = self.active_file_in_pane(pane).cloned()
                    && let Some(buf) = self.buffers.get(&path)
                    && buf.editor.read(cx).search_session().open
                {
                    buf.editor.update(cx, |st, cx| {
                        st.close_search(cx);
                        st.focus(window, cx);
                    });
                    return CodeKeyOutcome::Handled;
                }
            }
            if let Some(path) = self.active_file().cloned()
                && let Some(buf) = self.buffers.get(&path)
            {
                buf.editor.update(cx, |st, cx| st.focus(window, cx));
                return CodeKeyOutcome::Handled;
            }
        }

        // IDEA smart editing ergonomics (Smart Backspace, Smart Enter, Ctrl+D/Y//,
        // Shift+Enter, Ctrl+Alt+Enter, Alt+Shift+Up/Down) when a writable editor has focus.
        if self.apply_smart_editor_keystroke(keystroke, window, cx) {
            return CodeKeyOutcome::Handled;
        }

        // PPT slide navigation & zoom when the active tab is a PPT preview.
        if self.git.active_diff.is_none()
            && !self.has_non_editor_panel_input_focus(window, cx)
            && let Some(path) = self.active_file().cloned()
            && let Some(viewer) = self.ppt_viewers.get(&path).cloned()
            && viewer.update(cx, |v, cx| v.handle_keystroke(keystroke, cx))
        {
            return CodeKeyOutcome::Handled;
        }

        CodeKeyOutcome::Ignored
    }
}

#[cfg(test)]
mod search_action_tests {
    use super::{EditorSearchAction, decide_editor_search_action};

    #[test]
    fn closed_session_always_opens_search() {
        assert_eq!(
            decide_editor_search_action(false, false, true, false, true),
            EditorSearchAction::Open
        );
        assert_eq!(
            decide_editor_search_action(false, false, false, true, false),
            EditorSearchAction::Open
        );
    }

    #[test]
    fn focused_editor_always_reopens_to_adopt_new_selection() {
        assert_eq!(
            decide_editor_search_action(true, false, true, true, true),
            EditorSearchAction::Open
        );
        assert_eq!(
            decide_editor_search_action(true, true, true, true, true),
            EditorSearchAction::Open
        );
    }

    #[test]
    fn unfocused_editor_switches_mode_without_clobbering_typed_query() {
        assert_eq!(
            decide_editor_search_action(true, false, true, false, true),
            EditorSearchAction::SetReplaceMode(true)
        );
        assert_eq!(
            decide_editor_search_action(true, true, false, false, true),
            EditorSearchAction::SetReplaceMode(false)
        );
    }

    #[test]
    fn unfocused_editor_same_mode_preserves_custom_query_and_refocuses_when_safe() {
        assert_eq!(
            decide_editor_search_action(true, true, true, false, true),
            EditorSearchAction::KeepCurrent
        );
        assert_eq!(
            decide_editor_search_action(true, true, true, false, false),
            EditorSearchAction::Open
        );
    }
}
