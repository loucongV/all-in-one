//! Independent Code Workbench (Phase 1 MVP) powered by `aio-code` (OpenIDEA crates)
//! and `gpui-component::input::Editor`.
//!
//! Keeps workspace state completely separate from Agent projects, persisted in AIO's
//! SQLite `app_kv` (`code.workbench.v1`), never writing into opened project directories.

pub mod build;
mod buffers;
mod copy_path;
mod editing;
mod editor_chrome;
pub mod git;
mod icons;
mod lsp;
mod navigation;
mod overlays;
mod popovers;
mod render;
pub mod snippet;
pub(crate) mod workspace_browser;

use copy_path::CopyPathOption;
#[cfg(target_os = "windows")]
pub(crate) use editor_chrome::DraggedCodePath;
pub use snippet::{
    CodeAgentSplitProps, CodeSnippetRef, compose_prompt_with_code_refs,
};

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use aio_code::ide_core::{LanguageId, Location};
use aio_code::ide_lsp::types::ServerInfo;
use aio_code::{
    CodeKernel, CodeWorkbenchStoreState, CodeWorkspaceState, EndpointIndex, HttpMethod,
    LspPoolConfig, NavHistory, SavedCursor, SubprojectKey, TreeDirRole, TreeRow,
    expand_ancestors_to_file, flatten_tree,
};
use aio_platform::{Database, ExecutionEnv};
use gpui::{
    App, AppContext as _, Context, Entity, ScrollStrategy, Subscription, UniformListScrollHandle,
    Window,
};
use gpui_base::input::{InputHighlighterFactory, LineDecorationCollection};
use gpui_component::input::{EditorState, InputEvent, InputState};

