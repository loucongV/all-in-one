//! IDEA-style Git integration for `CodeWorkbenchView`.
//!
//! Splits Git state/actions (`mod.rs`, `actions.rs`) from the four focused UI surfaces:
//! - `commit_panel.rs`: Left Commit tool window (`Commit` & `Stash` tabs)
//! - `diff_view.rs`: Editor-stage Side-by-Side (default) & Unified Diff viewer
//! - `log_panel.rs`: Bottom collapsible Git Log panel
//! - `branches_modal.rs`: IDEA-style branch switcher & quick actions overlay

pub mod actions;
pub mod branches_modal;
pub mod commit_panel;
pub mod diff_interact;
pub mod diff_view;
pub mod log_panel;
pub mod stash_panel;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use aio_code::{
    GitBranchItem, GitChangeEntry, GitCommitEntry, GitCommitFile, GitFileKind, GitRepoInfo,
    GitRepoSnapshot, ParsedDiff,
};
use gpui::{
    App, AppContext as _, Entity, ListAlignment, ListState, UniformListScrollHandle, Window, px,
};
use gpui_component::input::{InputState, TextareaState};

use self::diff_interact::{DiffHoveredSymbol, DiffTextSelection};
use self::diff_view::RenderedDiffData;

use crate::theme::{ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, CODE_BOTTOM_PANEL_HEIGHT};

/// Left sidebar tool window active inside the Code workbench (IDEA left rail).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CodeSideTool {
    #[default]
    Project,
    Commit,
}

/// Top tabs inside the Commit tool window (matching IDEA: `Commit` | `Stash`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitPanelTab {
    #[default]
    Commit,
    Stash,
}

/// Closed-domain Git stash operations (replacing bare string discriminators).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStashOp {
    Apply,
    Pop,
    Drop,
}

impl GitStashOp {
    pub fn in_flight_label(self) -> &'static str {
        match self {
            Self::Apply => "正在应用 Stash...",
            Self::Pop => "正在弹出 Stash...",
            Self::Drop => "正在删除 Stash...",
        }
    }

    pub fn done_label(self) -> &'static str {
        match self {
            Self::Apply => "已应用 Stash",
            Self::Pop => "已弹出 Stash",
            Self::Drop => "已删除 Stash",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GitLogDockSide {
    #[default]
    Bottom,
    Right,
}

/// Closed-domain Git remote synchronization operations (replacing bare string discriminators).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitRemoteOp {
    Pull,
    Push,
}

impl GitRemoteOp {
    pub fn in_flight_label(self) -> &'static str {
        match self {
            Self::Pull => "正在拉取更新 (Pull)...",
            Self::Push => "正在推送 (Push)...",
        }
    }

    pub fn done_label(self) -> &'static str {
        match self {
            Self::Pull => "拉取更新完成",
            Self::Push => "推送成功",
        }
    }
}

/// Diff presentation mode inside the Code editor stage.
/// Minimum center-stage width (px) required for readable two-column Side-by-Side Diff.
/// Below this threshold, Diff automatically switches to single-column Unified mode so
/// code lines stay readable even with left sidebar + right Agent split open.
pub const DIFF_SIDE_BY_SIDE_MIN_WIDTH: f32 = 840.0;

pub fn effective_diff_mode(
    stage_width: f32,
    manual_override: Option<DiffViewMode>,
) -> DiffViewMode {
    if let Some(mode) = manual_override {
        return mode;
    }
    if stage_width < DIFF_SIDE_BY_SIDE_MIN_WIDTH {
        DiffViewMode::Unified
    } else {
        DiffViewMode::SideBySide
    }
}

#[cfg(test)]
mod diff_mode_tests {
    use super::{DIFF_SIDE_BY_SIDE_MIN_WIDTH, DiffViewMode, effective_diff_mode};

