//! Async Git operations and state transitions on `CodeWorkbenchView`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use aio_code::{
    DiffOptions, GitChangeEntry, GitFileKind, GitRepoInfo, GitRepoSnapshot, ParsedDiff,
    discover_git_repos,
};
use gpui::{App, Context, ListOffset, ScrollStrategy, Window, px};
use gpui_component::{ActiveTheme as _, Theme};

use super::diff_view::{
    build_rendered_diff, compute_max_h_scroll_px, diff_display_row_count, diff_row_height_px,
    display_row_index_for_hunk, find_active_hunk,
};
use super::{
    ActiveDiffView, CodeSideTool, CommitPanelTab, DiffSource, DiffViewMode, GitRemoteOp,
    GitStashOp,
};
use crate::views::code::{CodeOverlay, CodeWorkbenchEvent, CodeWorkbenchView};

impl CodeWorkbenchView {
    /// Switches the left sidebar tab (`Project` / `Commit`) without collapsing when already active.
    pub fn switch_side_tool(&mut self, tool: CodeSideTool, cx: &mut Context<Self>) {
        if self.git.side_tool == tool {
            return;
        }
        self.git.side_tool = tool;
        if tool == CodeSideTool::Commit {
            self.refresh_git(cx);
        }
        cx.notify();
    }

    pub fn select_side_tool(
        &mut self,
        tool: CodeSideTool,
        sidebar_visible: bool,
        cx: &mut Context<Self>,
    ) {
        if self.git.side_tool == tool && sidebar_visible {
            cx.emit(CodeWorkbenchEvent::ToggleSidebar);
            return;
        }
        self.git.side_tool = tool;
        if !sidebar_visible {
            cx.emit(CodeWorkbenchEvent::EnsureSidebarOpen);
        }
        if tool == CodeSideTool::Commit {
            self.refresh_git(cx);
        }
        cx.notify();
    }

    pub fn select_commit_panel_tab(&mut self, tab: CommitPanelTab, cx: &mut Context<Self>) {
        self.git.commit_tab = tab;
        self.git.feedback = None;
        if tab == CommitPanelTab::Stash {
            self.ensure_default_stash_selected(cx);
        }
        cx.notify();
    }

