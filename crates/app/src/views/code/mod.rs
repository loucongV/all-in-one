//! Independent Code Workbench (Phase 1 MVP) powered by `aio-code` (OpenIDEA crates)
//! and `gpui-component::input::Editor`.
//!
//! Keeps workspace state completely separate from Agent projects, persisted in AIO's
//! SQLite `app_kv` (`code.workbench.v1`), never writing into opened project directories.

pub mod build;
mod editing;
mod editor_chrome;
pub mod git;
mod icons;
mod lsp;
mod navigation;
mod overlays;
mod render;
pub mod snippet;
mod workspace_browser;

pub use snippet::{
    CodeAgentSessionOption, CodeAgentSplitProps, CodeSnippetRef, compose_prompt_with_code_refs,
};

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use aio_code::ide_core::{LanguageId, Location};
use aio_code::ide_lsp::types::{ServerInfo, VirtualDocument};
use aio_code::{
    CodeKernel, CodeWorkbenchStoreState, CodeWorkspaceState, EndpointIndex, HttpMethod,
    LspPoolConfig, NavHistory, NavLocation, SavedCursor, SubprojectKey, TreeDirRole, TreeRow,
    expand_ancestors_to_file, flatten_tree, load_file_text, reload_file_if_changed, save_file_text,
    scan_gutter_nav_markers,
};
use aio_platform::{Database, ExecutionEnv};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window,
};
use gpui_base::input::{GutterColumn, InputHighlighterFactory, LineDecorationCollection};
use gpui_component::input::{EditorState, InputEvent, InputState, Position};

