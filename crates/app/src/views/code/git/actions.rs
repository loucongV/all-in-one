//! Async Git operations and state transitions on `CodeWorkbenchView`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use aio_code::{
    DiffOptions, GitChangeEntry, GitFileKind, GitRepoInfo, ParsedDiff, discover_git_repos,
};
use gpui::{Context, ScrollStrategy, UniformListScrollHandle, Window};
use gpui_component::Theme;

use super::diff_view::{build_rendered_diff, display_row_index_for_hunk, find_active_hunk};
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

    pub fn open_create_stash_in_tab(&mut self, cx: &mut Context<Self>) {
        self.git.commit_tab = CommitPanelTab::Stash;
        self.git.show_create_stash_form = true;
        self.git.feedback = None;
        self.ensure_default_stash_selected(cx);
        cx.notify();
    }

    /// Ensures the first available stash across all repositories is selected and its file
    /// preview is loaded when entering the IDEA Stash tab.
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
            return;
        }
        if let Some((root, r)) = self.git.snapshots.iter().find_map(|s| {
            s.stashes
                .first()
                .map(|st| (s.repo.host_root.clone(), st.reference.clone()))
        }) {
            self.select_stash(root, r, cx);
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
        if let Some(hunk_idx) = self.git.active_diff.as_ref().and_then(|d| d.active_hunk) {
            self.diff_scroll_to_hunk(hunk_idx, cx);
        } else {
            cx.notify();
        }
    }

    pub fn close_diff_view(&mut self, cx: &mut Context<Self>) {
        if self.git.active_diff.take().is_some() {
            self.git.diff_mode_override = None;
            cx.notify();
        }
    }

    pub fn toggle_diff_collapse_unchanged(&mut self, cx: &mut Context<Self>) {
        self.git.diff_collapse_unchanged = !self.git.diff_collapse_unchanged;
        if let Some(ref mut active) = self.git.active_diff {
            active.expanded_folds.clear();
        }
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
            cx.notify();
        }
    }

    pub fn diff_jump_hunk(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(hunk_count) = self
            .git
            .active_diff
            .as_ref()
            .and_then(|d| d.rendered.as_ref())
            .map(|r| r.hunks.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let cur = self.git.active_diff.as_ref().and_then(|d| d.active_hunk);
        let next = match cur {
            None => {
                if delta >= 0 {
                    0
                } else {
                    hunk_count - 1
                }
            }
            Some(idx) => {
                let n = hunk_count as isize;
                ((idx as isize + delta).rem_euclid(n)) as usize
            }
        };
        self.diff_scroll_to_hunk(next, cx);
    }

    pub fn diff_scroll_to_hunk(&mut self, hunk_idx: usize, cx: &mut Context<Self>) {
        let mode = self.git.diff_mode;
        let collapse = self.git.diff_collapse_unchanged;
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
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let rel_for_git = rel_path.clone();
            let res = runtime
                .spawn(async move { repo.revert_working_hunk(&rel_for_git, &hunk).await })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match res {
                Ok(Ok(())) => {
                    if this.buffers.contains_key(&full_path) {
                        let ws_root = this
                            .active_workspace()
                            .map(|w| w.root())
                            .unwrap_or_else(|| PathBuf::from("/"));
                        if let Ok(loaded) = aio_code::load_file_text(&ws_root, &full_path)
                            && let Some(buf) = this.buffers.get_mut(&full_path)
                        {
                            buf.saved_text = loaded.text.clone();
                            buf.mtime_ms = loaded.mtime_ms;
                            buf.dirty = false;
                            buf.editor.update(cx, |st, cx| {
                                st.set_value(loaded.text, window, cx);
                            });
                        }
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
        if matches!(self.overlay, Some(CodeOverlay::GitBranches)) {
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
                    let repos = discover_git_repos(&ws_root);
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
    pub fn open_working_diff_by_host_path(
        &mut self,
        host_path: PathBuf,
        target_line: Option<u32>,
        cx: &mut Context<Self>,
    ) -> bool {
        let norm_file = aio_code::normalize_comparable_path(&host_path);
        let strip_under_repo = |root: &PathBuf| -> Option<String> {
            let norm_root = aio_code::normalize_comparable_path(root);
            let prefix = format!("{}/", norm_root.trim_end_matches('/'));
            norm_file
                .strip_prefix(&prefix)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        };
        let mut matched = self
            .git
            .repos
            .iter()
            .find_map(|r| strip_under_repo(&r.host_root).map(|rel| (r.clone(), rel)));

        if matched.is_none() {
            let discovered = self
                .active_workspace()
                .map(|w| discover_git_repos(&w.root()))
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    host_path
                        .parent()
                        .map(discover_git_repos)
                        .unwrap_or_default()
                });
            if !discovered.is_empty() && self.git.repos.is_empty() {
                self.git.repos = discovered.clone();
            }
            matched = discovered
                .into_iter()
                .find_map(|r| strip_under_repo(&r.host_root).map(|rel| (r, rel)));
        }

        let Some((repo, rel_path)) = matched else {
            return false;
        };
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
        self.open_working_diff_with_target_line(repo.host_root, rel_path, kind, target_line, cx);
        true
    }

    pub fn open_working_diff_with_target_line(
        &mut self,
        repo_root: PathBuf,
        rel_path: String,
        kind: GitFileKind,
        target_line: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned().or_else(|| {
            if repo_root.join(".git").exists() {
                Some(GitRepoInfo::from_host_root(repo_root.clone()))
            } else {
                None
            }
        }) else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView {
            repo_root: repo.host_root.clone(),
            repo_name: repo.name.clone(),
            rel_path: rel_path.clone(),
            source: DiffSource::WorkingTree { kind },
            diff: ParsedDiff::empty(),
            rendered: None,
            active_hunk: None,
            expanded_folds: HashSet::new(),
            sbs_scroll: UniformListScrollHandle::new(),
            uni_scroll: UniformListScrollHandle::new(),
            loading: true,
            error: None,
        });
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
                            if rendered.as_ref().is_some_and(|r| !r.hunks.is_empty()) {
                                target_hunk = Some(find_hunk_index_for_line(&diff, target_line));
                            }
                            view.diff = diff;
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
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
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView {
            repo_root: repo.host_root.clone(),
            repo_name: repo.name.clone(),
            rel_path: rel_path.clone(),
            source: DiffSource::Stash {
                stash_ref: stash_ref.clone(),
            },
            diff: ParsedDiff::empty(),
            rendered: None,
            active_hunk: None,
            expanded_folds: HashSet::new(),
            sbs_scroll: UniformListScrollHandle::new(),
            uni_scroll: UniformListScrollHandle::new(),
            loading: true,
            error: None,
        });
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
                let mut jump_first = false;
                if let Some(ref mut view) = this.git.active_diff {
                    view.loading = false;
                    match res {
                        Ok(Ok((diff, rendered))) => {
                            jump_first = rendered
                                .as_ref()
                                .is_some_and(|r| !r.hunks.is_empty());
                            view.diff = diff;
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
                if jump_first {
                    this.diff_scroll_to_hunk(0, cx);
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
        let Some(repo) = self.git.repo_by_root(&repo_root).cloned() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.git.diff_ignore_whitespace,
        };
        self.git.diff_seq = self.git.diff_seq.wrapping_add(1);
        let seq = self.git.diff_seq;
        self.git.active_diff = Some(ActiveDiffView {
            repo_root: repo.host_root.clone(),
            repo_name: repo.name.clone(),
            rel_path: rel_path.clone(),
            source: DiffSource::Commit {
                hash: hash.clone(),
                short_hash,
            },
            diff: ParsedDiff::empty(),
            rendered: None,
            active_hunk: None,
            expanded_folds: HashSet::new(),
            sbs_scroll: UniformListScrollHandle::new(),
            uni_scroll: UniformListScrollHandle::new(),
            loading: true,
            error: None,
        });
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
                let mut jump_first = false;
                if let Some(ref mut view) = this.git.active_diff {
                    view.loading = false;
                    match res {
                        Ok(Ok((diff, rendered))) => {
                            jump_first = rendered
                                .as_ref()
                                .is_some_and(|r| !r.hunks.is_empty());
                            view.diff = diff;
                            view.rendered = rendered;
                        }
                        Ok(Err(err)) => view.error = Some(err.to_string()),
                        Err(err) => view.error = Some(err.to_string()),
                    }
                }
                if jump_first {
                    this.diff_scroll_to_hunk(0, cx);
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
                        this.git.active_diff = None;
                        this.git.feedback = Some((summary.clone(), false));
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
        let rolled_paths: Vec<PathBuf> = entries
            .iter()
            .map(|e| repo.host_file_path(&e.rel_path))
            .collect();
        self.git.in_flight_op = Some(format!("正在回滚 {count} 个文件..."));
        self.git.feedback = None;
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move { repo.rollback_files(&entries).await })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(())) => {
                        // Reload any open editor buffers whose files were rolled back on disk.
                        for full_path in rolled_paths {
                            if this.buffers.contains_key(&full_path) {
                                let ws_root = this
                                    .active_workspace()
                                    .map(|w| w.root())
                                    .unwrap_or_else(|| PathBuf::from("/"));
                                if let Ok(loaded) = aio_code::load_file_text(&ws_root, &full_path)
                                    && let Some(buf) = this.buffers.get_mut(&full_path)
                                {
                                    buf.saved_text = loaded.text.clone();
                                    buf.mtime_ms = loaded.mtime_ms;
                                    buf.dirty = false;
                                    buf.editor.update(cx, |st, cx| {
                                        st.set_value(loaded.text, window, cx);
                                    });
                                }
                            }
                        }
                        if let Some(ref active) = this.git.active_diff
                            && active.repo_root == repo_root
                        {
                            this.git.active_diff = None;
                        }
                        let msg = format!("已回滚 {count} 个文件");
                        this.git.feedback = Some((msg.clone(), false));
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
                        this.git.feedback = Some((msg.clone(), false));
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
        if self.git.stash_files_cache.contains_key(&key) {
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
                this.git.stash_files_loading = false;
                if let Ok(Ok(files)) = res {
                    this.git.stash_files_cache.insert(key, files);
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
                        this.git.feedback = Some((label.to_owned(), false));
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
                        GitRemoteOp::Fetch => repo.fetch().await,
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
                        this.git.feedback = Some((msg.clone(), false));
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
        self.git.show_new_branch_form = false;
        self.git.show_checkout_rev_form = false;
        self.git.new_branch_from = None;
        self.git.expanded_branch_menu = None;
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

    pub fn git_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.active_repo().cloned() else {
            return;
        };
        let name = self.git.new_branch_input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.overlay_error = Some("请输入新分支名称".to_owned());
            cx.notify();
            return;
        }
        let base_ref = self.git.new_branch_from.clone();
        self.overlay_error = None;
        self.git.in_flight_op = Some(format!("正在创建分支 {name}..."));
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn(async move {
                    let result = match base_ref {
                        Some(ref base) => repo.create_branch_from(&name, base, true).await,
                        None => repo.create_branch(&name, true).await,
                    };
                    result.map(|_| name)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.git.in_flight_op = None;
                match res {
                    Ok(Ok(branch_name)) => {
                        this.git.new_branch_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                        this.git.show_new_branch_form = false;
                        this.git.new_branch_from = None;
                        this.close_overlay(window, cx);
                        this.set_transient_notice(format!("已创建并切换到 {branch_name}"), 3, cx);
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