    #[test]
    fn narrow_stage_auto_switches_to_unified_and_respects_manual_override() {
        assert_eq!(
            effective_diff_mode(DIFF_SIDE_BY_SIDE_MIN_WIDTH - 1.0, None),
            DiffViewMode::Unified
        );
        assert_eq!(
            effective_diff_mode(DIFF_SIDE_BY_SIDE_MIN_WIDTH, None),
            DiffViewMode::SideBySide
        );
        assert_eq!(
            effective_diff_mode(500.0, Some(DiffViewMode::SideBySide)),
            DiffViewMode::SideBySide
        );
        assert_eq!(
            effective_diff_mode(1200.0, Some(DiffViewMode::Unified)),
            DiffViewMode::Unified
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiffViewMode {
    #[default]
    SideBySide,
    Unified,
}

/// Provenance of the currently opened Diff view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSource {
    WorkingTree { kind: GitFileKind },
    Stash { stash_ref: String },
    Commit { hash: String, short_hash: String },
}

impl DiffSource {
    pub fn is_deleted(&self) -> bool {
        matches!(
            self,
            Self::WorkingTree {
                kind: GitFileKind::Deleted
            }
        )
    }

    pub fn can_revert_hunk(&self) -> bool {
        matches!(
            self,
            Self::WorkingTree {
                kind: GitFileKind::Modified
                    | GitFileKind::Added
                    | GitFileKind::Deleted
                    | GitFileKind::Renamed
                    | GitFileKind::Copied
            }
        )
    }
}

/// Active Diff view rendered over the editor area when inspecting a Git change.
#[derive(Clone)]
pub struct ActiveDiffView {
    pub repo_root: PathBuf,
    pub repo_name: String,
    pub rel_path: String,
    pub source: DiffSource,
    pub diff: Arc<ParsedDiff>,
    /// Precomputed syntax + inline word-diff highlight rows built on the background thread.
    pub rendered: Option<Arc<RenderedDiffData>>,
    /// Currently focused difference hunk index (`0..hunks.len()`).
    pub active_hunk: Option<usize>,
    /// Fold block IDs manually expanded by the user when `diff_collapse_unchanged` is active.
    pub expanded_folds: HashSet<usize>,
    /// Fixed-height virtualized scroll handles (used when soft-wrap is disabled).
    pub sbs_scroll: UniformListScrollHandle,
    pub uni_scroll: UniformListScrollHandle,
    /// Variable-height virtualized list states (used when soft-wrap is enabled so long lines
    /// wrap cleanly while keeping left/right cells strictly row-aligned).
    pub sbs_wrap_list: ListState,
    pub uni_wrap_list: ListState,
    /// Synchronized horizontal scroll offset (px) when soft-wrap is disabled.
    pub h_scroll_px: f32,
    /// Last measured diff body horizontal bounds `(origin_x_px, width_px)`.
    pub viewport_bounds_x: Rc<Cell<(f32, f32)>>,
    /// Active horizontal scrollbar thumb drag state: `(start_mouse_x_px, start_h_scroll_px)`.
    pub h_scrollbar_drag: Option<(f32, f32)>,
    /// Active pane-scoped text selection (or collapsed caret when `anchor == focus`).
    pub selection: Option<DiffTextSelection>,
    /// Navigable identifier currently underlined under `Ctrl+Hover` / `Cmd+Hover`.
    pub hovered_ctrl_symbol: Option<DiffHoveredSymbol>,
    pub loading: bool,
    pub error: Option<String>,
}

impl ActiveDiffView {
    pub fn new_loading(
        repo_root: PathBuf,
        repo_name: String,
        rel_path: String,
        source: DiffSource,
    ) -> Self {
        Self {
            repo_root,
            repo_name,
            rel_path,
            source,
            diff: Arc::new(ParsedDiff::empty()),
            rendered: None,
            active_hunk: None,
            expanded_folds: HashSet::new(),
            sbs_scroll: UniformListScrollHandle::new(),
            uni_scroll: UniformListScrollHandle::new(),
            sbs_wrap_list: ListState::new(0, ListAlignment::Top, px(600.0)),
            uni_wrap_list: ListState::new(0, ListAlignment::Top, px(600.0)),
            h_scroll_px: 0.0,
            viewport_bounds_x: Rc::new(Cell::new((0.0, 0.0))),
            h_scrollbar_drag: None,
            selection: None,
            hovered_ctrl_symbol: None,
            loading: true,
            error: None,
        }
    }

    /// Resets transient horizontal scroll, drag, selection, and Ctrl+Hover state when switching
    /// Diff presentation mode (Side-by-Side ↔ Unified) or soft-wrap.
    pub fn reset_mode_interaction_state(&mut self) {
        self.h_scroll_px = 0.0;
        self.h_scrollbar_drag = None;
        self.selection = None;
        self.hovered_ctrl_symbol = None;
    }
}

/// All Git workbench state owned by `CodeWorkbenchView`.
pub struct GitState {
    pub side_tool: CodeSideTool,
    pub commit_tab: CommitPanelTab,
    pub diff_mode: DiffViewMode,
    pub diff_mode_override: Option<DiffViewMode>,
    /// Whether long lines wrap inside each Diff pane (default ON so side-by-side panes never
    /// clip long lines; disabling switches to single-line mode with synchronized horizontal scroll).
    pub diff_soft_wrap: bool,
    /// Whether unchanged context blocks are collapsed into clickable fold bars (IDEA Collapse Unchanged).
    pub diff_collapse_unchanged: bool,
    /// Whether whitespace-only differences are ignored (`git diff -w`).
    pub diff_ignore_whitespace: bool,

    pub repos: Vec<GitRepoInfo>,
    pub snapshots: Vec<GitRepoSnapshot>,
    /// Selected repo root for branch / pull / push / stash / log actions (defaults to first repo
    /// or the repo containing the active editor file).
    pub active_repo_root: Option<PathBuf>,

    /// Files checked for commit in the Commit panel: `(repo_root, rel_path)`.
    pub checked_files: HashSet<(PathBuf, String)>,
    /// Files explicitly unchecked by the user so background refreshes don't re-check them.
    pub unchecked_files: HashSet<(PathBuf, String)>,
    /// Collapsed repo sub-groups in Commit tree, keyed by `"changes:{root}"` / `"unversioned:{root}"`.
    pub collapsed_change_repos: HashSet<String>,
    /// Whether the top-level `Changes` changelist is collapsed.
    pub changes_collapsed: bool,
    /// Whether the `Unversioned Files` group is collapsed.
    pub unversioned_collapsed: bool,
    /// IDEA Commit View Options: group changes by repository in multi-repo workspaces.
    pub group_commit_by_repo: bool,
    /// IDEA Commit View Options: show/hide the `Unversioned Files` group.
    pub show_unversioned: bool,

    pub commit_msg_input: Entity<TextareaState>,
    pub commit_box_height: f32,
    pub amend: bool,
    pub stash_msg_input: Entity<InputState>,
    pub stash_include_untracked: bool,

    /// Selected stash ref -> loaded file list `(repo_root, stash_ref)` for IDEA Stash preview pane.
    pub expanded_stash: Option<(PathBuf, String)>,
    pub stash_files_cache: HashMap<(PathBuf, String), Vec<GitCommitFile>>,
    pub stash_files_loading: bool,
    pub stash_files_seq: u64,
    pub expanded_stash_repos: HashSet<PathBuf>,
    pub stash_files_collapsed: bool,
    pub stash_files_height: f32,

    pub active_diff: Option<ActiveDiffView>,
    pub diff_seq: u64,

    /// Branch overlay state (IDEA New UI Git Branches & Multi-Repo widget).
    pub branch_filter_input: Entity<InputState>,
    pub new_branch_input: Entity<InputState>,
    pub checkout_rev_input: Entity<InputState>,
    pub show_checkout_rev_form: bool,
    pub new_branch_from: Option<String>,
    pub new_branch_repo: Option<PathBuf>,
    pub new_branch_checkout: bool,
    pub new_branch_overwrite: bool,
    /// Multi-repo cascade: which repository currently has the Level-2 branches popover open.
    pub branch_cascade_repo: Option<PathBuf>,
    /// Branch full_ref whose Level-3 contextual actions popover is open.
    pub expanded_branch_menu: Option<String>,
    /// Whether the Level-4 Tracked Remote Branch submenu is open beside Level-3.
    pub tracked_branch_submenu_open: bool,
    pub collapsed_branch_dirs: HashSet<String>,
    pub collapsed_branch_sections: HashSet<&'static str>,
    pub favorite_branches: HashSet<String>,
    pub branches: Vec<GitBranchItem>,
    pub branches_loading: bool,
    pub branches_seq: u64,

    /// Bottom / Right Git Log panel state.
    pub log_open: bool,
    pub log_dock_side: GitLogDockSide,
    pub log_height: f32,
    pub log_right_width: f32,
    pub log_details_width: f32,
    pub log_right_details_height: f32,
    pub log_all_branches: bool,
    pub log_branch_filter: Option<String>,
    pub log_branch_filter_input: Entity<InputState>,
    pub log_search_input: Entity<InputState>,
    pub log_commits: Vec<GitCommitEntry>,
    pub log_scroll: gpui::UniformListScrollHandle,
    pub log_loading: bool,
    pub log_seq: u64,
    pub selected_commit_hash: Option<String>,
    pub selected_commit_files: Vec<GitCommitFile>,
    pub selected_commit_files_loading: bool,
    pub commit_files_seq: u64,

    pub loading: bool,
    pub refresh_seq: u64,
    /// Currently executing mutating Git operation label (e.g. "正在提交...", "正在推送...").
    pub in_flight_op: Option<String>,
    /// Feedback banner inside the Commit/Git panel: `(message, is_error)`.
    pub feedback: Option<(String, bool)>,
}

impl GitState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let commit_msg_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("提交说明 (Ctrl+Enter 提交)")
        });
        let stash_msg_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入暂存说明（可选）...")
        });
        let branch_filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索分支、操作或仓库...")
        });
        let new_branch_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入新分支名，例如 feat/git-ui")
        });
        let checkout_rev_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入标签名、分支名或提交哈希...")
        });
        let log_branch_filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索分支或标签...")
        });
        let log_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索提交信息或哈希...")
        });

        Self {
            side_tool: CodeSideTool::Project,
            commit_tab: CommitPanelTab::Commit,
            diff_mode: DiffViewMode::SideBySide,
            diff_mode_override: None,
            diff_soft_wrap: true,
            diff_collapse_unchanged: false,
            diff_ignore_whitespace: false,
            repos: Vec::new(),
            snapshots: Vec::new(),
            active_repo_root: None,
            checked_files: HashSet::new(),
            unchecked_files: HashSet::new(),
            collapsed_change_repos: HashSet::new(),
            changes_collapsed: false,
            unversioned_collapsed: false,
            group_commit_by_repo: true,
            show_unversioned: true,
            commit_msg_input,
            commit_box_height: 156.0,
            amend: false,
            stash_msg_input,
            stash_include_untracked: true,
            expanded_stash: None,
            stash_files_cache: HashMap::new(),
            stash_files_loading: false,
            stash_files_seq: 0,
            expanded_stash_repos: HashSet::new(),
            stash_files_collapsed: false,
            stash_files_height: 260.0,
            active_diff: None,
            diff_seq: 0,
            branch_filter_input,
            new_branch_input,
            checkout_rev_input,
            show_checkout_rev_form: false,
            new_branch_from: None,
            new_branch_repo: None,
            new_branch_checkout: true,
            new_branch_overwrite: false,
            branch_cascade_repo: None,
            expanded_branch_menu: None,
            tracked_branch_submenu_open: false,
            collapsed_branch_dirs: HashSet::new(),
            collapsed_branch_sections: HashSet::from(["remote"]),
            favorite_branches: HashSet::from(["main".to_owned(), "master".to_owned()]),
            branches: Vec::new(),
            branches_loading: false,
            branches_seq: 0,
            log_open: false,
            log_dock_side: GitLogDockSide::Bottom,
            log_height: CODE_BOTTOM_PANEL_HEIGHT,
            log_right_width: 420.0,
            log_details_width: 340.0,
            log_right_details_height: 240.0,
            log_all_branches: false,
            log_branch_filter: None,
            log_branch_filter_input,
            log_search_input,
            log_commits: Vec::new(),
            log_scroll: gpui::UniformListScrollHandle::new(),
            log_loading: false,
            log_seq: 0,
            selected_commit_hash: None,
            selected_commit_files: Vec::new(),
            selected_commit_files_loading: false,
            commit_files_seq: 0,
            loading: false,
            refresh_seq: 0,
            in_flight_op: None,
            feedback: None,
        }
    }

    pub fn clear_for_workspace(&mut self) {
        self.repos.clear();
        self.snapshots.clear();
        self.active_repo_root = None;
        self.checked_files.clear();
        self.unchecked_files.clear();
        self.collapsed_change_repos.clear();
        self.changes_collapsed = false;
        self.expanded_stash = None;
        self.stash_files_cache.clear();
        self.expanded_stash_repos.clear();
        self.stash_files_collapsed = false;
        self.active_diff = None;
        self.diff_mode_override = None;
        self.diff_seq = self.diff_seq.wrapping_add(1);
        self.branches.clear();
        self.log_commits.clear();
        self.log_branch_filter = None;
        self.selected_commit_hash = None;
        self.selected_commit_files.clear();
        self.feedback = None;
        self.in_flight_op = None;
    }

    pub fn active_snapshot(&self) -> Option<&GitRepoSnapshot> {
        if let Some(ref root) = self.active_repo_root
            && let Some(snap) = self.snapshots.iter().find(|s| &s.repo.host_root == root)
        {
            return Some(snap);
        }
        self.snapshots.first()
    }

    pub fn active_repo(&self) -> Option<&GitRepoInfo> {
        self.active_snapshot()
            .map(|s| &s.repo)
            .or_else(|| self.repos.first())
    }

    pub fn repo_by_root(&self, root: &PathBuf) -> Option<&GitRepoInfo> {
        self.repos.iter().find(|r| &r.host_root == root)
    }

    pub fn total_changes(&self) -> usize {
        self.snapshots.iter().map(|s| s.changes.len()).sum()
    }

    pub fn total_stashes(&self) -> usize {
        self.snapshots.iter().map(|s| s.stashes.len()).sum()
    }

    pub fn checked_count(&self) -> usize {
        self.snapshots
            .iter()
            .flat_map(|s| s.changes.iter())
            .filter(|c| {
                self.checked_files
                    .contains(&(c.repo_root.clone(), c.rel_path.clone()))
            })
            .count()
    }

    /// Synchronizes `checked_files` after a status refresh:
    /// - Removes entries that are no longer changed.
    /// - Automatically checks newly modified tracked files (IDEA default) unless the user
    ///   explicitly unchecked them; keeps untracked files unchecked until user opts in.
    pub fn sync_checked_with_snapshots(&mut self) {
        let mut live_keys: HashSet<(PathBuf, String)> = HashSet::new();
        for snap in &self.snapshots {
            for change in &snap.changes {
                let key = (change.repo_root.clone(), change.rel_path.clone());
                live_keys.insert(key.clone());
                if !change.is_untracked_only() && !self.unchecked_files.contains(&key) {
                    self.checked_files.insert(key);
                }
            }
        }
        self.checked_files.retain(|k| live_keys.contains(k));
        self.unchecked_files.retain(|k| live_keys.contains(k));
    }

    pub fn find_change(&self, repo_root: &PathBuf, rel_path: &str) -> Option<&GitChangeEntry> {
        self.snapshots
            .iter()
            .find(|s| &s.repo.host_root == repo_root)
            .and_then(|s| s.changes.iter().find(|c| c.rel_path == rel_path))
    }
}

pub fn git_kind_color(kind: GitFileKind) -> u32 {
    match kind {
        GitFileKind::Modified => ACCENT_BLUE,
        GitFileKind::Added => ACCENT_GREEN,
        GitFileKind::Deleted => ACCENT_RED,
        GitFileKind::Renamed | GitFileKind::Copied => ACCENT_BLUE,
        GitFileKind::Untracked => ACCENT_AMBER,
        GitFileKind::Conflicted => ACCENT_RED,
    }
}