use super::code_highlight::openidea_highlighter_factory;
use super::modals::ListSelection;
use lsp::{SharedGutterNavMarkers, SharedOpenedDoc, SharedProjectIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorPane {
    Primary,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDirection {
    /// Left | Right (Columns)
    Right,
    /// Top / Bottom (Rows)
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MarkdownViewMode {
    Source,
    Split,
    #[default]
    Preview,
}

#[derive(Debug, Clone)]
pub struct NavCandidate {
    pub location: Location,
    pub subproject: Option<SubprojectKey>,
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchEverywhereTab {
    All,
    Files,
    Symbols,
    Endpoints,
    Text,
}

impl SearchEverywhereTab {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Files,
        Self::Symbols,
        Self::Endpoints,
        Self::Text,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Files => "文件",
            Self::Symbols => "符号",
            Self::Endpoints => "接口",
            Self::Text => "全文",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Files,
            Self::Files => Self::Symbols,
            Self::Symbols => Self::Endpoints,
            Self::Endpoints => Self::Text,
            Self::Text => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchResultKind {
    File,
    Symbol,
    Endpoint(HttpMethod),
    TextMatch,
}

#[derive(Debug, Clone)]
pub struct SearchEverywhereItem {
    pub kind: SearchResultKind,
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub path: PathBuf,
    pub line: Option<u32>,
    pub col: Option<u32>,
}

/// Pure state machine for detecting IDEA's bare Double-Shift gesture from GPUI's
/// synthesized `"shift"` keystroke (emitted natively by GPUI on clean bare Shift release).
#[derive(Debug, Default)]
pub(super) struct DoubleShiftDetector {
    last_tap: Option<Instant>,
}

impl DoubleShiftDetector {
    const WINDOW: Duration = Duration::from_millis(420);

    pub(super) fn reset(&mut self) {
        self.last_tap = None;
    }

    pub(super) fn on_bare_shift_tap(&mut self, now: Instant) -> bool {
        if let Some(prev) = self.last_tap
            && now.duration_since(prev) <= Self::WINDOW
        {
            self.last_tap = None;
            return true;
        }
        self.last_tap = Some(now);
        false
    }
}

#[derive(Debug, Clone)]
pub enum CodeOverlay {
    WorkspaceSwitcher,
    AddWorkspace,
    SearchEverywhere,
    RecentFiles,
    GoToLine,
    GitBranches,
    CreateBranch,
    CreateStash,
    BuildSettings,
    RunMavenGoal,
    Locations {
        title: String,
        items: Vec<NavCandidate>,
    },
}

/// Events emitted from `CodeWorkbenchView` up to `AioApp` (sidebar toggle/ensure, Agent split & code quoting).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodeWorkbenchEvent {
    ToggleSidebar,
    EnsureSidebarOpen,
    ToggleAgentSplit,
    CloseAgentSplit,
    QuoteCodeToSession {
        snippet: CodeSnippetRef,
        session_id: String,
    },
    QuoteCodeToNewSession(CodeSnippetRef),
    QuoteCodePromptSession(CodeSnippetRef),
    OpenPptFullscreen(PathBuf),
}

/// Actions returned from `CodeWorkbenchView::handle_keystroke` to `AioApp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeKeyOutcome {
    Ignored,
    Handled,
    ToggleSidebar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CodePanelResizeTarget {
    BuildRightPanel,
    BuildBottomOutput,
    GitBottomLog,
    GitRightLog,
    GitLogRightPane,
    GitLogRightDetailsPane,
    GitStashFilesPane,
    GitCommitMessageBox,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct CodePanelResize {
    pub target: CodePanelResizeTarget,
    pub start_pos: gpui::Point<gpui::Pixels>,
    pub start_size: f32,
}

pub(super) struct OpenBuffer {
    pub language: LanguageId,
    pub editor: Entity<EditorState>,
    pub saved_text: String,
    pub dirty: bool,
    pub readonly: bool,
    pub mtime_ms: f64,
    pub disk_len: u64,
    pub display_title: Option<String>,
    pub description: Option<String>,
    pub virtual_uri: Option<String>,
    pub lsp_doc: SharedOpenedDoc,
    pub gutter_nav_markers: SharedGutterNavMarkers,
    pub gutter_scan_seq: u64,
    _gutter_nav_decorations: LineDecorationCollection,
    pub selection_stack: Vec<std::ops::Range<usize>>,
    pub last_selection: std::ops::Range<usize>,
    pub last_selection_scroll: gpui::Point<gpui::Pixels>,
    _sub: Subscription,
    _observe_sub: Subscription,
}

#[derive(Debug, Clone)]
pub(super) struct PreviewSelectionState {
    pub pane: EditorPane,
    pub path: PathBuf,
    pub text: String,
    pub anchor: (f32, f32),
}

pub type SharedEndpointIndex = Arc<RwLock<Option<Arc<EndpointIndex>>>>;

pub(super) struct EditorPaneState {
    pub tabs: Vec<PathBuf>,
    pub active: Option<PathBuf>,
    pub tab_scroll: gpui::ScrollHandle,
}

impl EditorPaneState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            tab_scroll: gpui::ScrollHandle::new(),
        }
    }

    pub fn clear(&mut self) {
        self.tabs.clear();
        self.active = None;
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.tabs.iter().any(|p| p == path)
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.tabs.iter().position(|p| p == path)
    }

    pub fn activate_or_append(&mut self, path: &Path) -> usize {
        let ix = if let Some(existing) = self.index_of(path) {
            existing
        } else {
            self.tabs.push(path.to_path_buf());
            self.tabs.len() - 1
        };
        self.active = Some(path.to_path_buf());
        ix
    }

    pub fn promote_from(&mut self, other: &mut Self) {
        std::mem::swap(&mut self.tabs, &mut other.tabs);
        self.active = other.active.take();
    }
}

pub struct CodeWorkbenchView {
    pub(super) db: Database,
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) kernel: Arc<CodeKernel>,
    pub(super) workspace_index: SharedProjectIndex,
    pub(super) endpoint_index: SharedEndpointIndex,
    endpoint_scan_seq: u64,
    highlighter_factory: InputHighlighterFactory,
    pub(super) store: CodeWorkbenchStoreState,
    pub(super) expanded_dirs: HashMap<String, HashSet<PathBuf>>,
    pub(super) tree_rows: Vec<TreeRow>,
    pub(super) tree_scroll: UniformListScrollHandle,
    tree_rebuild_seq: u64,

    pub(super) buffers: HashMap<PathBuf, OpenBuffer>,
    pub(super) ppt_viewers: HashMap<PathBuf, Entity<crate::views::ppt_viewer::PptViewerView>>,
    pub(super) soft_wrap: bool,
    pub(super) markdown_modes: HashMap<PathBuf, MarkdownViewMode>,
    pub(super) markdown_cache: crate::views::markdown::MarkdownTextViewCache,
    pub(super) primary_pane: EditorPaneState,
    pub(super) split_pane: EditorPaneState,
    pub(super) split_direction: SplitDirection,
    pub(super) active_pane: EditorPane,
    pub(super) histories: HashMap<String, NavHistory>,
    pub(super) subproject_servers: HashMap<SubprojectKey, Vec<ServerInfo>>,
    pub(super) lsp_installing: Option<(String, String)>,
    pub(super) auto_install_attempted: HashSet<String>,
    pub(super) failed_install_tool: Option<(String, String)>,

    pub(super) overlay: Option<CodeOverlay>,
    context_menu: Option<editor_chrome::CodeContextMenu>,
    pub(super) workspace_browser: Entity<crate::views::dir_browser_view::DirBrowserView>,
    pub(super) wsl_distros: Vec<String>,
    pub(super) search_input: Entity<InputState>,
    pub(super) search_tab: SearchEverywhereTab,
    pub(super) search_results: Vec<SearchEverywhereItem>,
    pub(super) search_selection: ListSelection,
    pub(super) search_loading: bool,
    pub(super) search_seq: u64,
    pub(super) double_shift: DoubleShiftDetector,
    pub(super) recent_filter_input: Entity<InputState>,
    pub(super) recent_selection: ListSelection,
    pub(super) nav_selection: ListSelection,
    pub(super) goto_line_input: Entity<InputState>,
    pub(super) overlay_error: Option<String>,
    pub(super) notice: Option<(String, bool)>,
    pub(super) notice_seq: u64,
    pub(super) git: git::GitState,
    pub(super) build: build::BuildState,
    pub(super) panel_resize: Option<CodePanelResize>,
    /// Measured left x-origin of the workbench root, workspace bar, and branch trigger pill so
    /// anchored popovers align pixel-accurately beneath auto-sized triggers regardless of sidebar width.
    pub(super) workbench_origin_x: Rc<Cell<f32>>,
    pub(super) topbar_origin_x: Rc<Cell<f32>>,
    pub(super) branch_pill_origin_x: Rc<Cell<f32>>,
    pub(super) hovered_gutter_nav: Option<(PathBuf, u32)>,
    pub(super) editor_dragging_selection: bool,
    pub(super) preview_selection: Option<PreviewSelectionState>,
    pub(super) preview_drag_start: Option<gpui::Point<gpui::Pixels>>,
    pub(super) disk_sync_in_flight: bool,
    index_sync_in_flight: Arc<std::sync::atomic::AtomicBool>,
    _subscriptions: Vec<Subscription>,
}

impl gpui::EventEmitter<CodeWorkbenchEvent> for CodeWorkbenchView {}

impl CodeWorkbenchView {
    pub fn new(
        db: Database,
        runtime: tokio::runtime::Handle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kernel = Arc::new(
            CodeKernel::new(CodeKernel::default_cache_dir(), LspPoolConfig::default())
                .expect("initialize CodeKernel"),
        );
        let highlighter_factory = openidea_highlighter_factory(Arc::clone(kernel.highlighter()));
        let store = CodeWorkbenchStoreState::load(&db);

        let mut expanded_dirs = HashMap::new();
        for ws in &store.workspaces {
            let set: HashSet<PathBuf> = ws.expanded_dirs.iter().map(PathBuf::from).collect();
            expanded_dirs.insert(ws.id.clone(), set);
        }

        let workspace_browser = cx.new(|cx| {
            crate::views::dir_browser_view::DirBrowserView::new(
                crate::views::dir_browser_view::DirBrowserConfig {
                    id_prefix: "code-open-ws-browser",
                    path_label: "工作空间目录",
                    path_required: true,
                    path_placeholder: "输入本地代码目录路径，例如 /home/user/workspace",
                    list_height: 268.0,
                },
                runtime.clone(),
                window,
                cx,
            )
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索文件、类、接口（如 /api/ 或 POST）、方法或全文...")
        });
        let recent_filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("筛选最近打开的文件...")
        });
        let goto_line_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("行号 或 行号:列号（例如 120 或 120:8）")
        });

        let sub_ws = cx.subscribe_in(
            &workspace_browser,
            window,
            |this, _state, ev: &crate::views::dir_browser_view::DirBrowserEvent, window, cx| {
                match ev {
                    crate::views::dir_browser_view::DirBrowserEvent::Changed => {
                        this.overlay_error = None;
                        cx.notify();
                    }
                    crate::views::dir_browser_view::DirBrowserEvent::Submit => {
                        this.confirm_add_workspace(window, cx);
                    }
                    crate::views::dir_browser_view::DirBrowserEvent::Toast(msg) => {
                        this.set_transient_notice(msg.clone(), 3, cx);
                    }
                }
            },
        );
        let sub_search = cx.subscribe_in(
            &search_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.search_selection.reset();
                    this.refresh_search_everywhere(window, cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_search_everywhere_selection(window, cx);
                }
                _ => {}
            },
        );
        let sub_recent = cx.subscribe_in(
            &recent_filter_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.recent_selection.reset();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_recent_selection(window, cx);
                }
                _ => {}
            },
        );
        let sub_goto = cx.subscribe_in(
            &goto_line_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.overlay_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_goto_line(window, cx);
                }
                _ => {}
            },
        );

        let git = git::GitState::new(window, cx);
        let build = build::BuildState::new(&db, window, cx);
        let sub_git_branch_filter = cx.subscribe_in(
            &git.branch_filter_input,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let sub_git_new_branch = cx.subscribe_in(
            &git.new_branch_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.overlay_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.git_create_branch(window, cx);
                }
                _ => {}
            },
        );
        let sub_git_checkout_rev = cx.subscribe_in(
            &git.checkout_rev_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.overlay_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.git_checkout_revision(window, cx);
                }
                _ => {}
            },
        );
        let sub_git_stash_msg = cx.subscribe_in(
            &git.stash_msg_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.git_stash_save(window, cx);
                }
            },
        );
        let sub_git_log_search = cx.subscribe_in(
            &git.log_search_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.refresh_git_log(cx);
                }
            },
        );
        let sub_git_log_branch_filter = cx.subscribe_in(
            &git.log_branch_filter_input,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let sub_build_custom_goal = cx.subscribe_in(
            &build.custom_goal_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.build.run_goal_selection.reset();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.run_selected_maven_goal(window, cx);
                }
                _ => {}
            },
        );
        let sub_build_path_filter = cx.subscribe_in(
            &build.path_picker_filter_input,
            window,
            |_this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let mut view = Self {
            db,
            runtime,
            kernel,
            workspace_index: Arc::new(RwLock::new(None)),
            endpoint_index: Arc::new(RwLock::new(None)),
            endpoint_scan_seq: 0,
            highlighter_factory,
            store,
            expanded_dirs,
            tree_rows: Vec::new(),
            tree_scroll: UniformListScrollHandle::new(),
            tree_rebuild_seq: 0,
            buffers: HashMap::new(),
            ppt_viewers: HashMap::new(),
            soft_wrap: true,
            markdown_modes: HashMap::new(),
            markdown_cache: crate::views::markdown::MarkdownTextViewCache::default(),
            primary_pane: EditorPaneState::new(),
            split_pane: EditorPaneState::new(),
            split_direction: SplitDirection::Right,
            active_pane: EditorPane::Primary,
            histories: HashMap::new(),
            subproject_servers: HashMap::new(),
            lsp_installing: None,
            auto_install_attempted: HashSet::new(),
            failed_install_tool: None,
            overlay: None,
            context_menu: None,
            workspace_browser,
            wsl_distros: Vec::new(),
            search_input,
            search_tab: SearchEverywhereTab::All,
            search_results: Vec::new(),
            search_selection: ListSelection::new(),
            search_loading: false,
            search_seq: 0,
            double_shift: DoubleShiftDetector::default(),
            recent_filter_input,
            recent_selection: ListSelection::new(),
            nav_selection: ListSelection::new(),
            goto_line_input,
            overlay_error: None,
            notice: None,
            notice_seq: 0,
            git,
            build,
            panel_resize: None,
            workbench_origin_x: Rc::new(Cell::new(0.0)),
            topbar_origin_x: Rc::new(Cell::new(0.0)),
            branch_pill_origin_x: Rc::new(Cell::new(0.0)),
            hovered_gutter_nav: None,
            editor_dragging_selection: false,
            preview_selection: None,
            preview_drag_start: None,
            disk_sync_in_flight: false,
            index_sync_in_flight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            _subscriptions: vec![
                sub_ws,
                sub_search,
                sub_recent,
                sub_goto,
                sub_git_branch_filter,
                sub_git_new_branch,
                sub_git_checkout_rev,
                sub_git_stash_msg,
                sub_git_log_search,
                sub_git_log_branch_filter,
                sub_build_custom_goal,
                sub_build_path_filter,
            ],
        };

        // Restore active workspace tabs & tree on startup.
        if let Some(active_id) = view
            .store
            .active_workspace_id
            .clone()
            .or_else(|| view.store.workspaces.first().map(|w| w.id.clone()))
        {
            view.store.active_workspace_id = Some(active_id.clone());
            view.load_workspace_session(&active_id, window, cx);
        }

        // Periodically watch open buffers on disk (off the UI thread) so edits made by
        // AI Agents, Git, or external tools show up live in open editor tabs.
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let alive = this.update_in(cx, |view, window, cx| {
                    if !view.buffers.is_empty() && !view.disk_sync_in_flight {
                        view.sync_open_buffers_from_disk(window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        view
    }

    pub fn toggle_soft_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.soft_wrap = !self.soft_wrap;
        let wrap = self.soft_wrap;
        let editors: Vec<Entity<EditorState>> =
            self.buffers.values().map(|b| b.editor.clone()).collect();
        for ed in editors {
            ed.update(cx, |st, cx| st.set_soft_wrap(wrap, window, cx));
        }
        self.set_notice(
            if wrap {
                "已开启代码自动换行 (Alt+Z)"
            } else {
                "已关闭代码自动换行，支持横向滚动 (Alt+Z)"
            },
            false,
        );
        cx.notify();
    }

    pub(super) fn resize_code_panel(&mut self, position: gpui::Point<gpui::Pixels>, window: &Window) {
        let Some(drag) = self.panel_resize else {
            return;
        };
        let viewport = window.viewport_size();
        let (min_compact, max_compact) =
            crate::theme::RightPaneSize::Compact.bounds_for_stage(f32::from(viewport.width));
        let min_bottom = crate::theme::CODE_BOTTOM_PANEL_MIN_HEIGHT;
        match drag.target {
            CodePanelResizeTarget::BuildRightPanel => {
                self.build.panel_width =
                    (drag.start_size + f32::from(drag.start_pos.x - position.x))
                        .clamp(min_compact, max_compact);
            }
            CodePanelResizeTarget::BuildBottomOutput => {
                let max_h = (f32::from(viewport.height) - 220.0).max(160.0);
                self.build.output_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y))
                        .clamp(min_bottom, max_h);
            }
            CodePanelResizeTarget::GitBottomLog => {
                let max_h = (f32::from(viewport.height) - 220.0).max(160.0);
                self.git.log_height = (drag.start_size + f32::from(drag.start_pos.y - position.y))
                    .clamp(min_bottom, max_h);
            }
            CodePanelResizeTarget::GitRightLog => {
                let max_w = (f32::from(viewport.width) * 0.55).max(360.0);
                self.git.log_right_width =
                    (drag.start_size + f32::from(drag.start_pos.x - position.x))
                        .clamp(320.0, max_w);
            }
            CodePanelResizeTarget::GitLogRightPane => {
                let max_w = (f32::from(viewport.width) * 0.45).max(max_compact);
                self.git.log_details_width =
                    (drag.start_size + f32::from(drag.start_pos.x - position.x))
                        .clamp(min_compact, max_w);
            }
            CodePanelResizeTarget::GitLogRightDetailsPane => {
                let max_h = (f32::from(viewport.height) * 0.55).max(200.0);
                self.git.log_right_details_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y))
                        .clamp(140.0, max_h);
            }
            CodePanelResizeTarget::GitStashFilesPane => {
                let max_h = (f32::from(viewport.height) * 0.65).max(260.0);
                self.git.stash_files_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y))
                        .clamp(110.0, max_h);
            }
            CodePanelResizeTarget::GitCommitMessageBox => {
                let max_h = (f32::from(viewport.height) * 0.55).max(220.0);
                self.git.commit_box_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y))
                        .clamp(84.0, max_h);
            }
        }
    }

    pub(super) fn finish_code_panel_resize(&mut self, cx: &mut Context<Self>) {
        if self.panel_resize.take().is_some() {
            cx.notify();
        }
    }

    pub fn active_workspace(&self) -> Option<&CodeWorkspaceState> {
        let id = self.store.active_workspace_id.as_deref()?;
        self.store.workspaces.iter().find(|w| w.id == id)
    }

    pub fn active_workspace_root(&self) -> Option<PathBuf> {
        self.active_workspace().map(|ws| ws.root())
    }

    pub fn has_editor_focus(&self, window: &Window, cx: &App) -> bool {
        use gpui::Focusable as _;
        self.buffers
            .values()
            .any(|b| b.editor.read(cx).focus_handle(cx).is_focused(window))
    }

    /// Handles IDEA-style smart editing keystrokes (Smart Backspace, Smart Enter,
    /// `Ctrl+D`, `Ctrl+Y`, `Ctrl+/`, `Shift+Enter`, `Ctrl+Alt+Enter`, `Alt+Shift+Up/Down`)
    /// when a writable code editor holds focus and no completion menu is open.
    pub(super) fn apply_smart_editor_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use gpui::Focusable as _;
        let Some(active_path) = self.active_file().cloned() else {
            return false;
        };
        let Some(buf) = self.buffers.get(&active_path) else {
            return false;
        };
        if buf.readonly {
            return false;
        }
        let ed_read = buf.editor.read(cx);
        if !ed_read.focus_handle(cx).is_focused(window) || ed_read.completion_menu_state().open {
            return false;
        }

        let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
        let alt = keystroke.modifiers.alt;
        let shift = keystroke.modifiers.shift;
        let key = keystroke.key.as_str();

        // Fast reject: never touch or clone the document for ordinary typing / navigation keys.
        let is_handled_shortcut = (!ctrl && !alt && !shift && matches!(key, "backspace" | "enter"))
            || (!ctrl && !alt && shift && key == "enter")
            || (ctrl && alt && !shift && key == "enter")
            || (ctrl
                && !alt
                && !shift
                && (key.eq_ignore_ascii_case("d")
                    || key.eq_ignore_ascii_case("y")
                    || key == "/"))
            || (!ctrl && alt && shift && matches!(key, "up" | "down"));
        if !is_handled_shortcut {
            return false;
        }

        let tab = editing::tab_size_for_language(&buf.language);
        let lang = buf.language.clone();
        let sel = ed_read.selected_range();

        // Use zero-full-clone Rope slices for high-frequency Backspace & Enter so holding down
        // Backspace in large files does zero full-document clones on the UI thread.
        let edit = if !ctrl && !alt && !shift && key == "backspace" {
            editing::compute_smart_backspace_on_rope(ed_read.text(), sel, tab)
        } else if !ctrl && !alt && !shift && key == "enter" {
            editing::compute_smart_enter_on_rope(ed_read.text(), sel, &lang, tab)
        } else {
            let text = ed_read.value().to_string();
            if !ctrl && !alt && shift && key == "enter" {
                Some(editing::compute_start_new_line_below(
                    &text, sel.end, &lang, tab,
                ))
            } else if ctrl && alt && !shift && key == "enter" {
                Some(editing::compute_start_new_line_above(&text, sel.start))
            } else if ctrl && !alt && !shift && key.eq_ignore_ascii_case("d") {
                Some(editing::compute_duplicate(&text, sel))
            } else if ctrl && !alt && !shift && key.eq_ignore_ascii_case("y") {
                editing::compute_delete_line(&text, sel)
            } else if ctrl && !alt && !shift && key == "/" {
                editing::compute_toggle_line_comment(&text, sel, &lang)
            } else if !ctrl && alt && shift && key == "up" {
                editing::compute_move_lines(&text, sel, true)
            } else if !ctrl && alt && shift && key == "down" {
                editing::compute_move_lines(&text, sel, false)
            } else {
                None
            }
        };

        let Some(edit) = edit else {
            return false;
        };
        let editor = buf.editor.clone();
        editor.update(cx, |st, cx| {
            st.set_selected_range(edit.range, cx);
            st.replace(edit.replacement, window, cx);
            st.set_selected_range(edit.new_selection, cx);
        });
        true
    }

    pub fn focus_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.active_file().cloned()
            && let Some(buf) = self.buffers.get(&path)
        {
            buf.editor.update(cx, |st, cx| st.focus(window, cx));
        }
    }

    pub fn extract_code_snippet_for_path(&self, path: &Path, cx: &App) -> Option<CodeSnippetRef> {
        let buf = self.buffers.get(path)?;
        let editor = buf.editor.read(cx);
        let text = editor.value();
        let (start_line, end_line, content, truncated) = if let Some(preview_sel) = self
            .preview_selection
            .as_ref()
            .filter(|sel| sel.path == path)
        {
            snippet::extract_preview_selection_snippet(text.as_ref(), &preview_sel.text)?
        } else {
            let selected_range = editor.selected_range();
            let cursor_line = editor.cursor_position().line;
            snippet::extract_snippet_from_text(text.as_ref(), selected_range, cursor_line)?
        };

        let file_path = buf
            .virtual_uri
            .clone()
            .or_else(|| {
                self.active_workspace()
                    .and_then(|ws| strip_workspace_prefix(path, &ws.root()))
            })
            .unwrap_or_else(|| format_clean_host_path(path));
        let file_name = buf
            .display_title
            .clone()
            .or_else(|| {
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| file_path.clone());
        let language = buf.language.as_str().to_owned();

        Some(CodeSnippetRef {
            file_path,
            file_name,
            language,
            start_line,
            end_line,
            content,
            truncated,
        })
    }

    pub fn quote_file_to_agent(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let target = path.or_else(|| self.active_file().cloned());
        if let Some(target_path) = target
            && let Some(snippet) = self.extract_code_snippet_for_path(&target_path, cx)
        {
            self.preview_selection = None;
            cx.emit(CodeWorkbenchEvent::QuoteCodePromptSession(snippet));
            cx.notify();
            return;
        }
        cx.emit(CodeWorkbenchEvent::ToggleAgentSplit);
    }

    pub fn quote_file_to_session(
        &mut self,
        path: PathBuf,
        session_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(snippet) = self.extract_code_snippet_for_path(&path, cx) {
            self.preview_selection = None;
            cx.emit(CodeWorkbenchEvent::QuoteCodeToSession {
                snippet,
                session_id,
            });
            cx.notify();
        }
    }

    pub fn quote_file_to_new_session(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(snippet) = self.extract_code_snippet_for_path(&path, cx) {
            self.preview_selection = None;
            cx.emit(CodeWorkbenchEvent::QuoteCodeToNewSession(snippet));
            cx.notify();
        }
    }

    /// Observes `EditorState` and notifies `CodeWorkbenchView` only when a non-empty text
    /// selection appears, changes, clears, or scrolls—ignoring idle caret blink ticks.
    pub(super) fn observe_editor_selection(
        &self,
        path: PathBuf,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Subscription {
        cx.observe(editor, move |this, ed, cx| {
            let state = ed.read(cx);
            let sel = state.selected_range();
            let scroll = state.scroll_offset();
            if let Some(buf) = this.buffers.get_mut(&path) {
                let was_non_empty = !buf.last_selection.is_empty();
                let is_non_empty = !sel.is_empty();
                let changed = buf.last_selection != sel
                    || (is_non_empty && buf.last_selection_scroll != scroll);
                if changed {
                    buf.last_selection = sel;
                    buf.last_selection_scroll = scroll;
                    if was_non_empty || is_non_empty {
                        cx.notify();
                    }
                }
            }
        })
    }

    pub(super) fn active_workspace_mut(&mut self) -> Option<&mut CodeWorkspaceState> {
        let id = self.store.active_workspace_id.clone()?;
        self.store.workspaces.iter_mut().find(|w| w.id == id)
    }

    pub(super) fn pane(&self, pane: EditorPane) -> &EditorPaneState {
        match pane {
            EditorPane::Primary => &self.primary_pane,
            EditorPane::Split => &self.split_pane,
        }
    }

    pub(super) fn pane_mut(&mut self, pane: EditorPane) -> &mut EditorPaneState {
        match pane {
            EditorPane::Primary => &mut self.primary_pane,
            EditorPane::Split => &mut self.split_pane,
        }
    }

    pub fn active_file_in_pane(&self, pane: EditorPane) -> Option<&PathBuf> {
        self.pane(pane).active.as_ref()
    }

    pub fn active_file(&self) -> Option<&PathBuf> {
        self.active_file_in_pane(self.active_pane)
            .or(self.primary_pane.active.as_ref())
            .or(self.split_pane.active.as_ref())
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn preview_highlighter_factory(&self) -> InputHighlighterFactory {
        self.highlighter_factory.clone()
    }

    pub fn detect_language_id(&self, path: &Path, first_line: Option<&str>) -> String {
        self.kernel
            .languages()
            .detect(path, first_line)
            .as_str()
            .to_owned()
    }

    pub(super) fn set_notice(&mut self, msg: impl Into<String>, is_error: bool) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        self.notice = Some((msg.into(), is_error));
    }

    pub(super) fn clear_notice(&mut self) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        self.notice = None;
    }

    /// Shows a non-error status bar notice that automatically clears after `secs` seconds
    /// unless superseded by a newer notice.
    pub(super) fn set_transient_notice(
        &mut self,
        msg: impl Into<String>,
        secs: u64,
        cx: &mut Context<Self>,
    ) {
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        self.notice = Some((msg.into(), false));
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let _ = runtime
                .spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.notice_seq == seq {
                    view.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Snapshots open tabs, expanded directories, and cursor/scroll positions into SQLite.
    pub fn persist_state(&mut self, cx: &App) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            let _ = self.store.save(&self.db);
            return;
        };

        let expanded: Vec<String> = self
            .expanded_dirs
            .get(&ws_id)
            .map(|set| {
                set.iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();

        let mut cursors = HashMap::new();
        for (path, buf) in &self.buffers {
            let st = buf.editor.read(cx);
            let pos = st.cursor_position();
            cursors.insert(
                path.to_string_lossy().into_owned(),
                SavedCursor {
                    line: pos.line,
                    col: pos.character,
                    scroll_y: st.scroll_y_f64(),
                },
            );
        }

        let open_files: Vec<String> = self
            .primary_pane
            .tabs
            .iter()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let active_file = self
            .primary_pane
            .active
            .as_ref()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned());
        let split_files: Vec<String> = self
            .split_pane
            .tabs
            .iter()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let active_split_file = self
            .split_pane
            .active
            .as_ref()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned());

        if let Some(ws) = self.store.workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.expanded_dirs = expanded;
            ws.open_files = open_files;
            ws.active_file = active_file;
            ws.split_files = split_files;
            ws.active_split_file = active_split_file;
            ws.cursors.extend(cursors);
            const MAX_SAVED_CURSORS: usize = 256;
            if ws.cursors.len() > MAX_SAVED_CURSORS {
                let keep: HashSet<&str> = ws
                    .open_files
                    .iter()
                    .chain(ws.split_files.iter())
                    .chain(ws.recent_files.iter())
                    .map(String::as_str)
                    .collect();
                ws.cursors.retain(|k, _| keep.contains(k.as_str()));
            }
        }

        if let Err(err) = self.store.save(&self.db) {
            tracing::warn!(%err, "failed to save code workbench state");
        }
    }

    pub(super) fn load_workspace_session(
        &mut self,
        ws_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let closing_docs: Vec<_> = self
            .buffers
            .drain()
            .filter_map(|(_, buf)| buf.lsp_doc.lock().ok().and_then(|g| g.clone()))
            .collect();
        if !closing_docs.is_empty() {
            let kernel = Arc::clone(&self.kernel);
            self.runtime.spawn(async move {
                for doc in closing_docs {
                    kernel.lsp_pool().did_close(&doc).await;
                }
            });
        }
        self.ppt_viewers.clear();
        self.markdown_modes.clear();
        self.markdown_cache = crate::views::markdown::MarkdownTextViewCache::default();
        self.primary_pane.clear();
        self.split_pane.clear();
        self.active_pane = EditorPane::Primary;
        self.notice = None;

        let Some(ws) = self.store.workspaces.iter().find(|w| w.id == ws_id).cloned() else {
            self.tree_rows.clear();
            return;
        };
        self.expanded_dirs
            .entry(ws.id.clone())
            .or_insert_with(|| ws.expanded_dirs.iter().map(PathBuf::from).collect());

        // Start/open background workspace symbol index (cached under AIO data dir, zero repo writes).
        match self.kernel.open_index(&ws.root()) {
            Ok(idx) => {
                *self.workspace_index.write().expect("index lock") = Some(idx);
            }
            Err(err) => {
                tracing::warn!(%err, "failed to open workspace index");
                *self.workspace_index.write().expect("index lock") = None;
            }
        }
        self.spawn_endpoint_index_scan(ws.root(), window, cx);

        self.rebuild_tree(None, cx);
        self.git.clear_for_workspace();
        self.refresh_git(cx);
        self.build.clear_for_workspace();
        self.refresh_build_projects(cx);

        self.restore_pane_tabs(
            EditorPane::Primary,
            &ws.open_files,
            ws.active_file.as_deref(),
            &ws.cursors,
            window,
            cx,
        );
        self.restore_pane_tabs(
            EditorPane::Split,
            &ws.split_files,
            ws.active_split_file.as_deref(),
            &ws.cursors,
            window,
            cx,
        );
    }

    fn restore_pane_tabs(
        &mut self,
        pane: EditorPane,
        files: &[String],
        active_file: Option<&str>,
        cursors: &HashMap<String, SavedCursor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for raw in files {
            let path = PathBuf::from(raw);
            if path.is_file() {
                if aio_code::is_ppt_path(&path) {
                    self.ensure_ppt_viewer(&path, cx);
                    if self.ppt_viewers.contains_key(&path) && !self.pane(pane).contains(&path) {
                        self.pane_mut(pane).tabs.push(path);
                    }
                } else {
                    let _ = self.ensure_buffer(&path, cursors.get(raw).cloned(), window, cx);
                    if self.buffers.contains_key(&path) && !self.pane(pane).contains(&path) {
                        self.pane_mut(pane).tabs.push(path);
                    }
                }
            }
        }
        let target = self.pane_mut(pane);
        target.active = active_file
            .map(PathBuf::from)
            .filter(|p| target.contains(p))
            .or_else(|| target.tabs.first().cloned());
    }

    fn spawn_endpoint_index_scan(
        &mut self,
        ws_root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.endpoint_scan_seq = self.endpoint_scan_seq.wrapping_add(1);
        let seq = self.endpoint_scan_seq;
        if let Ok(mut guard) = self.endpoint_index.write() {
            *guard = None;
        }
        let holder = Arc::clone(&self.endpoint_index);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let built = runtime
                .spawn_blocking(move || Arc::new(EndpointIndex::scan(&ws_root)))
                .await
                .ok();
            let Some(built) = built else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                if view.endpoint_scan_seq != seq {
                    return;
                }
                if let Ok(mut guard) = holder.write() {
                    *guard = Some(built);
                }
                if matches!(view.overlay, Some(CodeOverlay::SearchEverywhere))
                    && matches!(
                        view.search_tab,
                        SearchEverywhereTab::All | SearchEverywhereTab::Endpoints
                    )
                {
                    view.refresh_search_everywhere(window, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn refresh_endpoint_index_for_file(&self, file_path: PathBuf) {
        let is_route_candidate = file_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                e.eq_ignore_ascii_case("java")
                    || e.eq_ignore_ascii_case("py")
                    || e.eq_ignore_ascii_case("go")
            });
        if !is_route_candidate {
            return;
        }
        let holder = Arc::clone(&self.endpoint_index);
        let runtime = self.runtime.clone();
        runtime.spawn_blocking(move || {
            let current = holder.read().ok().and_then(|g| g.clone());
            if let Some(idx) = current {
                let updated = Arc::new(idx.with_updated_file(&file_path));
                if let Ok(mut guard) = holder.write() {
                    *guard = Some(updated);
                }
            }
        });
    }

    pub fn select_workspace(
        &mut self,
        ws_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.store.active_workspace_id.as_deref() == Some(&ws_id) {
            return;
        }
        self.persist_state(cx);
        self.store.active_workspace_id = Some(ws_id.clone());
        self.load_workspace_session(&ws_id, window, cx);
        let _ = self.store.save(&self.db);
        cx.notify();
    }

    pub fn close_workspace(
        &mut self,
        ws_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_active = self.store.active_workspace_id.as_deref() == Some(ws_id);
        if was_active {
            self.persist_state(cx);
        }
        self.store.workspaces.retain(|w| w.id != ws_id);
        self.expanded_dirs.remove(ws_id);
        self.histories.remove(ws_id);
        if was_active {
            let next = self.store.workspaces.first().map(|w| w.id.clone());
            self.store.active_workspace_id = next.clone();
            if let Some(next_id) = next {
                self.load_workspace_session(&next_id, window, cx);
            } else {
                self.buffers.clear();
                self.primary_pane.clear();
                self.split_pane.clear();
                self.tree_rows.clear();
                self.git.clear_for_workspace();
                self.build.clear_for_workspace();
                if let Ok(mut guard) = self.endpoint_index.write() {
                    *guard = None;
                }
            }
        }
        let _ = self.store.save(&self.db);
        cx.notify();
    }

    /// Rebuilds flattened project tree rows off the UI thread so large workspaces and
    /// Windows `\\wsl.localhost\` 9P shares never stall painting or scrolling.
    pub fn rebuild_tree(&mut self, scroll_to: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace().cloned() else {
            self.tree_rows.clear();
            return;
        };
        let ws_id = ws.id.clone();
        let root = ws.root();
        let expanded = self.expanded_dirs.entry(ws_id.clone()).or_default().clone();
        let show_hidden = ws.show_hidden;
        let compact_packages = ws.compact_packages;

        self.tree_rebuild_seq = self.tree_rebuild_seq.wrapping_add(1);
        let seq = self.tree_rebuild_seq;
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let rows = runtime
                .spawn_blocking(move || {
                    flatten_tree(&root, &expanded, show_hidden, compact_packages)
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                if view.tree_rebuild_seq != seq
                    || view.store.active_workspace_id.as_deref() != Some(ws_id.as_str())
                {
                    return;
                }
                view.tree_rows = rows;
                if let Some(target) = scroll_to
                    && let Some(idx) = view.tree_rows.iter().position(|r| r.path == target)
                {
                    view.tree_scroll.scroll_to_item(idx, ScrollStrategy::Center);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_tree_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace().cloned() else {
            return;
        };
        let ws_id = ws.id.clone();
        let show_hidden = ws.show_hidden;
        let compact_packages = ws.compact_packages;

        let set = self.expanded_dirs.entry(ws_id.clone()).or_default();
        let now_expanded = if set.remove(&dir) {
            false
        } else {
            set.insert(dir.clone());
            true
        };
        let expanded_snapshot = set.clone();

        // Fast incremental splice:
        // - Collapsing removes descendant rows in O(N) memory with ZERO filesystem I/O.
        // - Expanding reads ONLY the clicked directory's subtree off the UI thread instead of
        //   re-walking every other expanded directory (huge win on WSL symlinks / 9P mounts).
        if let Some(row_idx) = self.tree_rows.iter().position(|r| r.path == dir) {
            let parent_depth = self.tree_rows[row_idx].depth;
            if !now_expanded {
                self.tree_rows[row_idx].expanded = false;
                let mut end = row_idx + 1;
                while end < self.tree_rows.len() && self.tree_rows[end].depth > parent_depth {
                    end += 1;
                }
                if end > row_idx + 1 {
                    self.tree_rows.drain(row_idx + 1..end);
                }
                self.persist_state(cx);
                cx.notify();
                return;
            }

            // Immediately flip chevron so the click feels responsive while the single folder loads.
            self.tree_rows[row_idx].expanded = true;
            self.persist_state(cx);
            cx.notify();

            self.tree_rebuild_seq = self.tree_rebuild_seq.wrapping_add(1);
            let seq = self.tree_rebuild_seq;
            let runtime = self.runtime.clone();
            let dir_for_scan = dir.clone();

            cx.spawn(async move |this, cx| {
                let children = runtime
                    .spawn_blocking(move || {
                        aio_code::flatten_dir_subtree(
                            &dir_for_scan,
                            parent_depth + 1,
                            &expanded_snapshot,
                            show_hidden,
                            compact_packages,
                        )
                    })
                    .await
                    .unwrap_or_default();

                let _ = this.update(cx, |view, cx| {
                    if view.tree_rebuild_seq != seq
                        || view.store.active_workspace_id.as_deref() != Some(ws_id.as_str())
                    {
                        return;
                    }
                    let still_expanded = view
                        .expanded_dirs
                        .get(&ws_id)
                        .is_some_and(|s| s.contains(&dir));
                    if !still_expanded {
                        return;
                    }
                    if let Some(idx) = view.tree_rows.iter().position(|r| r.path == dir) {
                        let depth = view.tree_rows[idx].depth;
                        view.tree_rows[idx].expanded = true;
                        let mut end = idx + 1;
                        while end < view.tree_rows.len() && view.tree_rows[end].depth > depth {
                            end += 1;
                        }
                        view.tree_rows.splice(idx + 1..end, children);
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }

        self.rebuild_tree(None, cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// IDEA "Expand All": expands currently visible unexpanded non-excluded directories (capped
    /// per click so large multi-repo workspaces stay instant).
    pub fn expand_all_tree_dirs(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        let to_expand: Vec<PathBuf> = self
            .tree_rows
            .iter()
            .filter(|r| r.is_dir && !r.expanded && r.dir_role != TreeDirRole::Excluded)
            .take(250)
            .map(|r| r.path.clone())
            .collect();
        if to_expand.is_empty() {
            return;
        }
        let set = self.expanded_dirs.entry(ws_id).or_default();
        for dir in to_expand {
            set.insert(dir);
        }
        self.rebuild_tree(None, cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// IDEA "Collapse All": collapses all expanded directories in the active workspace tree.
    pub fn collapse_all_tree_dirs(&mut self, cx: &mut Context<Self>) {
        let Some(ws_id) = self.store.active_workspace_id.clone() else {
            return;
        };
        if let Some(set) = self.expanded_dirs.get_mut(&ws_id) {
            set.clear();
        }
        self.rebuild_tree(None, cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// IDEA "Select Opened File" (靶心按钮): expands ancestor chain and scrolls to active file.
    pub fn locate_active_file(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.active_workspace().cloned() else {
            return;
        };
        let Some(active) = self.active_file().cloned() else {
            return;
        };
        let ws_id = ws.id.clone();
        let root = ws.root();
        let mut expanded = self.expanded_dirs.entry(ws_id.clone()).or_default().clone();
        let show_hidden = ws.show_hidden;
        let compact_packages = ws.compact_packages;

        self.tree_rebuild_seq = self.tree_rebuild_seq.wrapping_add(1);
        let seq = self.tree_rebuild_seq;
        let runtime = self.runtime.clone();
        let active_target = active.clone();

        cx.spawn(async move |this, cx| {
            let (expanded, rows) = runtime
                .spawn_blocking(move || {
                    expand_ancestors_to_file(
                        &root,
                        &active_target,
                        &mut expanded,
                        show_hidden,
                        compact_packages,
                    );
                    let rows = flatten_tree(&root, &expanded, show_hidden, compact_packages);
                    (expanded, rows)
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                if view.tree_rebuild_seq != seq
                    || view.store.active_workspace_id.as_deref() != Some(ws_id.as_str())
                {
                    return;
                }
                view.expanded_dirs.insert(ws_id, expanded);
                view.tree_rows = rows;
                if let Some(idx) = view.tree_rows.iter().position(|r| r.path == active) {
                    view.tree_scroll.scroll_to_item(idx, ScrollStrategy::Center);
                }
                view.persist_state(cx);
                cx.notify();
            });
        })
        .detach();
    }

}

pub(super) use aio_code::{format_clean_host_path, strip_workspace_prefix};

pub(super) fn detect_env_from_host_path(path: &Path) -> ExecutionEnv {
    aio_platform::env::detect_wsl_env_from_host_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_wsl_unc_and_extended_prefix_variants_cleanly() {
        let ws_extended = Path::new(r"\\?\UNC\wsl.localhost\Ubuntu-24.04\home\dev\finance");
        let file_unc = Path::new(
            r"\\wsl.localhost\Ubuntu-24.04\home\dev\finance\finance-backend\src\App.java",
        );
        let file_wsl_dollar =
            Path::new(r"\\wsl$\ubuntu-24.04\home\dev\finance\finance-backend\src\App.java");
        assert_eq!(
            strip_workspace_prefix(file_unc, ws_extended).as_deref(),
            Some("finance-backend/src/App.java")
        );
        assert_eq!(
            strip_workspace_prefix(file_wsl_dollar, ws_extended).as_deref(),
            Some("finance-backend/src/App.java")
        );
        assert_eq!(
            format_clean_host_path(file_unc),
            "/home/dev/finance/finance-backend/src/App.java"
        );
    }

    #[test]
    fn detects_double_shift_and_rejects_interrupted_or_slow_taps() {
        let mut det = DoubleShiftDetector::default();
        let t0 = Instant::now();

        // Two bare Shift taps within window -> triggers!
        assert!(!det.on_bare_shift_tap(t0));
        assert!(det.on_bare_shift_tap(t0 + Duration::from_millis(200)));

        // Interrupted by another keystroke -> resets and does NOT trigger!
        assert!(!det.on_bare_shift_tap(t0 + Duration::from_millis(500)));
        det.reset();
        assert!(!det.on_bare_shift_tap(t0 + Duration::from_millis(620)));

        // Slow second tap (> 420ms) -> does NOT trigger!
        assert!(!det.on_bare_shift_tap(t0 + Duration::from_millis(1200)));
    }
}