use super::code_highlight::openidea_highlighter_factory;
use super::modals::ListSelection;
use lsp::{
    CodeDefinitionProvider, CodeHoverProvider, GutterNavDecorationProvider, SharedGutterNavMarkers,
    SharedOpenedDoc, SharedProjectIndex, build_show_document_handler,
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyPathKind {
    Absolute,
    FileName,
    ContentRoot,
    RepositoryRoot,
    SourceRoot,
    PathWithLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CopyPathOption {
    pub kind: CopyPathKind,
    pub label: &'static str,
    pub toast: &'static str,
    pub value: String,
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
    BuildSettings,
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
    QuoteCodeToSession {
        snippet: CodeSnippetRef,
        session_id: String,
    },
    QuoteCodeToNewSession(CodeSnippetRef),
    QuoteCodePromptSession(CodeSnippetRef),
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
    GitLogLeftPane,
    GitLogRightPane,
    GitLogMetaPane,
    GitStashFilesPane,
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
pub(super) struct DirBrowseItem {
    pub name: String,
    pub path: PathBuf,
    pub is_git_repo: bool,
}

pub type SharedEndpointIndex = Arc<RwLock<Option<Arc<EndpointIndex>>>>;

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
    pub(super) markdown_modes: HashMap<PathBuf, MarkdownViewMode>,
    pub(super) primary_tabs: Vec<PathBuf>,
    pub(super) active_primary: Option<PathBuf>,
    pub(super) primary_tab_scroll: gpui::ScrollHandle,
    pub(super) split_tabs: Vec<PathBuf>,
    pub(super) active_split: Option<PathBuf>,
    pub(super) split_tab_scroll: gpui::ScrollHandle,
    pub(super) split_direction: SplitDirection,
    pub(super) active_pane: EditorPane,
    pub(super) histories: HashMap<String, NavHistory>,
    pub(super) subproject_servers: HashMap<SubprojectKey, Vec<ServerInfo>>,
    pub(super) lsp_installing: Option<(String, String)>,
    pub(super) auto_install_attempted: HashSet<String>,
    pub(super) failed_install_tool: Option<(String, String)>,

    pub(super) overlay: Option<CodeOverlay>,
    pub(super) workspace_path_input: Entity<InputState>,
    pub(super) browse_env: ExecutionEnv,
    pub(super) browse_dir: PathBuf,
    pub(super) browse_show_hidden: bool,
    pub(super) browse_loading: bool,
    pub(super) browse_seq: u64,
    pub(super) browse_entries: Vec<DirBrowseItem>,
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
    pub(super) hovered_gutter_nav: Option<(PathBuf, u32)>,
    pub(super) editor_dragging_selection: bool,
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

        let workspace_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入本地代码目录路径，例如 /home/user/workspace")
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
            &workspace_path_input,
            window,
            |this, state, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.overlay_error = None;
                    let raw = state.read(cx).value().to_string();
                    let p = this.resolve_workspace_input_path(raw.trim());
                    if p.is_dir() && p != this.browse_dir {
                        this.browse_dir = p;
                        this.refresh_browse_entries(cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_add_workspace(window, cx);
                }
                _ => {}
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
            |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.run_custom_maven_goal(window, cx);
                }
            },
        );

        let browse_dir = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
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
            markdown_modes: HashMap::new(),
            primary_tabs: Vec::new(),
            active_primary: None,
            primary_tab_scroll: gpui::ScrollHandle::new(),
            split_tabs: Vec::new(),
            active_split: None,
            split_tab_scroll: gpui::ScrollHandle::new(),
            split_direction: SplitDirection::Right,
            active_pane: EditorPane::Primary,
            histories: HashMap::new(),
            subproject_servers: HashMap::new(),
            lsp_installing: None,
            auto_install_attempted: HashSet::new(),
            failed_install_tool: None,
            overlay: None,
            workspace_path_input,
            browse_env: ExecutionEnv::Local,
            browse_dir,
            browse_show_hidden: false,
            browse_loading: false,
            browse_seq: 0,
            browse_entries: Vec::new(),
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
            hovered_gutter_nav: None,
            editor_dragging_selection: false,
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

    pub(super) fn resize_code_panel(&mut self, position: gpui::Point<gpui::Pixels>, window: &Window) {
        let Some(drag) = self.panel_resize else {
            return;
        };
        let viewport = window.viewport_size();
        let min_split = crate::theme::CODE_SPLIT_PANEL_MIN_WIDTH;
        let min_bottom = crate::theme::CODE_BOTTOM_PANEL_MIN_HEIGHT;
        match drag.target {
            CodePanelResizeTarget::BuildRightPanel => {
                let max_w = (f32::from(viewport.width) - 420.0).max(260.0);
                self.build.panel_width =
                    (drag.start_size + f32::from(drag.start_pos.x - position.x))
                        .clamp(min_split, max_w);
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
            CodePanelResizeTarget::GitLogLeftPane => {
                let max_w = (f32::from(viewport.width) * 0.45).max(280.0);
                self.git.log_branches_width =
                    (drag.start_size + f32::from(position.x - drag.start_pos.x))
                        .clamp(min_split, max_w);
            }
            CodePanelResizeTarget::GitLogRightPane => {
                let max_w = (f32::from(viewport.width) * 0.5).max(280.0);
                self.git.log_details_width =
                    (drag.start_size + f32::from(drag.start_pos.x - position.x))
                        .clamp(min_split, max_w);
            }
            CodePanelResizeTarget::GitLogMetaPane => {
                let max_h = (self.git.log_height - 100.0).max(80.0);
                self.git.log_meta_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y)).clamp(64.0, max_h);
            }
            CodePanelResizeTarget::GitStashFilesPane => {
                let max_h = (f32::from(viewport.height) * 0.65).max(260.0);
                self.git.stash_files_height =
                    (drag.start_size + f32::from(drag.start_pos.y - position.y))
                        .clamp(110.0, max_h);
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
        let tab = editing::tab_size_for_language(&buf.language);
        let lang = buf.language.clone();
        let text = ed_read.value().to_string();
        let sel = ed_read.selected_range();

        let edit = if !ctrl && !alt && !shift && key == "backspace" {
            editing::compute_smart_backspace(&text, sel, tab)
        } else if !ctrl && !alt && !shift && key == "enter" {
            editing::compute_smart_enter(&text, sel, &lang, tab)
        } else if !ctrl && !alt && shift && key == "enter" {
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
        let selected_range = editor.selected_range();
        let cursor_line = editor.cursor_position().line;
        let (start_line, end_line, content, truncated) =
            snippet::extract_snippet_from_text(text.as_ref(), selected_range, cursor_line)?;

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
            cx.emit(CodeWorkbenchEvent::QuoteCodePromptSession(snippet));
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
            cx.emit(CodeWorkbenchEvent::QuoteCodeToSession {
                snippet,
                session_id,
            });
        }
    }

    pub fn quote_file_to_new_session(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(snippet) = self.extract_code_snippet_for_path(&path, cx) {
            cx.emit(CodeWorkbenchEvent::QuoteCodeToNewSession(snippet));
        }
    }

    /// Observes `EditorState` and notifies `CodeWorkbenchView` only when a non-empty text
    /// selection appears, changes, clears, or scrolls—ignoring idle caret blink ticks.
    fn observe_editor_selection(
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

    fn active_workspace_mut(&mut self) -> Option<&mut CodeWorkspaceState> {
        let id = self.store.active_workspace_id.clone()?;
        self.store.workspaces.iter_mut().find(|w| w.id == id)
    }

    pub fn active_file_in_pane(&self, pane: EditorPane) -> Option<&PathBuf> {
        match pane {
            EditorPane::Primary => self.active_primary.as_ref(),
            EditorPane::Split => self.active_split.as_ref(),
        }
    }

    pub fn active_file(&self) -> Option<&PathBuf> {
        self.active_file_in_pane(self.active_pane)
            .or(self.active_primary.as_ref())
            .or(self.active_split.as_ref())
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
            .primary_tabs
            .iter()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let active_file = self
            .active_primary
            .as_ref()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned());
        let split_files: Vec<String> = self
            .split_tabs
            .iter()
            .filter(|p| self.buffers.get(*p).is_none_or(|b| b.virtual_uri.is_none()))
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let active_split_file = self
            .active_split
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
        self.buffers.clear();
        self.primary_tabs.clear();
        self.active_primary = None;
        self.split_tabs.clear();
        self.active_split = None;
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

        for raw in &ws.open_files {
            let path = PathBuf::from(raw);
            if path.is_file() {
                let _ = self.ensure_buffer(&path, ws.cursors.get(raw).cloned(), window, cx);
                if self.buffers.contains_key(&path) && !self.primary_tabs.contains(&path) {
                    self.primary_tabs.push(path);
                }
            }
        }
        self.active_primary = ws
            .active_file
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| self.primary_tabs.contains(p))
            .or_else(|| self.primary_tabs.first().cloned());

        for raw in &ws.split_files {
            let path = PathBuf::from(raw);
            if path.is_file() {
                let _ = self.ensure_buffer(&path, ws.cursors.get(raw).cloned(), window, cx);
                if self.buffers.contains_key(&path) && !self.split_tabs.contains(&path) {
                    self.split_tabs.push(path);
                }
            }
        }
        self.active_split = ws
            .active_split_file
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| self.split_tabs.contains(p))
            .or_else(|| self.split_tabs.first().cloned());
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

    fn refresh_endpoint_index_for_file(&self, file_path: PathBuf) {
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
                self.primary_tabs.clear();
                self.active_primary = None;
                self.split_tabs.clear();
                self.active_split = None;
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

    fn ensure_buffer(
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
        let factory = self.highlighter_factory.clone();
        let lang_str = language.as_str().to_owned();
        let readonly = loaded.readonly;
        let lsp_doc: SharedOpenedDoc = Arc::new(Mutex::new(None));
        let path_owned = path.to_path_buf();
        let gutter_nav_markers: SharedGutterNavMarkers = Arc::new(RwLock::new(
            scan_gutter_nav_markers(&language, &loaded.text),
        ));

        let def_provider = Rc::new(CodeDefinitionProvider {
            file_path: path_owned.clone(),
            language: language.clone(),
        });
        let hover_provider = Rc::new(CodeHoverProvider {
            kernel: Arc::clone(&self.kernel),
            runtime: self.runtime.clone(),
            doc: Arc::clone(&lsp_doc),
        });
        let show_document = build_show_document_handler(cx.entity().downgrade(), Arc::clone(&lsp_doc));

        let editor_tab_size = editing::tab_size_for_language(&language);
        let editor = cx.new(|cx| {
            let mut st = EditorState::new(window, cx)
                .line_number(true)
                .folding(true)
                .searchable(true)
                .soft_wrap(false)
                .indent_guides(true)
                .tab_size(editor_tab_size)
                .context_menu(false)
                .gutter_order([
                    GutterColumn::FoldIcons,
                    GutterColumn::Icons,
                    GutterColumn::LineNumbers,
                    GutterColumn::Decorations,
                ]);
            st.set_highlighter_factory(factory, cx);
            st.set_highlighter(lang_str, cx);
            st.set_readonly(readonly, cx);
            st.lsp_mut().definition_provider = Some(def_provider);
            st.lsp_mut().hover_provider = Some(hover_provider);
            st.lsp_mut().show_document = Some(show_document);
            st
        });
        let gutter_nav_decorations = editor.update(cx, |st, cx| {
            st.set_value(loaded.text.clone(), window, cx);
            if let Some(cur) = saved_cursor {
                st.set_cursor_position(
                    Position {
                        line: cur.line,
                        character: cur.col,
                    },
                    window,
                    cx,
                );
                if cur.scroll_y > 0.0 {
                    st.set_scroll_y_f64(cur.scroll_y, cx);
                }
            }
            st.create_line_decorations_collection(
                Rc::new(GutterNavDecorationProvider {
                    markers: Arc::clone(&gutter_nav_markers),
                }),
                cx,
            )
        });

        let sub_path = path_owned.clone();
        let sub = cx.subscribe(&editor, move |this, state, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(buf) = this.buffers.get_mut(&sub_path)
            {
                let current = state.read(cx).value();
                let is_dirty = current.as_ref() != buf.saved_text.as_str();
                if buf.dirty != is_dirty {
                    buf.dirty = is_dirty;
                    cx.notify();
                }
                buf.selection_stack.clear();

                // Debounce gutter navigation icon rescanning off the UI thread so typing in
                // large files stays 60fps with zero synchronous full-buffer scan per keystroke.
                buf.gutter_scan_seq = buf.gutter_scan_seq.wrapping_add(1);
                let seq = buf.gutter_scan_seq;
                let lang = buf.language.clone();
                let markers_slot = Arc::clone(&buf.gutter_nav_markers);
                let text_snapshot = current.to_string();
                let path_key = sub_path.clone();
                let runtime = this.runtime.clone();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(240))
                        .await;
                    let still_latest = this
                        .read_with(cx, |view, _| {
                            view.buffers
                                .get(&path_key)
                                .is_some_and(|b| b.gutter_scan_seq == seq)
                        })
                        .unwrap_or(false);
                    if !still_latest {
                        return;
                    }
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
            let factory = self.highlighter_factory.clone();
            let lang_str = vdoc.language_id.as_str().to_owned();
            let lsp_doc: SharedOpenedDoc = Arc::new(Mutex::new(None));
            let gutter_nav_markers: SharedGutterNavMarkers = Arc::new(RwLock::new(
                scan_gutter_nav_markers(&vdoc.language_id, &vdoc.text),
            ));

            let def_provider = Rc::new(CodeDefinitionProvider {
                file_path: key.clone(),
                language: vdoc.language_id.clone(),
            });
            let hover_provider = Rc::new(CodeHoverProvider {
                kernel: Arc::clone(&self.kernel),
                runtime: self.runtime.clone(),
                doc: Arc::clone(&lsp_doc),
            });
            let show_document =
                build_show_document_handler(cx.entity().downgrade(), Arc::clone(&lsp_doc));

            let vdoc_tab_size = editing::tab_size_for_language(&vdoc.language_id);
            let editor = cx.new(|cx| {
                let mut st = EditorState::new(window, cx)
                    .line_number(true)
                    .folding(true)
                    .searchable(true)
                    .soft_wrap(false)
                    .indent_guides(true)
                    .tab_size(vdoc_tab_size)
                    .context_menu(false)
                    .gutter_order([
                        GutterColumn::FoldIcons,
                        GutterColumn::Icons,
                        GutterColumn::LineNumbers,
                        GutterColumn::Decorations,
                    ]);
                st.set_highlighter_factory(factory, cx);
                st.set_highlighter(lang_str, cx);
                st.set_readonly(true, cx);
                st.lsp_mut().definition_provider = Some(def_provider);
                st.lsp_mut().hover_provider = Some(hover_provider);
                st.lsp_mut().show_document = Some(show_document);
                st
            });
            let gutter_nav_decorations = editor.update(cx, |st, cx| {
                st.set_value(vdoc.text.clone(), window, cx);
                st.create_line_decorations_collection(
                    Rc::new(GutterNavDecorationProvider {
                        markers: Arc::clone(&gutter_nav_markers),
                    }),
                    cx,
                )
            });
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

        let pane = self.active_pane;
        let tab_idx = match pane {
            EditorPane::Primary => {
                if let Some(ix) = self.primary_tabs.iter().position(|p| p == &key) {
                    ix
                } else {
                    self.primary_tabs.push(key.clone());
                    self.primary_tabs.len() - 1
                }
            }
            EditorPane::Split => {
                if let Some(ix) = self.split_tabs.iter().position(|p| p == &key) {
                    ix
                } else {
                    self.split_tabs.push(key.clone());
                    self.split_tabs.len() - 1
                }
            }
        };
        match pane {
            EditorPane::Primary => self.active_primary = Some(key.clone()),
            EditorPane::Split => self.active_split = Some(key.clone()),
        }
        self.scroll_tab_into_view(pane, tab_idx, window, cx);
        if let Some(buf) = self.buffers.get(&key) {
            buf.editor.update(cx, |st, cx| {
                if let Some((line, col)) = target_pos {
                    st.set_cursor_position(
                        Position {
                            line,
                            character: col,
                        },
                        window,
                        cx,
                    );
                } else {
                    st.focus(window, cx);
                }
            });
        }
        self.push_current_to_history(cx);
        self.notice = None;
        cx.notify();
    }

    pub(super) fn tab_scroll_handle(&self, pane: EditorPane) -> &gpui::ScrollHandle {
        match pane {
            EditorPane::Primary => &self.primary_tab_scroll,
            EditorPane::Split => &self.split_tab_scroll,
        }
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

        // Record previous cursor position in NavHistory before jumping away.
        if record_history {
            self.push_current_to_history(cx);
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

        let tab_idx = match pane {
            EditorPane::Primary => {
                let ix = if let Some(ix) = self.primary_tabs.iter().position(|p| p == &path) {
                    ix
                } else {
                    self.primary_tabs.push(path.clone());
                    self.primary_tabs.len() - 1
                };
                self.active_primary = Some(path.clone());
                ix
            }
            EditorPane::Split => {
                let ix = if let Some(ix) = self.split_tabs.iter().position(|p| p == &path) {
                    ix
                } else {
                    self.split_tabs.push(path.clone());
                    self.split_tabs.len() - 1
                };
                self.active_split = Some(path.clone());
                ix
            }
        };
        self.active_pane = pane;
        self.scroll_tab_into_view(pane, tab_idx, window, cx);

        if let Some(buf) = self.buffers.get(&path) {
            buf.editor.update(cx, |st, cx| {
                if let Some((line, col)) = target_pos {
                    st.set_cursor_position(
                        Position {
                            line,
                            character: col,
                        },
                        window,
                        cx,
                    );
                } else {
                    st.focus(window, cx);
                }
            });
        }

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
    fn normalize_workspace_file_path(&self, path: PathBuf) -> PathBuf {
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
        let source_tab_count = match source_pane {
            EditorPane::Primary => self.primary_tabs.len(),
            EditorPane::Split => self.split_tabs.len(),
        };
        let target_had_tabs = match target_pane {
            EditorPane::Primary => !self.primary_tabs.is_empty(),
            EditorPane::Split => !self.split_tabs.is_empty(),
        };

        self.open_file(path.clone(), target_pane, None, true, window, cx);

        // Only remove from source pane when doing "Split and Move" and it won't collapse the split
        // right back into a single pane.
        if move_tab && (source_tab_count > 1 || target_had_tabs) {
            self.close_tab(&path, source_pane, window, cx);
            self.active_pane = if self.split_tabs.is_empty() {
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
        let anchor_idx = match pane {
            EditorPane::Primary => self.primary_tabs.iter().position(|p| p == anchor_path),
            EditorPane::Split => self.split_tabs.iter().position(|p| p == anchor_path),
        };
        let Some(anchor_idx) = anchor_idx else {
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
        let anchor_idx = match pane {
            EditorPane::Primary => self.primary_tabs.iter().position(|p| p == anchor_path),
            EditorPane::Split => self.split_tabs.iter().position(|p| p == anchor_path),
        };
        let Some(anchor_idx) = anchor_idx else {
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
        let mut removed = Vec::new();
        match pane {
            EditorPane::Primary => {
                let active_pos = self
                    .active_primary
                    .as_ref()
                    .and_then(|a| self.primary_tabs.iter().position(|p| p == a));
                let mut kept = Vec::with_capacity(self.primary_tabs.len());
                for (ix, p) in self.primary_tabs.drain(..).enumerate() {
                    if should_close(&p, ix) {
                        removed.push(p);
                    } else {
                        kept.push(p);
                    }
                }
                self.primary_tabs = kept;
                if let Some(cur) = &self.active_primary
                    && !self.primary_tabs.contains(cur)
                {
                    let idx = active_pos.unwrap_or(0);
                    self.active_primary = if idx < self.primary_tabs.len() {
                        Some(self.primary_tabs[idx].clone())
                    } else {
                        self.primary_tabs.last().cloned()
                    };
                }
                if self.primary_tabs.is_empty() && !self.split_tabs.is_empty() {
                    std::mem::swap(&mut self.primary_tabs, &mut self.split_tabs);
                    self.active_primary = self.active_split.take();
                    self.active_pane = EditorPane::Primary;
                }
            }
            EditorPane::Split => {
                let active_pos = self
                    .active_split
                    .as_ref()
                    .and_then(|a| self.split_tabs.iter().position(|p| p == a));
                let mut kept = Vec::with_capacity(self.split_tabs.len());
                for (ix, p) in self.split_tabs.drain(..).enumerate() {
                    if should_close(&p, ix) {
                        removed.push(p);
                    } else {
                        kept.push(p);
                    }
                }
                self.split_tabs = kept;
                if let Some(cur) = &self.active_split
                    && !self.split_tabs.contains(cur)
                {
                    let idx = active_pos.unwrap_or(0);
                    self.active_split = if idx < self.split_tabs.len() {
                        Some(self.split_tabs[idx].clone())
                    } else {
                        self.split_tabs.last().cloned()
                    };
                }
                if self.split_tabs.is_empty() {
                    self.active_pane = EditorPane::Primary;
                }
            }
        }

        if removed.is_empty() {
            return;
        }

        // Drop buffers no longer referenced by either pane and notify LSP.
        for path in removed {
            let still_open = self.primary_tabs.iter().any(|p| p == &path)
                || self.split_tabs.iter().any(|p| p == &path);
            if !still_open
                && let Some(buf) = self.buffers.remove(&path)
                && let Some(doc) = buf.lsp_doc.lock().expect("doc lock").clone()
            {
                let kernel = Arc::clone(&self.kernel);
                let runtime = self.runtime.clone();
                runtime.spawn(async move {
                    kernel.lsp_pool().did_close(&doc).await;
                });
            }
        }

        if let Some(next_path) = self.active_file().cloned()
            && let Some(buf) = self.buffers.get(&next_path)
        {
            buf.editor.update(cx, |st, cx| st.focus(window, cx));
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

    pub(super) fn build_copy_path_options(
        &self,
        path: &Path,
        is_dir: bool,
        cx: &App,
    ) -> Vec<CopyPathOption> {
        let ws_root = self.active_workspace().map(CodeWorkspaceState::root);
        let repo_root = self.find_containing_git_repo_root(path);
        let line_1 = (!is_dir)
            .then(|| {
                self.buffers
                    .get(path)
                    .map(|buf| buf.editor.read(cx).cursor_position().line + 1)
            })
            .flatten();
        build_copy_path_options_from_roots(
            path,
            is_dir,
            ws_root.as_deref(),
            repo_root.as_deref(),
            line_1,
        )
    }

    /// Finds the deepest in-memory Git repository root containing `path` (0 disk I/O).
    fn find_containing_git_repo_root(&self, path: &Path) -> Option<PathBuf> {
        self.git
            .repos
            .iter()
            .filter(|repo| strip_workspace_prefix(path, &repo.host_root).is_some())
            .max_by_key(|repo| repo.host_root.as_os_str().len())
            .map(|repo| repo.host_root.clone())
    }

    pub(super) fn copy_path_value(
        &mut self,
        value: String,
        toast_label: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.write_to_clipboard(ClipboardItem::new_string(value));
        self.set_transient_notice(toast_label, 2, cx);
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
            .filter(|(_, b)| !b.dirty && b.virtual_uri.is_none())
            .map(|(p, b)| (p.clone(), b.mtime_ms, b.disk_len))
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

    /// Explicitly reloads a single buffer from disk (triggered from context menu), even if dirty.
    pub fn force_reload_buffer_from_disk(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_root) = self.active_workspace().map(CodeWorkspaceState::root) else {
            return;
        };
        if self
            .buffers
            .get(&path)
            .is_none_or(|b| b.virtual_uri.is_some())
        {
            return;
        }
        let runtime = self.runtime.clone();
        let path_bg = path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let res = runtime
                .spawn_blocking(move || load_file_text(&ws_root, &path_bg))
                .await;
            let _ = this.update_in(cx, |view, window, cx| match res {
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

    fn apply_reloaded_buffer(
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

        buf.editor.update(cx, |st, cx| {
            let prev_pos = st.cursor_position();
            let prev_scroll = st.scroll_y_f64();
            st.set_readonly(loaded.readonly, cx);
            st.set_value(new_text.clone(), window, cx);
            let clamped_line = prev_pos.line.min(line_count.saturating_sub(1));
            st.set_cursor_position(
                Position {
                    line: clamped_line,
                    character: prev_pos.character,
                },
                window,
                cx,
            );
            if prev_scroll > 0.0 {
                st.set_scroll_y_f64(prev_scroll, cx);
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
        use std::sync::atomic::Ordering;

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
            let dc = index.disk_changes(&[root]);
            let mut changed = dc.created;
            changed.extend(dc.modified);
            if !changed.is_empty() || !dc.removed.is_empty() {
                index.update(&changed, &dc.removed);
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
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let ws_root = self
            .active_workspace()
            .map(CodeWorkspaceState::root)
            .unwrap_or_else(|| PathBuf::from("/"));
        match load_file_text(&ws_root, &path) {
            Ok(loaded) => {
                if let Some(buf) = self.buffers.get_mut(&path) {
                    buf.saved_text = loaded.text.clone();
                    buf.mtime_ms = loaded.mtime_ms;
                    buf.dirty = false;
                    buf.readonly = loaded.readonly;
                    buf.editor.update(cx, |st, cx| {
                        st.set_readonly(loaded.readonly, cx);
                        st.set_value(loaded.text, window, cx);
                    });
                }
                self.set_transient_notice("已从磁盘重新加载文件", 3, cx);
            }
            Err(err) => self.set_notice(err.to_string(), true),
        }
        cx.notify();
    }

    fn push_current_to_history(&mut self, cx: &App) {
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
        let loc = self
            .histories
            .get_mut(&ws_id)
            .and_then(NavHistory::back);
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
        let loc = self
            .histories
            .get_mut(&ws_id)
            .and_then(NavHistory::forward);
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

    /// IDEA `Ctrl+W`: expands selection along OpenIDEA's Tree-sitter AST ranges.
    pub fn expand_selection(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get_mut(&path) else {
            return;
        };
        let (text, cur_range, cursor) = {
            let st = buf.editor.read(cx);
            (st.value().to_string(), st.selected_range(), st.cursor())
        };
        let ast_ranges = self.kernel.selection_ranges(&buf.language, &text, cursor);
        let next = ast_ranges
            .into_iter()
            .map(|r| {
                let s = pos_to_byte(&text, r.start.line, r.start.col);
                let e = pos_to_byte(&text, r.end.line, r.end.col);
                s..e
            })
            .find(|r| {
                r.start <= cur_range.start
                    && r.end >= cur_range.end
                    && (r.end - r.start) > (cur_range.end - cur_range.start)
            });

        if let Some(target) = next {
            buf.selection_stack.push(cur_range);
            buf.editor.update(cx, |st, cx| {
                st.set_selected_range(target, cx);
            });
            cx.notify();
        }
    }

    /// IDEA `Ctrl+Shift+W`: shrinks selection back to the previous step.
    pub fn shrink_selection(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get_mut(&path) else {
            return;
        };
        if let Some(prev) = buf.selection_stack.pop() {
            buf.editor.update(cx, |st, cx| {
                st.set_selected_range(prev, cx);
            });
            cx.notify();
        }
    }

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

pub(super) use aio_code::{format_clean_host_path, strip_workspace_prefix};

fn build_copy_path_options_from_roots(
    path: &Path,
    is_dir: bool,
    ws_root: Option<&Path>,
    repo_root: Option<&Path>,
    line_1: Option<u32>,
) -> Vec<CopyPathOption> {
    let absolute = format_clean_host_path(path);
    let content_rel = ws_root.and_then(|root| strip_workspace_prefix(path, root));
    let repo_rel = repo_root.and_then(|root| strip_workspace_prefix(path, root));
    let base_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty());

    let mut options = Vec::with_capacity(6);
    options.push(CopyPathOption {
        kind: CopyPathKind::Absolute,
        label: "绝对路径",
        toast: "已复制绝对路径",
        value: absolute.clone(),
    });

    if let Some(name) = base_name {
        options.push(CopyPathOption {
            kind: CopyPathKind::FileName,
            label: if is_dir { "目录名" } else { "文件名" },
            toast: if is_dir { "已复制目录名" } else { "已复制文件名" },
            value: name,
        });
    }

    if let Some(ref rel) = content_rel
        && !rel.is_empty()
        && *rel != absolute
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::ContentRoot,
            label: "相对项目根路径",
            toast: "已复制相对项目根路径",
            value: rel.clone(),
        });
    }

    if let Some(ref r_rel) = repo_rel
        && !r_rel.is_empty()
        && Some(r_rel.as_str()) != content_rel.as_deref()
        && *r_rel != absolute
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::RepositoryRoot,
            label: "相对仓库根路径",
            toast: "已复制相对仓库根路径",
            value: r_rel.clone(),
        });
    }

    let source_basis = repo_rel.as_deref().or(content_rel.as_deref());
    if let Some(src_rel) = source_basis.and_then(strip_source_root_prefix)
        && Some(src_rel.as_str()) != content_rel.as_deref()
        && Some(src_rel.as_str()) != repo_rel.as_deref()
    {
        options.push(CopyPathOption {
            kind: CopyPathKind::SourceRoot,
            label: "相对源码根路径",
            toast: "已复制相对源码根路径",
            value: src_rel,
        });
    }

    if !is_dir
        && let Some(ln) = line_1
    {
        let display_rel = content_rel
            .as_deref()
            .or(repo_rel.as_deref())
            .unwrap_or(&absolute);
        options.push(CopyPathOption {
            kind: CopyPathKind::PathWithLine,
            label: "路径与行号",
            toast: "已复制路径与行号",
            value: format!("{display_rel}:{ln}"),
        });
    }

    options
}

/// Extracts the path relative to a conventional language source root (e.g. `src/main/java/`,
/// `src/test/java/`, `src/main/resources/`, `src/`) matching JetBrains IDEA's
/// `Path From Source Root`.
fn strip_source_root_prefix(relative_posix: &str) -> Option<String> {
    const MARKERS: &[&str] = &[
        "src/main/java/",
        "src/test/java/",
        "src/main/kotlin/",
        "src/test/kotlin/",
        "src/main/scala/",
        "src/test/scala/",
        "src/main/resources/",
        "src/test/resources/",
        "src/",
    ];
    for marker in MARKERS {
        if let Some(rest) = relative_posix.strip_prefix(marker)
            && !rest.is_empty()
        {
            return Some(rest.to_owned());
        }
        let nested = format!("/{marker}");
        if let Some(idx) = relative_posix.find(&nested) {
            let rest = &relative_posix[idx + nested.len()..];
            if !rest.is_empty() {
                return Some(rest.to_owned());
            }
        }
    }
    None
}

pub(super) fn detect_env_from_host_path(path: &Path) -> ExecutionEnv {
    aio_platform::env::detect_wsl_env_from_host_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_all_copy_path_reference_variants_for_files_and_dirs() {
        let ws_root = Path::new("/home/dev/erp");
        let repo_root = Path::new("/home/dev/erp/workhub-admin");
        let file = Path::new("/home/dev/erp/workhub-admin/src/main/java/com/demo/App.java");

        let file_opts =
            build_copy_path_options_from_roots(file, false, Some(ws_root), Some(repo_root), Some(42));
        fn find_val(opts: &[CopyPathOption], kind: CopyPathKind) -> Option<(&'static str, &str)> {
            opts.iter()
                .find(|o| o.kind == kind)
                .map(|o| (o.label, o.value.as_str()))
        }
        assert_eq!(
            find_val(&file_opts, CopyPathKind::Absolute),
            Some(("绝对路径", "/home/dev/erp/workhub-admin/src/main/java/com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::FileName),
            Some(("文件名", "App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::ContentRoot),
            Some(("相对项目根路径", "workhub-admin/src/main/java/com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::RepositoryRoot),
            Some(("相对仓库根路径", "src/main/java/com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::SourceRoot),
            Some(("相对源码根路径", "com/demo/App.java"))
        );
        assert_eq!(
            find_val(&file_opts, CopyPathKind::PathWithLine),
            Some(("路径与行号", "workhub-admin/src/main/java/com/demo/App.java:42"))
        );

        let dir = Path::new("/home/dev/erp/workhub-admin/src/main/java/com/demo");
        let dir_opts =
            build_copy_path_options_from_roots(dir, true, Some(ws_root), Some(repo_root), None);
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::FileName),
            Some(("目录名", "demo"))
        );
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::RepositoryRoot),
            Some(("相对仓库根路径", "src/main/java/com/demo"))
        );
        assert_eq!(
            find_val(&dir_opts, CopyPathKind::SourceRoot),
            Some(("相对源码根路径", "com/demo"))
        );
        assert_eq!(find_val(&dir_opts, CopyPathKind::PathWithLine), None);

        // Single-repo workspace: repo root equals workspace root -> omit duplicate RepositoryRoot.
        let single_opts =
            build_copy_path_options_from_roots(file, false, Some(repo_root), Some(repo_root), None);
        assert_eq!(find_val(&single_opts, CopyPathKind::RepositoryRoot), None);
        assert_eq!(
            find_val(&single_opts, CopyPathKind::ContentRoot),
            Some(("相对项目根路径", "src/main/java/com/demo/App.java"))
        );
    }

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