    /// Opens the centered "Create Stash" modal (`CodeOverlay::CreateStash`).
    pub fn open_create_stash_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay_error = None;
        self.git.feedback = None;
        self.git
            .stash_msg_input
            .update(cx, |st, cx| st.focus(window, cx));
        self.overlay = Some(CodeOverlay::CreateStash);
        cx.notify();
    }

    /// Validates any currently selected stash against fresh snapshots and reloads its file
    /// preview if needed; leaves the bottom preview pane collapsed by default when none is selected.
    pub fn ensure_default_stash_selected(&mut self, cx: &mut Context<Self>) {
        let current_valid = self.git.expanded_stash.as_ref().is_some_and(|(root, r)| {
            self.git
                .snapshots
                .iter()
                .any(|s| &s.repo.host_root == root && s.stashes.iter().any(|st| &st.reference == r))
        });
        if current_valid {
            if let Some((root, r)) = self.git.expanded_stash.clone()
                && !self.git.stash_files_cache.contains_key(&(root.clone(), r.clone()))
            {
                self.select_stash(root, r, cx);
            }
        } else {
            self.git.expanded_stash = None;
        }
    }

    pub fn set_diff_view_mode(&mut self, mode: DiffViewMode, cx: &mut Context<Self>) {
        self.git.diff_mode_override = Some(mode);
        if self.git.diff_mode == mode {
            cx.notify();
            return;
        }
        self.git.diff_mode = mode;
        if let Some(ref mut active) = self.git.active_diff {
            active.reset_mode_interaction_state();
        }
        self.sync_diff_wrap_list_counts(false, cx);
        if let Some(hunk_idx) = self.git.active_diff.as_ref().and_then(|d| d.active_hunk) {
            self.diff_scroll_to_hunk(hunk_idx, cx);
        } else {
            cx.notify();
        }
    }

    pub fn toggle_diff_soft_wrap(&mut self, cx: &mut Context<Self>) {
        self.git.diff_soft_wrap = !self.git.diff_soft_wrap;
        if let Some(ref mut active) = self.git.active_diff {
            active.h_scroll_px = 0.0;
            active.h_scrollbar_drag = None;
            active.hovered_ctrl_symbol = None;
        }
        self.sync_diff_wrap_list_counts(false, cx);
        if let Some(hunk_idx) = self.git.active_diff.as_ref().and_then(|d| d.active_hunk) {
            self.diff_scroll_to_hunk(hunk_idx, cx);
        } else {
            cx.notify();
        }
    }

    /// Closes any active Git Diff view and bumps `diff_seq` so an in-flight async diff
    /// request can never reopen over a freshly opened code file.
    pub(crate) fn dismiss_active_diff(&mut self) -> bool {
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        self.git.diff_mode_override = None;
        self.git.active_diff.take().is_some()
    }

    pub fn close_diff_view(&mut self, cx: &mut Context<Self>) {
        if self.dismiss_active_diff() {
            cx.notify();
        }
    }

    pub fn toggle_diff_collapse_unchanged(&mut self, cx: &mut Context<Self>) {
        self.git.diff_collapse_unchanged = !self.git.diff_collapse_unchanged;
        if let Some(ref mut active) = self.git.active_diff {
            active.expanded_folds.clear();
        }
        self.sync_diff_wrap_list_counts(false, cx);
        if let Some(hunk_idx) = self.git.active_diff.as_ref().and_then(|d| d.active_hunk) {
            self.diff_scroll_to_hunk(hunk_idx, cx);
        } else {
            cx.notify();
        }
    }

    pub fn toggle_diff_ignore_whitespace(&mut self, cx: &mut Context<Self>) {
        self.git.diff_ignore_whitespace = !self.git.diff_ignore_whitespace;
        self.reload_active_diff(cx);
    }

    pub fn expand_diff_fold(&mut self, fold_id: usize, cx: &mut Context<Self>) {
        if let Some(ref mut active) = self.git.active_diff {
            active.expanded_folds.insert(fold_id);
        }
        self.sync_diff_wrap_list_counts(true, cx);
        cx.notify();
    }

    /// Synchronizes both variable-height `ListState` handles (`sbs_wrap_list` and `uni_wrap_list`)
    /// with the exact visible display row count and current editor font row height so automatic
    /// mode switches, font-size changes, and hunk jumps stay aligned.
    pub(crate) fn sync_diff_wrap_list_counts(&mut self, preserve_scroll: bool, cx: &App) {
        let collapse = self.git.diff_collapse_unchanged;
        let row_height = diff_row_height_px(f32::from(cx.theme().mono_font_size));
        let Some(ref active) = self.git.active_diff else {
            return;
        };
        let Some(ref rendered) = active.rendered else {
            active.sbs_wrap_list.reset(0);
            active.uni_wrap_list.reset(0);
            return;
        };
        let sbs_count = diff_display_row_count(
            rendered,
            DiffViewMode::SideBySide,
            collapse,
            &active.expanded_folds,
        );
        let uni_count = diff_display_row_count(
            rendered,
            DiffViewMode::Unified,
            collapse,
            &active.expanded_folds,
        );
        let sync_one = |list: &gpui::ListState, count: usize| {
            let prev_top = preserve_scroll.then(|| list.logical_scroll_top().item_ix);
            list.reset_with_uniform_height(count, px(row_height));
            if let Some(top) = prev_top
                && count > 0
            {
                list.scroll_to(ListOffset {
                    item_ix: top.min(count.saturating_sub(1)),
                    offset_in_item: px(0.0),
                });
            }
        };
        sync_one(&active.sbs_wrap_list, sbs_count);
        sync_one(&active.uni_wrap_list, uni_count);
    }

    pub(crate) fn diff_max_h_scroll(&self, active: &ActiveDiffView, cx: &App) -> f32 {
        let Some(ref rendered) = active.rendered else {
            return 0.0;
        };
        let mode = self.git.diff_mode;
        let max_cols = match mode {
            DiffViewMode::SideBySide => rendered.max_sbs_line_cols,
            DiffViewMode::Unified => rendered.max_uni_line_cols,
        };
        let mono_px = f32::from(cx.theme().mono_font_size);
        compute_max_h_scroll_px(
            active.viewport_bounds_x.get().1,
            mode,
            max_cols,
            mono_px,
        )
    }

    pub(crate) fn diff_scroll_horizontal_by(&mut self, delta_px: f32, cx: &mut Context<Self>) {
        if self.git.diff_soft_wrap {
            return;
        }
        let max_h = self
            .git
            .active_diff
            .as_ref()
            .map(|a| self.diff_max_h_scroll(a, cx))
            .unwrap_or(0.0);
        if let Some(ref mut active) = self.git.active_diff {
            let next = (active.h_scroll_px + delta_px).clamp(0.0, max_h);
            if (next - active.h_scroll_px).abs() > 0.25 {
                active.h_scroll_px = next;
                cx.notify();
            }
        }
    }

    pub(crate) fn diff_set_horizontal_scroll(&mut self, target_px: f32, cx: &mut Context<Self>) {
        if self.git.diff_soft_wrap {
            return;
        }
        let max_h = self
            .git
            .active_diff
            .as_ref()
            .map(|a| self.diff_max_h_scroll(a, cx))
            .unwrap_or(0.0);
        if let Some(ref mut active) = self.git.active_diff {
            let next = target_px.clamp(0.0, max_h);
            if (next - active.h_scroll_px).abs() > 0.25 {
                active.h_scroll_px = next;
                cx.notify();
            }
        }
    }

    pub(super) fn diff_file_nav_count(&self) -> usize {
        let Some(active) = self.git.active_diff.as_ref() else {
            return 0;
        };
        match &active.source {
            DiffSource::WorkingTree { kind } => {
                let include_untracked =
                    self.git.show_unversioned || *kind == GitFileKind::Untracked;
                self.git
                    .snapshots
                    .iter()
                    .flat_map(|s| s.changes.iter())
                    .filter(|c| include_untracked || c.primary_kind() != GitFileKind::Untracked)
                    .count()
            }
            DiffSource::Stash { stash_ref } => self
                .git
                .stash_files_cache
                .get(&(active.repo_root.clone(), stash_ref.clone()))
                .map_or(0, Vec::len),
            DiffSource::Commit { hash, .. } => {
                if self.git.selected_commit_hash.as_deref() == Some(hash.as_str()) {
                    self.git.selected_commit_files.len()
                } else {
                    0
                }
            }
        }
    }

    fn diff_sibling_files(&self, active: &ActiveDiffView) -> Vec<DiffFileEntry> {
        match &active.source {
            DiffSource::WorkingTree { kind } => collect_working_diff_files(
                &self.git.snapshots,
                self.git.show_unversioned,
                *kind == GitFileKind::Untracked,
            ),
            DiffSource::Stash { stash_ref } => self
                .git
                .stash_files_cache
                .get(&(active.repo_root.clone(), stash_ref.clone()))
                .map(|files| {
                    files
                        .iter()
                        .map(|f| DiffFileEntry {
                            repo_root: active.repo_root.clone(),
                            rel_path: f.rel_path.clone(),
                            source: DiffSource::Stash {
                                stash_ref: stash_ref.clone(),
                            },
                        })
                        .collect()
                })
                .unwrap_or_default(),
            DiffSource::Commit { hash, short_hash } => {
                if self.git.selected_commit_hash.as_deref() == Some(hash.as_str()) {
                    self.git
                        .selected_commit_files
                        .iter()
                        .map(|f| DiffFileEntry {
                            repo_root: active.repo_root.clone(),
                            rel_path: f.rel_path.clone(),
                            source: DiffSource::Commit {
                                hash: hash.clone(),
                                short_hash: short_hash.clone(),
                            },
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
        }
    }

    pub fn diff_jump_hunk(&mut self, delta: isize, cx: &mut Context<Self>) {
        if delta == 0 {
            return;
        }
        let Some(active) = self.git.active_diff.as_ref() else {
            return;
        };
        if active.loading {
            return;
        }
        let hunk_count = active
            .rendered
            .as_ref()
            .map_or(0, |r| r.hunks.len());
        let cur = active.active_hunk;
        let files = self.diff_sibling_files(active);
        let current_file_idx = files
            .iter()
            .position(|f| f.repo_root == active.repo_root && f.rel_path == active.rel_path);
        let navigable_files = if current_file_idx.is_some() {
            files.len()
        } else {
            0
        };

        match resolve_hunk_step(cur, hunk_count, delta, navigable_files) {
            HunkStepOutcome::StayHunk(next_hunk) => {
                self.diff_scroll_to_hunk(next_hunk, cx);
            }
            HunkStepOutcome::SwitchFile {
                file_delta,
                landing,
            } => {
                if let Some(cur_idx) = current_file_idx
                    && !files.is_empty()
                {
                    let n = files.len() as isize;
                    let next_idx = ((cur_idx as isize + file_delta).rem_euclid(n)) as usize;
                    if let Some(target) = files.get(next_idx).cloned() {
                        self.open_diff_file_entry(target, landing, cx);
                    }
                }
            }
            HunkStepOutcome::Noop => {}
        }
    }

    fn open_diff_file_entry(
        &mut self,
        entry: DiffFileEntry,
        landing: DiffInitialHunk,
        cx: &mut Context<Self>,
    ) {
        match entry.source {
            DiffSource::WorkingTree { kind } => {
                let repo = self
                    .git
                    .repo_by_root(&entry.repo_root)
                    .cloned()
                    .unwrap_or_else(|| GitRepoInfo::from_host_root(entry.repo_root));
                self.open_working_diff_for_repo(repo, entry.rel_path, kind, landing, cx);
            }
            DiffSource::Stash { stash_ref } => {
                self.open_stash_diff_with_landing(
                    entry.repo_root,
                    stash_ref,
                    entry.rel_path,
                    landing,
                    cx,
                );
            }
            DiffSource::Commit { hash, short_hash } => {
                self.open_commit_diff_with_landing(
                    entry.repo_root,
                    hash,
                    short_hash,
                    entry.rel_path,
                    landing,
                    cx,
                );
            }
        }
    }

    pub fn diff_scroll_to_hunk(&mut self, hunk_idx: usize, cx: &mut Context<Self>) {
        let mode = self.git.diff_mode;
        let collapse = self.git.diff_collapse_unchanged;
        let soft_wrap = self.git.diff_soft_wrap;
        if let Some(ref mut active) = self.git.active_diff
            && let Some(ref rendered) = active.rendered
            && hunk_idx < rendered.hunks.len()
        {
            active.active_hunk = Some(hunk_idx);
            if let Some(disp_row) = display_row_index_for_hunk(
                rendered,
                mode,
                collapse,
                &active.expanded_folds,
                hunk_idx,
            ) {
                if soft_wrap {
                    let target = ListOffset {
                        item_ix: disp_row.saturating_sub(4),
                        offset_in_item: px(0.0),
                    };
                    match mode {
                        DiffViewMode::SideBySide => active.sbs_wrap_list.scroll_to(target),
                        DiffViewMode::Unified => active.uni_wrap_list.scroll_to(target),
                    }
                } else {
                    match mode {
                        DiffViewMode::SideBySide => {
                            active
                                .sbs_scroll
                                .scroll_to_item_strict(disp_row, ScrollStrategy::Center);
                        }
                        DiffViewMode::Unified => {
                            active
                                .uni_scroll
                                .scroll_to_item_strict(disp_row, ScrollStrategy::Center);
                        }
                    }
                }
            }
            cx.notify();
        }
    }

    pub fn reload_active_diff(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.git.active_diff.clone() else {
            return;
        };
        match active.source {
            DiffSource::WorkingTree { kind } => {
                self.open_working_diff(active.repo_root, active.rel_path, kind, cx);
            }
            DiffSource::Stash { stash_ref } => {
                self.open_stash_diff(active.repo_root, stash_ref, active.rel_path, cx);
            }
            DiffSource::Commit { hash, short_hash } => {
                self.open_commit_diff(active.repo_root, hash, short_hash, active.rel_path, cx);
            }
        }
    }

    /// Reverts a single diff hunk in the working tree (IDEA center-gutter `»` button),
    /// refreshes any open buffer for that file, and reloads the active Diff view.
    pub fn diff_revert_hunk(&mut self, hunk_id: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active) = self.git.active_diff.clone() else {
            return;
        };
        let DiffSource::WorkingTree { .. } = active.source else {
            return;
        };
        let Some(hunk) = find_active_hunk(&active, hunk_id) else {
            return;
        };
        let Some(repo) = self.git.repo_by_root(&active.repo_root).cloned() else {
            return;
        };
        let rel_path = active.rel_path.clone();
        let full_path = repo.host_file_path(&rel_path);
        let reload_ws_root = self
            .buffers
            .contains_key(&full_path)
            .then(|| {
                self.active_workspace()
                    .map(|w| w.root())
                    .unwrap_or_else(|| PathBuf::from("/"))
            });
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let rel_for_git = rel_path.clone();
            let full_for_load = full_path.clone();
            let res = runtime
                .spawn(async move {
                    repo.revert_working_hunk(&rel_for_git, &hunk).await?;
                    let reloaded = if let Some(ws_root) = reload_ws_root {
                        tokio::task::spawn_blocking(move || {
                            aio_code::load_file_text(&ws_root, &full_for_load).ok()
                        })
                        .await
                        .ok()
                        .flatten()
                    } else {
                        None
                    };
                    Ok::<_, anyhow::Error>(reloaded)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(Ok(reloaded)) => {
                    if let Some(loaded) = reloaded {
                        this.apply_reloaded_buffer(&full_path, loaded, true, window, cx);
                    }
                    this.set_transient_notice("已撤销该处差异块".to_owned(), 2, cx);
                    this.refresh_git(cx);
                    this.reload_active_diff(cx);
                }
                Ok(Err(err)) => {
                    this.set_transient_notice(format!("撤销差异块失败：{err}"), 4, cx);
                }
                Err(err) => {
                    this.set_transient_notice(format!("撤销差异块失败：{err}"), 4, cx);
                }
            });
        })
        .detach();
    }

    pub fn select_active_git_repo(&mut self, repo_root: PathBuf, cx: &mut Context<Self>) {
        if self.git.active_repo_root.as_ref() == Some(&repo_root) {
            return;
        }
        self.git.active_repo_root = Some(repo_root);
        if self.git.log_open {
            self.refresh_git_log(cx);
        }
        if matches!(self.overlay, Some(CodeOverlay::GitBranches)) || self.git.log_open {
            self.refresh_git_branches(cx);
        }
        cx.notify();
    }

    /// Re-discovers Git repos in the active workspace and refreshes status + stashes asynchronously.
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace() else {
            self.git.clear_for_workspace();
            cx.notify();
            return;
        };
        let ws_root = ws.root();
        self.git.refresh_seq = self.git.refresh_seq.wrapping_add(1);
        let seq = self.git.refresh_seq;
        self.git.loading = true;
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    let repos = tokio::task::spawn_blocking(move || discover_git_repos(&ws_root))
                        .await
                        .unwrap_or_default();
                    let mut snapshots = Vec::with_capacity(repos.len());
                    for repo in &repos {
                        match repo.load_snapshot().await {
                            Ok(snap) => snapshots.push(snap),
                            Err(err) => {
                                tracing::warn!(repo = %repo.name, %err, "git status failed");
                            }
                        }
                    }
                    (repos, snapshots)
                })
                .await;

            let Ok((repos, snapshots)) = result else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if this.git.refresh_seq != seq {
                    return;
                }
                this.git.loading = false;
                this.git.repos = repos;
                this.git.snapshots = snapshots;

                // Keep active repo if still present; otherwise match active file's repo or first repo.
                let active_still_valid = this
                    .git
                    .active_repo_root
                    .as_ref()
                    .is_some_and(|r| this.git.repos.iter().any(|repo| &repo.host_root == r));
                if !active_still_valid {
                    let by_file = this.active_file().and_then(|file| {
                        this.git
                            .repos
                            .iter()
                            .find(|repo| file.starts_with(&repo.host_root))
                            .map(|repo| repo.host_root.clone())
                    });
                    this.git.active_repo_root = by_file
                        .or_else(|| this.git.repos.first().map(|r| r.host_root.clone()));
                }

                this.git.sync_checked_with_snapshots();

                if this.git.commit_tab == CommitPanelTab::Stash {
                    this.ensure_default_stash_selected(cx);
                }

                if this.git.log_open && this.git.log_commits.is_empty() && !this.git.repos.is_empty()
                {
                    this.refresh_git_log(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_git_file_checked(
        &mut self,
        repo_root: PathBuf,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        let key = (repo_root, rel_path);
        if self.git.checked_files.contains(&key) {
            self.git.checked_files.remove(&key);
            self.git.unchecked_files.insert(key);
        } else {
            self.git.unchecked_files.remove(&key);
            self.git.checked_files.insert(key);
        }
        cx.notify();
    }

    pub fn toggle_git_group_checked(
        &mut self,
        entries: Vec<(PathBuf, String)>,
        check_all: bool,
        cx: &mut Context<Self>,
    ) {
        for key in entries {
            if check_all {
                self.git.unchecked_files.remove(&key);
                self.git.checked_files.insert(key);
            } else {
                self.git.checked_files.remove(&key);
                self.git.unchecked_files.insert(key);
            }
        }
        cx.notify();
    }

    pub fn open_working_diff(
        &mut self,
        repo_root: PathBuf,
        rel_path: String,
        kind: GitFileKind,
        cx: &mut Context<Self>,
    ) {
        self.open_working_diff_with_target_line(repo_root, rel_path, kind, None, cx);
    }

    /// Resolves `host_path` to its owning Git repository, opens the Commit sidebar, and opens
    /// the IDEA-style Diff directly scrolled to the hunk closest to `target_line` (1-based).
    /// When the workspace repos haven't been discovered yet, falls back to async `spawn_blocking`
    /// discovery so the UI thread never stalls on WSL UNC filesystem scans.
    pub fn open_working_diff_by_host_path(
        &mut self,
        host_path: PathBuf,
        target_line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matched = find_repo_for_host_path(&self.git.repos, &host_path);
        if let Some((repo, rel_path)) = matched {
            self.activate_working_diff_for_repo(repo, rel_path, target_line, cx);
            return;
        }

        let ws_root = self.active_workspace().map(|w| w.root());
        let expected_ws = ws_root.clone();
        let fallback_parent = host_path.parent().map(PathBuf::from);
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let host_for_bg = host_path.clone();
            let (discovered, matched) = runtime
                .spawn_blocking(move || {
                    let ws_repos = ws_root
                        .as_deref()
                        .map(discover_git_repos)
                        .unwrap_or_default();
                    if let Some(hit) = find_repo_for_host_path(&ws_repos, &host_for_bg) {
                        return (ws_repos, Some(hit));
                    }
                    // Also check the file's own parent repo when the file lives outside discovered
                    // workspace repos (e.g. a sibling worktree or nested repo).
                    let parent_repos = fallback_parent
                        .as_deref()
                        .map(discover_git_repos)
                        .unwrap_or_default();
                    let hit = find_repo_for_host_path(&parent_repos, &host_for_bg);
                    let repos = if ws_repos.is_empty() {
                        parent_repos
                    } else {
                        ws_repos
                    };
                    (repos, hit)
                })
                .await
                .unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let current_ws = this.active_workspace().map(|w| w.root());
                if this.git.diff_seq != seq || current_ws != expected_ws {
                    return;
                }
                if !discovered.is_empty() && this.git.repos.is_empty() {
                    this.git.repos = discovered;
                }
                if let Some((repo, rel_path)) = matched {
                    this.activate_working_diff_for_repo(repo, rel_path, target_line, cx);
                } else {
                    let target_pos = target_line.map(|line| (line.saturating_sub(1), 0));
                    this.open_file(
                        host_path,
                        crate::views::code::EditorPane::Primary,
                        target_pos,
                        true,
                        window,
                        cx,
                    );
                    this.set_transient_notice("该文件不在 Git 仓库中，已打开源文件".to_owned(), 3, cx);
                }
            });
        })
        .detach();
    }

    fn activate_working_diff_for_repo(
        &mut self,
        repo: GitRepoInfo,
        rel_path: String,
        target_line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let kind = self
            .git
            .find_change(&repo.host_root, &rel_path)
            .map(GitChangeEntry::primary_kind)
            .unwrap_or(GitFileKind::Modified);

        self.git.active_repo_root = Some(repo.host_root.clone());
        self.git.side_tool = CodeSideTool::Commit;
        self.git.commit_tab = CommitPanelTab::Commit;
        cx.emit(CodeWorkbenchEvent::EnsureSidebarOpen);
        self.refresh_git(cx);
        let landing = target_line.map_or(DiffInitialHunk::First, DiffInitialHunk::NearestLine);
        self.open_working_diff_for_repo(repo, rel_path, kind, landing, cx);
    }

    pub fn open_working_diff_with_target_line(
        &mut self,
        repo_root: PathBuf,
        rel_path: String,
        kind: GitFileKind,
        target_line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let repo = self
            .git
            .repo_by_root(&repo_root)
            .cloned()
            .unwrap_or_else(|| GitRepoInfo::from_host_root(repo_root));
        let landing = target_line.map_or(DiffInitialHunk::First, DiffInitialHunk::NearestLine);
        self.open_working_diff_for_repo(repo, rel_path, kind, landing, cx);
    }

    fn open_working_diff_for_repo(
        &mut self,
        repo: GitRepoInfo,
        rel_path: String,
        kind: GitFileKind,
        landing: DiffInitialHunk,
        cx: &mut Context<Self>,
    ) {
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView::new_loading(
            repo.host_root.clone(),
            repo.name.clone(),
            rel_path.clone(),
            DiffSource::WorkingTree { kind },
        ));
        cx.notify();

        let runtime = self.runtime.clone();
        let kernel = Arc::clone(&self.kernel);
        let theme = Arc::clone(&Theme::global(cx).highlight_theme);
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let diff = repo
                        .diff_working_file_with_options(&rel_path, kind, opts)
                        .await?;
                    let rendered = if !diff.is_binary && !diff.is_empty() {
                        Some(build_rendered_diff(&diff, &rel_path, &kernel, &theme))
                    } else {
                        None
                    };
                    anyhow::Ok((diff, rendered))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git.diff_seq != seq {
                    return;
                }
                let mut target_hunk = None;
                if let Some(ref mut view) = this.git.active_diff {
                    view.loading = false;
                    match res {
                        Ok(Ok((diff, rendered))) => {
                            if let Some(ref r) = rendered
                                && !r.hunks.is_empty()
                            {
                                target_hunk = Some(resolve_initial_hunk(&diff, r.hunks.len(), landing));
                            }
                            view.diff = Arc::new(diff);
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
                this.sync_diff_wrap_list_counts(false, cx);
                if let Some(hunk_idx) = target_hunk {
                    this.diff_scroll_to_hunk(hunk_idx, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_stash_diff(
        &mut self,
        repo_root: PathBuf,
        stash_ref: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        self.open_stash_diff_with_landing(
            repo_root,
            stash_ref,
            rel_path,
            DiffInitialHunk::First,
            cx,
        );
    }

    fn open_stash_diff_with_landing(
        &mut self,
        repo_root: PathBuf,
        stash_ref: String,
        rel_path: String,
        landing: DiffInitialHunk,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView::new_loading(
            repo.host_root.clone(),
            repo.name.clone(),
            rel_path.clone(),
            DiffSource::Stash {
                stash_ref: stash_ref.clone(),
            },
        ));
        cx.notify();

        let runtime = self.runtime.clone();
        let kernel = Arc::clone(&self.kernel);
        let theme = Arc::clone(&Theme::global(cx).highlight_theme);
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let diff = repo
                        .diff_stash_file_with_options(&stash_ref, &rel_path, opts)
                        .await?;
                    let rendered = if !diff.is_binary && !diff.is_empty() {
                        Some(build_rendered_diff(&diff, &rel_path, &kernel, &theme))
                    } else {
                        None
                    };
                    anyhow::Ok((diff, rendered))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git.diff_seq != seq {
                    return;
                }
                let mut target_hunk = None;
                if let Some(ref mut view) = this.git.active_diff {
                    view.loading = false;
                    match res {
                        Ok(Ok((diff, rendered))) => {
                            if let Some(ref r) = rendered
                                && !r.hunks.is_empty()
                            {
                                target_hunk = Some(resolve_initial_hunk(&diff, r.hunks.len(), landing));
                            }
                            view.diff = Arc::new(diff);
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
                this.sync_diff_wrap_list_counts(false, cx);
                if let Some(hunk_idx) = target_hunk {
                    this.diff_scroll_to_hunk(hunk_idx, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_commit_diff(
        &mut self,
        repo_root: PathBuf,
        hash: String,
        short_hash: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        self.open_commit_diff_with_landing(
            repo_root,
            hash,
            short_hash,
            rel_path,
            DiffInitialHunk::First,
            cx,
        );
    }

    fn open_commit_diff_with_landing(
        &mut self,
        repo_root: PathBuf,
        hash: String,
        short_hash: String,
        rel_path: String,
        landing: DiffInitialHunk,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView::new_loading(
            repo.host_root.clone(),
            repo.name.clone(),
            rel_path.clone(),
            DiffSource::Commit {
                hash: hash.clone(),
                short_hash,
            },
        ));
        cx.notify();

        let runtime = self.runtime.clone();
        let kernel = Arc::clone(&self.kernel);
        let theme = Arc::clone(&Theme::global(cx).highlight_theme);
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let diff = repo
                        .diff_commit_file_with_options(&hash, &rel_path, opts)
                        .await?;
                    let rendered = if !diff.is_binary && !diff.is_empty() {
                        Some(build_rendered_diff(&diff, &rel_path, &kernel, &theme))
                    } else {
                        None
                    };
                    anyhow::Ok((diff, rendered))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git.diff_seq != seq {
                    return;
                }
                let mut target_hunk = None;
                if let Some(ref mut view) = this.git.active_diff {
                    view.loading = false;
                    match res {
                        Ok(Ok((diff, rendered))) => {
                            if let Some(ref r) = rendered
                                && !r.hunks.is_empty()
                            {
                                target_hunk = Some(resolve_initial_hunk(&diff, r.hunks.len(), landing));
                            }
                            view.diff = Arc::new(diff);
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
                this.sync_diff_wrap_list_counts(false, cx);
                if let Some(hunk_idx) = target_hunk {
                    this.diff_scroll_to_hunk(hunk_idx, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn git_commit(&mut self, push_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.in_flight_op.is_some() {
            return;
        }
        let message = self.git.commit_msg_input.read(cx).value().to_string();
        if message.trim().is_empty() {
            self.git.feedback = Some(("请先输入提交信息".to_owned(), true));
            cx.notify();
            return;
        }

        // Group checked files by repository root so multi-repo workspaces commit cleanly per repo.
        let mut by_repo: HashMap<PathBuf, Vec<String>> = HashMap::new();
        for snap in &self.git.snapshots {
            for change in &snap.changes {
                let key = (change.repo_root.clone(), change.rel_path.clone());
                if self.git.checked_files.contains(&key) {
                    by_repo
                        .entry(change.repo_root.clone())
                        .or_default()
                        .push(change.rel_path.clone());
                }
            }
        }

        let amend = self.git.amend;
        if by_repo.is_empty() {
            if amend {
                if let Some(repo) = self.git.active_repo() {
                    by_repo.insert(repo.host_root.clone(), Vec::new());
                }
            } else {
                self.git.feedback = Some(("请至少勾选一个要提交的文件".to_owned(), true));
                cx.notify();
                return;
            }
        }

        let tasks: Vec<(GitRepoInfo, Vec<String>)> = by_repo
            .into_iter()
            .filter_map(|(root, paths)| {
                self.git
                    .repo_by_root(&root)
                    .cloned()
                    .map(|repo| (repo, paths))
            })
            .collect();
        if tasks.is_empty() {
            self.git.feedback = Some(("未检测到有效的 Git 仓库".to_owned(), true));
            cx.notify();
            return;
        }

        self.git.feedback = None;
        self.git.in_flight_op = Some(if push_after {
            "正在提交并推送...".to_owned()
        } else {
            "正在提交...".to_owned()
        });
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let mut summaries = Vec::new();
                    for (repo, paths) in tasks {
                        let summary = repo.commit(&paths, &message, amend).await?;
                        if push_after {
                            repo.push().await?;
                            summaries.push(format!("{}: 已提交并推送", repo.name));
                        } else {
                            summaries.push(format!("{}: {summary}", repo.name));
                        }
                    }
                    Ok::<String, anyhow::Error>(summaries.join("；"))
                })
                .await;

            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(summary)) => {
                        this.git.commit_msg_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                        this.git.amend = false;
                        this.dismiss_active_diff();
                        this.git.feedback = None;
                        this.set_transient_notice(summary, 4, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_rollback_entries(
        &mut self,
        repo_root: PathBuf,
        entries: Vec<GitChangeEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git.in_flight_op.is_some() || entries.is_empty() {
            return;
        }
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        let count = entries.len();
        let open_rolled_paths: Vec<PathBuf> = entries
            .iter()
            .map(|e| repo.host_file_path(&e.rel_path))
            .filter(|p| self.buffers.contains_key(p))
            .collect();
        let reload_ws_root = self
            .active_workspace()
            .map(|w| w.root())
            .unwrap_or_else(|| PathBuf::from("/"));
        self.git.in_flight_op = Some(format!("正在回滚 {count} 个文件..."));
        self.git.feedback = None;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    repo.rollback_files(&entries).await?;
                    let reloaded = if open_rolled_paths.is_empty() {
                        Vec::new()
                    } else {
                        tokio::task::spawn_blocking(move || {
                            open_rolled_paths
                                .into_iter()
                                .filter_map(|p| {
                                    aio_code::load_file_text(&reload_ws_root, &p)
                                        .ok()
                                        .map(|loaded| (p, loaded))
                                })
                                .collect::<Vec<_>>()
                        })
                        .await
                        .unwrap_or_default()
                    };
                    Ok::<_, anyhow::Error>(reloaded)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(reloaded)) => {
                        // Apply preloaded disk contents to any open editor buffers without UI-thread I/O.
                        for (full_path, loaded) in reloaded {
                            this.apply_reloaded_buffer(&full_path, loaded, true, window, cx);
                        }
                        if let Some(ref active) = this.git.active_diff
                            && active.repo_root == repo_root
                        {
                            this.dismiss_active_diff();
                        }
                        let msg = format!("已回滚 {count} 个文件");
                        this.git.feedback = None;
                        this.set_transient_notice(msg, 3, cx);
                        this.refresh_git(cx);
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_rollback_checked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(snap) = self.git.active_snapshot() else {
            return;
        };
        let repo_root = snap.repo.host_root.clone();
        let entries: Vec<GitChangeEntry> = snap
            .changes
            .iter()
            .filter(|c| {
                self.git
                    .checked_files
                    .contains(&(c.repo_root.clone(), c.rel_path.clone()))
            })
            .cloned()
            .collect();
        if entries.is_empty() {
            self.git.feedback = Some(("请先勾选要回滚的文件".to_owned(), true));
            cx.notify();
            return;
        }
        self.git_rollback_entries(repo_root, entries, window, cx);
    }

    pub fn git_stash_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.in_flight_op.is_some() {
            return;
        }
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        let message = self.git.stash_msg_input.read(cx).value().to_string();
        let include_untracked = self.git.stash_include_untracked;
        if matches!(self.overlay, Some(CodeOverlay::CreateStash)) {
            self.close_overlay(window, cx);
        }
        self.git.in_flight_op = Some("正在暂存到 Stash...".to_owned());
        self.git.feedback = None;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.stash_save(&message, &[], include_untracked).await })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(out)) => {
                        this.git.stash_msg_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                        this.git.stash_files_cache.clear();
                        this.git.expanded_stash = None;
                        let msg = if out.is_empty() {
                            "已暂存到 Stash".to_owned()
                        } else {
                            out
                        };
                        this.git.feedback = None;
                        this.set_transient_notice(msg, 3, cx);
                        this.refresh_git(cx);
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_stash(
        &mut self,
        repo_root: PathBuf,
        stash_ref: String,
        cx: &mut Context<Self>,
    ) {
        let key = (repo_root.clone(), stash_ref.clone());
        self.git.expanded_stash = Some(key.clone());
        self.git.stash_files_collapsed = false;
        self.git.stash_files_seq = self.git.stash_files_seq.wrapping_add(1);
        let seq = self.git.stash_files_seq;
        if self.git.stash_files_cache.contains_key(&key) {
            self.git.stash_files_loading = false;
            cx.notify();
            return;
        }
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        self.git.stash_files_loading = true;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.list_stash_files(&stash_ref).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(Ok(files)) = res {
                    this.git.stash_files_cache.insert(key, files);
                }
                if this.git.stash_files_seq == seq {
                    this.git.stash_files_loading = false;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_stash_action(
        &mut self,
        repo_root: PathBuf,
        stash_ref: String,
        op: GitStashOp,
        cx: &mut Context<Self>,
    ) {
        if self.git.in_flight_op.is_some() {
            return;
        }
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        self.git.in_flight_op = Some(op.in_flight_label().to_owned());
        self.git.feedback = None;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    match op {
                        GitStashOp::Apply => repo.stash_apply(&stash_ref).await,
                        GitStashOp::Pop => repo.stash_pop(&stash_ref).await,
                        GitStashOp::Drop => repo.stash_drop(&stash_ref).await,
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(_)) => {
                        this.git.stash_files_cache.clear();
                        this.git.expanded_stash = None;
                        let label = op.done_label();
                        this.git.feedback = None;
                        this.set_transient_notice(label, 3, cx);
                        this.refresh_git(cx);
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_remote_op(&mut self, op: GitRemoteOp, cx: &mut Context<Self>) {
        if self.git.in_flight_op.is_some() {
            return;
        }
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        let label = op.in_flight_label();
        self.git.in_flight_op = Some(label.to_owned());
        self.git.feedback = None;
        self.set_notice(label, false);
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    match op {
                        GitRemoteOp::Pull => repo.pull().await,
                        GitRemoteOp::Push => repo.push().await,
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(out)) => {
                        let done = op.done_label();
                        let msg = if out.is_empty() {
                            done.to_owned()
                        } else {
                            format!("{done}: {}", out.lines().next().unwrap_or(done))
                        };
                        this.git.feedback = None;
                        this.set_transient_notice(msg, 4, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                        this.set_notice(err.to_string(), true);
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                        this.set_notice(err.to_string(), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_git_branches_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.git.repos.is_empty() {
            self.set_transient_notice("当前工作空间未检测到 Git 仓库", 3, cx);
            return;
        }
        self.overlay_error = None;
        self.git.show_checkout_rev_form = false;
        self.git.new_branch_from = None;
        self.git.branch_cascade_repo = None;
        self.git.expanded_branch_menu = None;
        self.git.tracked_branch_submenu_open = false;
        self.overlay = Some(CodeOverlay::GitBranches);
        self.git.branch_filter_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        self.refresh_git_branches(cx);
        cx.notify();
    }

    pub fn refresh_git_branches(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            self.git.branches.clear();
            cx.notify();
            return;
        };
        self.git.branches_seq = self.git.branches_seq.wrapping_add(1);
        let seq = self.git.branches_seq;
        self.git.branches_loading = true;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime.spawn(async move { repo.list_branches().await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.git.branches_seq != seq {
                    return;
                }
                this.git.branches_loading = false;
                match res {
                    Ok(Ok(items)) => this.git.branches = items,
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_checkout_branch(
        &mut self,
        name: String,
        is_remote: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在切换到 {name}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.checkout_branch(&name, is_remote).await.map(|_| name) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.close_overlay(window, cx);
                        this.set_transient_notice(format!("已切换到分支 {branch_name}"), 3, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_create_branch_modal(
        &mut self,
        base_ref: Option<String>,
        repo_root: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git.repos.is_empty() {
            self.set_transient_notice("当前工作空间未检测到 Git 仓库", 3, cx);
            return;
        }
        let target_root = repo_root
            .or_else(|| self.git.active_repo().map(|r| r.host_root.clone()))
            .or_else(|| self.git.repos.first().map(|r| r.host_root.clone()));
        self.overlay_error = None;
        self.git.show_checkout_rev_form = false;
        self.git.new_branch_from = base_ref;
        self.git.new_branch_repo = target_root;
        self.git.new_branch_checkout = true;
        self.git.new_branch_overwrite = false;
        self.overlay = Some(CodeOverlay::CreateBranch);
        self.git.new_branch_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn git_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self
            .git
            .new_branch_repo
            .as_ref()
            .and_then(|root| self.git.repo_by_root(root))
            .or_else(|| self.git.active_repo())
            .cloned()
        else {
            return;
        };
        let name = self.git.new_branch_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.overlay_error = Some("请输入新分支名称".to_owned());
            cx.notify();
            return;
        }
        let base_ref = self.git.new_branch_from.clone();
        let checkout = self.git.new_branch_checkout;
        let overwrite = self.git.new_branch_overwrite;
        let target_root = repo.host_root.clone();
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在创建分支 {name}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    repo.create_branch_with_options(&name, base_ref.as_deref(), checkout, overwrite)
                        .await
                        .map(|_| name)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.git.new_branch_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                        this.git.new_branch_from = None;
                        this.git.active_repo_root = Some(target_root);
                        this.close_overlay(window, cx);
                        let notice = if checkout {
                            format!("已创建并切换到 {branch_name}")
                        } else {
                            format!("已创建分支 {branch_name}")
                        };
                        this.set_transient_notice(notice, 3, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_checkout_revision(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        let rev = self
            .git
            .checkout_rev_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if rev.is_empty() {
            self.overlay_error = Some("请输入标签、分支或提交哈希".to_owned());
            cx.notify();
            return;
        }
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在检出 {rev}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.checkout_revision(&rev).await.map(|_| rev) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(target)) => {
                        this.git.checkout_rev_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                        this.git.show_checkout_rev_form = false;
                        this.close_overlay(window, cx);
                        this.set_transient_notice(format!("已检出 {target}"), 3, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_merge_branch(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在合并 {name}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.merge_branch(&name).await.map(|_| name) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.close_overlay(window, cx);
                        this.set_transient_notice(format!("已将 {branch_name} 合并到当前分支"), 4, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_rebase_branch(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在变基到 {target}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.rebase_onto(&target).await.map(|_| target) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.close_overlay(window, cx);
                        this.set_transient_notice(format!("已将当前分支变基到 {branch_name}"), 4, cx);
                        this.refresh_git(cx);
                        if this.git.log_open {
                            this.refresh_git_log(cx);
                        }
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_delete_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在删除分支 {name}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.delete_branch(&name, false).await.map(|_| name) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.set_transient_notice(format!("已删除分支 {branch_name}"), 3, cx);
                        this.refresh_git_branches(cx);
                        this.refresh_git(cx);
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn git_delete_remote_branch(&mut self, remote_ref: String, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在删除远程分支 {remote_ref}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    repo.delete_remote_branch(&remote_ref)
                        .await
                        .map(|_| remote_ref)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(target)) => {
                        this.git.tracked_branch_submenu_open = false;
                        this.set_transient_notice(format!("已删除远程分支 {target}"), 3, cx);
                        this.refresh_git_branches(cx);
                        this.refresh_git(cx);
                    }
                    Ok(Err(err)) => this.overlay_error = Some(err.to_string()),
                    Err(err) => this.overlay_error = Some(err.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_git_log_panel(&mut self, cx: &mut Context<Self>) {
        self.git.log_open = !self.git.log_open;
        if self.git.log_open {
            self.build.output_open = false;
            if self.git.repos.is_empty() {
                self.refresh_git(cx);
            } else {
                if self.git.branches.is_empty() && !self.git.branches_loading {
                    self.refresh_git_branches(cx);
                }
                self.refresh_git_log(cx);
            }
        }
        cx.notify();
    }

    pub fn refresh_git_log(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            self.git.log_commits.clear();
            self.git.selected_commit_hash = None;
            self.git.selected_commit_files.clear();
            cx.notify();
            return;
        };
        let query = self.git.log_search_input.read(cx).value().to_string();
        let all_branches = self.git.log_all_branches;
        let branch_filter = self.git.log_branch_filter.clone();
        self.git.log_seq = self.git.log_seq.wrapping_add(1);
        let seq = self.git.log_seq;
        self.git.log_loading = true;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    repo.load_log_for_branch(
                        branch_filter.as_deref(),
                        Some(&query),
                        all_branches,
                        Some(200),
                    )
                    .await
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git.log_seq != seq {
                    return;
                }
                this.git.log_loading = false;
                match res {
                    Ok(Ok(commits)) => {
                        let first_hash = commits.first().map(|c| c.hash.clone());
                        this.git.log_commits = commits;
                        let keep_selected = this
                            .git
                            .selected_commit_hash
                            .as_ref()
                            .is_some_and(|h| this.git.log_commits.iter().any(|c| &c.hash == h));
                        if !keep_selected {
                            this.git.selected_commit_hash = first_hash.clone();
                            if let Some(hash) = first_hash {
                                this.load_selected_commit_files(hash, cx);
                            } else {
                                this.git.selected_commit_files.clear();
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                    Err(err) => {
                        this.git.feedback = Some((err.to_string(), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_git_log_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        if self.git.selected_commit_hash.as_deref() == Some(hash.as_str()) {
            return;
        }
        self.git.selected_commit_hash = Some(hash.clone());
        self.load_selected_commit_files(hash, cx);
        cx.notify();
    }

    fn load_selected_commit_files(&mut self, hash: String, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        self.git.commit_files_seq = self.git.commit_files_seq.wrapping_add(1);
        let seq = self.git.commit_files_seq;
        self.git.selected_commit_files_loading = true;
        self.git.selected_commit_files.clear();
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.load_commit_files(&hash).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.git.commit_files_seq != seq {
                    return;
                }
                this.git.selected_commit_files_loading = false;
                if let Ok(Ok(files)) = res {
                    this.git.selected_commit_files = files;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// Finds the owning Git repository in `repos` for `host_path` and returns `(repo, relative_path)`.
fn find_repo_for_host_path(
    repos: &[GitRepoInfo],
    host_path: &std::path::Path,
) -> Option<(GitRepoInfo, String)> {
    let norm_file = aio_code::normalize_comparable_path(host_path);
    repos.iter().find_map(|r| {
        let norm_root = aio_code::normalize_comparable_path(&r.host_root);
        let prefix = format!("{}/", norm_root.trim_end_matches('/'));
        norm_file
            .strip_prefix(&prefix)
            .filter(|s| !s.is_empty())
            .map(|rel| (r.clone(), rel.to_owned()))
    })
}

#[derive(Debug, Clone)]
struct DiffFileEntry {
    repo_root: PathBuf,
    rel_path: String,
    source: DiffSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffInitialHunk {
    First,
    Last,
    NearestLine(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HunkStepOutcome {
    StayHunk(usize),
    SwitchFile {
        file_delta: isize,
        landing: DiffInitialHunk,
    },
    Noop,
}

/// Resolves a diff hunk navigation step (`+1` next / `-1` prev):
/// - Advances within the current file when more hunks remain in that direction.
/// - At the last hunk going forward (or first hunk going backward) — or in a 0-hunk file —
///   jumps directly into the adjacent changed file when multiple files exist.
/// - Falls back to wrapping within the current file only when it is the sole file.
fn resolve_hunk_step(
    active_hunk: Option<usize>,
    hunk_count: usize,
    delta: isize,
    file_count: usize,
) -> HunkStepOutcome {
    if delta == 0 {
        return HunkStepOutcome::Noop;
    }
    let forward = delta > 0;
    let has_other_files = file_count > 1;

    if hunk_count == 0 {
        return if has_other_files {
            HunkStepOutcome::SwitchFile {
                file_delta: if forward { 1 } else { -1 },
                landing: if forward {
                    DiffInitialHunk::First
                } else {
                    DiffInitialHunk::Last
                },
            }
        } else {
            HunkStepOutcome::Noop
        };
    }

    match active_hunk {
        None => HunkStepOutcome::StayHunk(if forward { 0 } else { hunk_count - 1 }),
        Some(idx) => {
            if forward {
                if idx + 1 < hunk_count {
                    HunkStepOutcome::StayHunk(idx + 1)
                } else if has_other_files {
                    HunkStepOutcome::SwitchFile {
                        file_delta: 1,
                        landing: DiffInitialHunk::First,
                    }
                } else {
                    HunkStepOutcome::StayHunk(0)
                }
            } else if idx > 0 {
                HunkStepOutcome::StayHunk(idx - 1)
            } else if has_other_files {
                HunkStepOutcome::SwitchFile {
                    file_delta: -1,
                    landing: DiffInitialHunk::Last,
                }
            } else {
                HunkStepOutcome::StayHunk(hunk_count - 1)
            }
        }
    }
}

/// Collects working-tree changed files in the exact top-to-bottom order shown in the Commit panel:
/// tracked `Changes` across repos first, followed by `Unversioned Files` when visible (or active).
fn collect_working_diff_files(
    snapshots: &[GitRepoSnapshot],
    show_unversioned: bool,
    current_is_untracked: bool,
) -> Vec<DiffFileEntry> {
    let mut files = Vec::new();
    for snap in snapshots {
        for entry in &snap.changes {
            let kind = entry.primary_kind();
            if kind != GitFileKind::Untracked {
                files.push(DiffFileEntry {
                    repo_root: snap.repo.host_root.clone(),
                    rel_path: entry.rel_path.clone(),
                    source: DiffSource::WorkingTree { kind },
                });
            }
        }
    }
    if show_unversioned || current_is_untracked {
        for snap in snapshots {
            for entry in &snap.changes {
                let kind = entry.primary_kind();
                if kind == GitFileKind::Untracked {
                    files.push(DiffFileEntry {
                        repo_root: snap.repo.host_root.clone(),
                        rel_path: entry.rel_path.clone(),
                        source: DiffSource::WorkingTree { kind },
                    });
                }
            }
        }
    }
    files
}

fn resolve_initial_hunk(diff: &ParsedDiff, hunk_count: usize, landing: DiffInitialHunk) -> usize {
    if hunk_count == 0 {
        return 0;
    }
    match landing {
        DiffInitialHunk::First => 0,
        DiffInitialHunk::Last => hunk_count - 1,
        DiffInitialHunk::NearestLine(line) => {
            find_hunk_index_for_line(diff, Some(line)).min(hunk_count - 1)
        }
    }
}

/// Picks the hunk index closest to a 1-based `target_line` (e.g. from `#L200-L206`),
/// defaulting to hunk `0` when no target line is provided.
fn find_hunk_index_for_line(diff: &ParsedDiff, target_line: Option<u32>) -> usize {
    let Some(line) = target_line else {
        return 0;
    };
    if diff.hunks.is_empty() {
        return 0;
    }
    diff.hunks
        .iter()
        .enumerate()
        .min_by_key(|(_, h)| {
            let start = h.new_start_line.max(1);
            let end = start.saturating_add(h.new_line_count.saturating_sub(1));
            if line >= start && line <= end {
                0
            } else if line < start {
                start - line
            } else {
                line - end
            }
        })
        .map(|(idx, _)| idx)
        .unwrap_or(0)
}

#[cfg(test)]
mod diff_nav_tests {
    use super::*;

    #[test]
    fn hunk_step_advances_into_next_and_prev_files_at_boundaries() {
        // Within current file
        assert_eq!(
            resolve_hunk_step(Some(1), 4, 1, 3),
            HunkStepOutcome::StayHunk(2)
        );
        assert_eq!(
            resolve_hunk_step(Some(2), 4, -1, 3),
            HunkStepOutcome::StayHunk(1)
        );

        // Last hunk + forward -> jump to next file's first hunk
        assert_eq!(
            resolve_hunk_step(Some(3), 4, 1, 3),
            HunkStepOutcome::SwitchFile {
                file_delta: 1,
                landing: DiffInitialHunk::First,
            }
        );

        // First hunk + backward -> jump to previous file's last hunk
        assert_eq!(
            resolve_hunk_step(Some(0), 4, -1, 3),
            HunkStepOutcome::SwitchFile {
                file_delta: -1,
                landing: DiffInitialHunk::Last,
            }
        );

        // Single file still wraps cleanly within that file
        assert_eq!(
            resolve_hunk_step(Some(3), 4, 1, 1),
            HunkStepOutcome::StayHunk(0)
        );
        assert_eq!(
            resolve_hunk_step(Some(0), 4, -1, 1),
            HunkStepOutcome::StayHunk(3)
        );

        // Zero-hunk (binary/empty) file skips directly to adjacent file when multiple exist
        assert_eq!(
            resolve_hunk_step(None, 0, 1, 3),
            HunkStepOutcome::SwitchFile {
                file_delta: 1,
                landing: DiffInitialHunk::First,
            }
        );
        assert_eq!(resolve_hunk_step(None, 0, 1, 1), HunkStepOutcome::Noop);
    }
}
