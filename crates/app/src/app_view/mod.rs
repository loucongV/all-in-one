mod code_split;
mod keystrokes;
mod preview;
mod prompt_dispatch;
mod timeline_synthesis;
mod types;
mod wiki_bridge;

pub use types::{
    ActiveModal, AtMentionsMemo, CachedReplyMeta, CachedTimelineTextView, ContextRefPreviewKind,
    DomainTab, InspectorTab, ModalError, ModalErrorField, NewSessionWorkdir, ReplyCacheKey,
    ResizeTarget, SettingsSection, TimelineListSync, command_text, is_ui_meta_command,
    parse_preview_target,
};
pub(crate) use preview::resolve_attachment_host_path_for_env;
pub(crate) use types::default_meta_commands;
use code_split::code_agent_split_bounds;
use keystrokes::ComposerHistoryState;
use types::{PreviewHighlightProvider, SessionDraftStore};

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aio_agent::{AgentKind, AgentReport, NativeSessionSummary};
use aio_platform::ExecutionEnv;
use aio_platform::worktree::ChangedFile;
use aio_workbench::{
    BOT_PROJECT_ID, PreviewContent, SessionStatus, SessionViewSnapshot, TerminalDockSide, UiPrefs,
    VaultEntry, WIKI_PROJECT_ID, WikiAiTaskKind, WorkbenchEvent, WorkbenchService,
};
use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Context, Entity, Focusable as _, FollowMode,
    InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton,
    MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::LineDecorationCollection;
use gpui_component::input::{EditorState, InputEvent, InputState, TextareaState};
use gpui_component::{window_corner_radii, window_paddings};

use crate::theme::{
    ACCENT_BLUE, BG_CARD, BG_HOVER, BORDER_STRONG, IconName, RightPaneSize, TEXT_PRIMARY, c, icon,
    tip,
};
use crate::views::agent_stage::PendingContextRef;
use crate::views::code::{
    CodeAgentSplitProps, CodeSnippetRef, CodeWorkbenchEvent, CodeWorkbenchView,
};
use crate::views::hosts::{Connect, CredentialsChanged, HostsView};
use crate::views::modals::vault_picker::VaultPickerContext;
use crate::views::modals::ListSelection;
use crate::views::shortcuts::ShortcutCategory;
use crate::views::sql::SqlWorkbenchView;
use crate::views::terminal::{TerminalEvent, TerminalView};
use crate::views::vault::{VaultEvent, VaultView};
use crate::views::workspace_sidebar::{InspectorLayout, RightPanes, Sidebars};

/// Encapsulates all per-slot conversation state shared between the primary Agent stage
/// (`TimelineSlot::Main`) and the persistent right-side Bot drawer (`TimelineSlot::Bot`).
pub(crate) struct ConversationSlotState {
    pub input: Entity<TextareaState>,
    history: ComposerHistoryState,
    pub slash_selection: ListSelection,
    pub pending_images: Vec<String>,
    pub pending_vault_refs: Vec<VaultEntry>,
    pub pending_context_refs: Vec<PendingContextRef>,
    pub at_mentions_cache: std::cell::RefCell<Option<AtMentionsMemo>>,
    /// Virtualized variable-height list for the conversation timeline so long-context
    /// sessions only lay out and paint visible viewport blocks (+ overdraw).
    pub timeline_list_state: ListState,
    pub timeline_list_sync: std::cell::RefCell<TimelineListSync>,
    pub timeline_text_views:
        std::rc::Rc<std::cell::RefCell<HashMap<usize, Vec<CachedTimelineTextView>>>>,
}

impl ConversationSlotState {
    fn new(
        slot: crate::views::agent_stage::TimelineSlot,
        placeholder: &'static str,
        max_rows: usize,
        track_scroll_to_bottom: bool,
        window: &mut Window,
        cx: &mut Context<AioApp>,
    ) -> (Self, Subscription) {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, max_rows)
                .submit_on_enter(true)
                .placeholder(placeholder)
        });
        let sub_input = cx.subscribe_in(
            &input,
            window,
            move |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    let s = this.slot_mut(slot);
                    if !s.history.applying {
                        s.history.reset();
                    }
                    s.slash_selection.reset();
                    if this.active_at_query_for(slot, cx).is_some() {
                        this.ensure_at_file_cache_for(slot, cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => match slot {
                    crate::views::agent_stage::TimelineSlot::Main => {
                        this.submit_prompt(window, cx);
                    }
                    crate::views::agent_stage::TimelineSlot::Bot => {
                        let delivery = this.effective_busy_delivery_for(slot);
                        this.submit_prompt_for(slot, delivery, window, cx);
                    }
                },
                _ => {}
            },
        );

        let timeline_text_views: std::rc::Rc<
            std::cell::RefCell<HashMap<usize, Vec<CachedTimelineTextView>>>,
        > = std::rc::Rc::new(std::cell::RefCell::new(HashMap::new()));
        // Use `ListAlignment::Top` + `FollowMode::Tail` (matching GPUI's follow-tail contract):
        // short conversations start naturally at the top, long conversations follow the tail
        // until the user scrolls up, and shrinking/collapsing tail items never clears
        // `scroll_anchor` back to bottom.
        let timeline_list_state = ListState::new(0, ListAlignment::Top, px(1200.0));
        timeline_list_state.set_follow_mode(FollowMode::Tail);
        let tv_ready = std::rc::Rc::clone(&timeline_text_views);
        timeline_list_state.set_item_measurement_readiness(move |block_ix, cx| {
            tv_ready
                .borrow()
                .get(&block_ix)
                .is_none_or(|entries| entries.iter().all(|e| !e.state.read(cx).is_parsing()))
        });
        if track_scroll_to_bottom {
            let weak_app = cx.entity().downgrade();
            timeline_list_state.set_scroll_handler(move |ev, _window, cx| {
                // Never borrow `timeline_list_state` inside `scroll_handler` — GPUI
                // invokes this callback while holding `RefCell::borrow_mut()` on `ListState`.
                let show = !ev.is_following_tail;
                let _ = weak_app.update(cx, |app, cx| {
                    if app.timeline_show_scroll_to_bottom != show {
                        app.timeline_show_scroll_to_bottom = show;
                        cx.notify();
                    }
                });
            });
        }

        let state = Self {
            input,
            history: ComposerHistoryState::default(),
            slash_selection: ListSelection::new(),
            pending_images: Vec::new(),
            pending_vault_refs: Vec::new(),
            pending_context_refs: Vec::new(),
            at_mentions_cache: std::cell::RefCell::new(None),
            timeline_list_state,
            timeline_list_sync: std::cell::RefCell::new(TimelineListSync::default()),
            timeline_text_views,
        };
        (state, sub_input)
    }

    pub fn clear_pending_attachments(&mut self) {
        self.pending_images.clear();
        self.pending_vault_refs.clear();
        self.pending_context_refs.clear();
    }
}

/// Exclusive right-side split slot used to enforce the 2-column workspace invariant
/// (main stage + at most ONE right-side pane/drawer at a time).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RightSplitSlot {
    BotDock,
    TodoDrawer,
    Inspector,
    TerminalRightDock,
    CodeAiSplit,
    CodeBuildPanel,
    TerminalAiSplit,
    WikiAiSplit,
}

pub struct AioApp {
    pub service: Arc<WorkbenchService>,
    pub domain: DomainTab,
    pub code: Entity<CodeWorkbenchView>,
    pub sql: Entity<SqlWorkbenchView>,
    pub vault: Entity<VaultView>,
    pub hosts: Entity<HostsView>,
    pub terminal: Entity<TerminalView>,
    pub(crate) terminal_external_resizing: Arc<std::sync::atomic::AtomicBool>,
    pub terminal_prefs: aio_terminal::TerminalSettings,
    pub theme_mode: aio_workbench::UiThemeMode,
    pub ui_font_size: Option<u8>,
    pub last_applied_rem_size: Option<u8>,
    pub settings_section: SettingsSection,
    pub dock_open: bool,
    pub dock_maximized: bool,
    pub dock_side: TerminalDockSide,
    pub dock_height: f32,
    pub dock_width: f32,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
    pub expanded_projects: HashSet<String>,

    pub(crate) main_slot: ConversationSlotState,
    pub(crate) bot_slot: ConversationSlotState,
    pub(crate) session_drafts: SessionDraftStore,
    pub(crate) staged_new_session_code_refs: Vec<CodeSnippetRef>,
    pub(crate) staged_new_session_context_refs: Vec<PendingContextRef>,
    pub project_browser: Entity<crate::views::dir_browser_view::DirBrowserView>,
    pub project_name_input: Entity<InputState>,
    pub session_title_input: Entity<InputState>,
    pub worktree_branch_input: Entity<InputState>,
    pub worktree_base_ref_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    pub sidebar_filter_input: Entity<InputState>,
    pub shortcuts_search_input: Entity<InputState>,
    pub shortcuts_category: ShortcutCategory,
    pub rename_input: Entity<InputState>,
    pub feedback_input: Entity<InputState>,
    pub iteration_feedback_input: Entity<InputState>,
    pub iteration_next_round_input: Entity<InputState>,
    pub collapsed_iteration_parents: HashSet<String>,
    pub new_session_role_id: Option<String>,
    pub new_session_iter_template: Option<String>,
    pub bot_dock_open: bool,
    pub todo_drawer: crate::views::todo_drawer::TodoDrawerState,
    pub(crate) timeline_select_session_id: Option<String>,
    pub(crate) timeline_selected_indices: std::collections::BTreeSet<usize>,
    pub bot_session_id: Option<String>,
    pub attach_target_slot: crate::views::agent_stage::TimelineSlot,
    pub bot_dock_seen_timeline_len: usize,
    pub command_busy: HashSet<String>,
    pub side_parents: HashMap<String, String>,
    _subscriptions: Vec<Subscription>,

    pub sidebars: Sidebars,
    pub right_panes: RightPanes,
    pub show_archived_sessions: bool,
    pub sidebar_context_menu: Option<crate::views::sidebar::SidebarContextMenu>,
    pub machine_popover: crate::views::machine_popover::MachineLoadPopoverState,
    pub palette: crate::views::modals::PaletteState,
    pub usage_activity_cache: crate::views::modals::UsageActivityCache,
    pub active_modal: Option<ActiveModal>,
    pub modal_error: Option<ModalError>,
    pub wsl_distros: Vec<String>,
    pub new_session_workdir: NewSessionWorkdir,
    /// Cached async `project_repo_kind` for the currently open New Session modal (avoids sync `read_dir` per frame).
    pub new_session_repo_kind: Option<(String, aio_platform::worktree::RepoKind)>,
    pub worktree_fetch_remote: bool,
    pub worktree_base_refs: Vec<String>,
    pub worktree_base_refs_loading: bool,
    pub worktree_base_collapsed_groups: HashSet<String>,
    pub worktree_base_ref_width: std::rc::Rc<std::cell::Cell<f32>>,
    pub worktree_busy_repo: Option<String>,
    pub multi_wt_status_cache: Option<(String, Option<aio_platform::worktree::MultiWorktreeStatus>)>,
    multi_wt_status_seq: u64,
    pub selected_worktree_repos: HashSet<String>,
    pub delete_worktree_on_remove: bool,
    pub delete_native_on_remove: bool,
    pub native_sessions: Vec<NativeSessionSummary>,
    pub native_loading: bool,
    pub session_agent: AgentKind,
    native_query: u64,
    pub editor: crate::views::settings::AgentEditor,
    pub extensions: crate::views::settings::ExtensionsEditorState,
    pub onboarding: crate::views::onboarding::OnboardingState,
    pub onboarding_completed: bool,
    pub busy_submit_delivery: aio_workbench::PromptDelivery,
    pub creating_session: bool,

    pub pending_code_refs: Vec<CodeSnippetRef>,
    pub vault_picker_ctx: VaultPickerContext,
    pub code_agent_split_open: bool,
    pub code_split_awaiting_session: bool,
    pub terminal_ai_open: bool,
    pub wiki_ai_open: bool,
    pub wiki_session_id: Option<String>,
    pub wiki_composer_mode: Option<WikiAiTaskKind>,
    pub wiki_bg_clustering_pending: bool,
    wiki_root_pref: Option<String>,
    pub agent_last_project_id: Option<String>,
    pub agent_last_session_id: Option<String>,
    pub image_browse_dir: String,
    pub image_browse_entries: Vec<(String, String, bool)>,
    pub image_browse_drives: Vec<String>,
    image_browse_seq: u64,
    pub cached_mono_fonts: Vec<(String, String)>,
    pub at_file_cache: Option<(String, Vec<String>)>,
    at_file_cache_inflight_cwd: Option<String>,
    at_file_cache_seq: u64,
    at_mentions_revision: u64,

    pub expanded_thoughts: HashSet<String>,
    pub expanded_tools: HashSet<String>,
    pub expanded_tool_groups: HashSet<String>,
    /// Draft selections for multi-question interactive choice prompts (`"{session_id}:{idx}"` -> option number per question).
    pub pending_choice_selections: HashMap<String, Vec<Option<usize>>>,
    pub timeline_show_scroll_to_bottom: bool,
    /// Memoizes existence checks for inline image paths referenced inside Markdown replies
    /// so `render()` does not repeat `stat` syscalls on every paint frame.
    pub inline_image_exists: std::cell::RefCell<HashMap<String, Option<bool>>>,
    /// Memoizes parsed shell blocks and inline image paths per `(message_id, text_len)`
    /// so streaming `MessageDelta` updates avoid re-scanning historical replies.
    pub assistant_reply_cache:
        std::cell::RefCell<HashMap<ReplyCacheKey, std::rc::Rc<CachedReplyMeta>>>,
    pub preview_markdown_cache: crate::views::markdown::MarkdownTextViewCache,

    pub inspector_open: bool,
    pub inspector_seam_hovered: bool,
    pub resizing: Option<ResizeTarget>,
    pub inspector_tab: InspectorTab,
    pub preview: Option<PreviewContent>,
    pub inspector_ppt_viewer: Option<Entity<crate::views::ppt_viewer::PptViewerView>>,
    pub ppt_preview_viewer: Option<Entity<crate::views::ppt_viewer::PptViewerView>>,
    pub mermaid_preview_viewer: Option<Entity<crate::views::mermaid::MermaidModalView>>,
    #[cfg(target_os = "windows")]
    win_external_drag_in_flight: std::rc::Rc<std::cell::Cell<bool>>,
    pub preview_raw: bool,
    pub preview_soft_wrap: bool,
    pub preview_editor: Entity<EditorState>,
    pub preview_highlight_lines: Arc<std::sync::RwLock<Option<(u32, u32)>>>,
    _preview_line_decorations: LineDecorationCollection,
    pub preview_target_range: Option<(u32, u32)>,
    pub preview_load_seq: u64,
    pub changed_files: Vec<ChangedFile>,
    pub banner_message: Option<String>,
    pub toast_message: Option<String>,
    pub copied_key: Option<String>,
}

impl AioApp {
    pub fn new(
        service: Arc<WorkbenchService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let projects = service.list_projects();
        let prefs = service.load_ui_prefs();
        let sidebars = Sidebars::from_prefs(&prefs);
        let terminal_external_resizing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let terminal = cx.new(|cx| {
            let mut view = TerminalView::new(prefs.terminal.clone(), service.clone(), window, cx);
            view.dock_side = prefs.terminal_dock_side;
            view.external_resizing = Arc::clone(&terminal_external_resizing);
            view
        });
        let hosts = cx.new(|cx| HostsView::new(service.clone(), window, cx));
        let code_db = service.database().clone();
        let code_rt = service.runtime().clone();
        let code = cx.new(|cx| CodeWorkbenchView::new(code_db, code_rt, window, cx));
        let observe_code = cx.observe(&code, |this, _, cx| {
            if this.domain == DomainTab::Code {
                cx.notify();
            }
        });
        let sub_code_events = cx.subscribe_in(
            &code,
            window,
            |this, _, ev: &CodeWorkbenchEvent, window, cx| match ev {
                CodeWorkbenchEvent::ToggleSidebar => {
                    this.toggle_sidebar(cx);
                }
                CodeWorkbenchEvent::EnsureSidebarOpen => {
                    if !this.sidebars.code_open {
                        this.sidebars.code_open = true;
                        this.save_ui_prefs();
                        cx.notify();
                    }
                }
                CodeWorkbenchEvent::ToggleAgentSplit => {
                    this.toggle_code_agent_split(window, cx);
                }
                CodeWorkbenchEvent::CloseAgentSplit => {
                    this.close_other_right_splits(RightSplitSlot::CodeBuildPanel, cx);
                    cx.notify();
                }
                CodeWorkbenchEvent::QuoteCodeToSession {
                    snippet,
                    session_id,
                } => {
                    this.quote_code_to_session(snippet.clone(), session_id.clone(), window, cx);
                }
                CodeWorkbenchEvent::QuoteCodeToNewSession(snippet) => {
                    this.quote_code_to_new_session(snippet.clone(), window, cx);
                }
                CodeWorkbenchEvent::QuoteCodePromptSession(snippet) => {
                    this.quote_code_prompt_session(snippet.clone(), window, cx);
                }
                CodeWorkbenchEvent::OpenPptFullscreen(host_path) => {
                    if let Some(snapshot) = this.code.read(cx).ppt_viewer_snapshot(host_path, cx) {
                        this.open_ppt_fullscreen_from_snapshot(snapshot, cx);
                    }
                }
            },
        );
        let preview_factory = code.read(cx).preview_highlighter_factory();
        let vault_highlighter_factory = preview_factory.clone();
        let preview_highlight_lines: Arc<std::sync::RwLock<Option<(u32, u32)>>> =
            Arc::new(std::sync::RwLock::new(None));
        let preview_editor = cx.new(|cx| {
            let mut st = EditorState::new(window, cx)
                .line_number(true)
                .folding(true)
                .searchable(true)
                .soft_wrap(true)
                .indent_guides(true);
            st.set_highlighter_factory(preview_factory, cx);
            st.set_readonly(true, cx);
            st
        });
        let preview_line_decorations = preview_editor.update(cx, |st, cx| {
            st.create_line_decorations_collection(
                std::rc::Rc::new(PreviewHighlightProvider {
                    range: Arc::clone(&preview_highlight_lines),
                }),
                cx,
            )
        });
        let sql_db = service.database().clone();
        let sql_rt = service.runtime().clone();
        let sql_svc = service.clone();
        let sql = cx.new(|cx| SqlWorkbenchView::new(sql_db, sql_svc, sql_rt, window, cx));
        let observe_sql = cx.observe(&sql, |this, _, cx| {
            if this.domain == DomainTab::Sql {
                cx.notify();
            }
        });
        let vault = cx.new(|cx| {
            VaultView::new(service.clone(), vault_highlighter_factory, window, cx)
        });
        let observe_vault = cx.observe(&vault, |this, _, cx| {
            if this.domain == DomainTab::Vault
                || matches!(this.active_modal, Some(ActiveModal::VaultPicker))
            {
                cx.notify();
            }
        });
        let sub_vault = cx.subscribe_in(
            &vault,
            window,
            |this, _, ev: &VaultEvent, window, cx| match ev {
                VaultEvent::FillSecretToTerminal {
                    entry_id,
                    submit_enter,
                } => {
                    this.fill_vault_secret_to_terminal(entry_id, *submit_enter, window, cx);
                }
                VaultEvent::AttachEntryToAgent { entry } => {
                    this.attach_vault_entry_to_agent((**entry).clone(), window, cx);
                }
                VaultEvent::OpenSecretsModal { ref_name } => {
                    this.open_secrets_modal(ref_name.as_deref(), window, cx);
                }
                VaultEvent::CloseSecretsModal => {
                    this.close_modal(cx);
                }
                VaultEvent::TriggerWikiIngest { raw_paths } => {
                    this.trigger_wiki_ingest(raw_paths.clone(), window, cx);
                }
                VaultEvent::ToggleWikiAiPanel => {
                    this.set_wiki_ai_open(!this.wiki_ai_open, cx);
                }
                VaultEvent::WikiRootChanged => {
                    this.handle_wiki_root_changed(cx);
                }
                VaultEvent::Toast(msg) => {
                    this.show_toast(msg.clone(), cx);
                }
            },
        );
        let observe_hosts = cx.observe(&hosts, |this, _, cx| {
            if this.domain == DomainTab::Ssh {
                cx.notify();
            }
        });
        let sub_hosts =
            cx.subscribe_in(&hosts, window, |this, _, request: &Connect, window, cx| {
                this.connect_host(request, window, cx);
            });
        let sub_credentials = cx.subscribe(&hosts, |this, _, change: &CredentialsChanged, cx| {
            this.at_mentions_revision = this.at_mentions_revision.wrapping_add(1);
            this.terminal.update(cx, |view, _| {
                view.refresh_ssh_credentials(&change.0);
                view.refresh_hosts();
            });
        });
        let sub_terminal = cx.subscribe_in(
            &terminal,
            window,
            |this, _, event: &TerminalEvent, window, cx| {
                this.handle_terminal_event(event, window, cx);
            },
        );
        let right_panes = RightPanes::from_prefs(&prefs);
        let expanded_projects: HashSet<String> = projects.iter().map(|p| p.id.clone()).collect();
        let selected_project_id = prefs
            .selected_project_id
            .filter(|pid| projects.iter().any(|p| &p.id == pid))
            .or_else(|| projects.first().map(|p| p.id.clone()));
        let selected_session_id = prefs
            .selected_session_id
            .filter(|sid| {
                service
                    .session_snapshot(sid)
                    .is_some_and(|s| !s.record.archived)
            })
            .or_else(|| {
                selected_project_id
                    .as_deref()
                    .and_then(|pid| {
                        service
                            .list_sessions(Some(pid))
                            .into_iter()
                            .find(|s| !s.archived)
                    })
                    .map(|s| s.id)
            });

        let (main_slot, sub_composer) = ConversationSlotState::new(
            crate::views::agent_stage::TimelineSlot::Main,
            "输入任务、/ 命令或 @ 引用主机/数据库/凭据/文件，Enter 发送 · Shift+Enter 换行",
            7,
            true,
            window,
            cx,
        );
        let (bot_slot, sub_bot_dock_input) = ConversationSlotState::new(
            crate::views::agent_stage::TimelineSlot::Bot,
            "向 Bot 提问、记待办、查知识库或跨项目派活… (Enter 发送 · Shift+Enter 换行)",
            6,
            false,
            window,
            cx,
        );
        let project_browser = cx.new(|cx| {
            crate::views::dir_browser_view::DirBrowserView::new(
                crate::views::dir_browser_view::DirBrowserConfig {
                    id_prefix: "add-project-browser",
                    path_label: "项目目录",
                    path_required: true,
                    path_placeholder: "/home/user/repo",
                    list_height: 268.0,
                },
                service.runtime().clone(),
                window,
                cx,
            )
        });
        let project_name_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("例如 all-in-one")
        });
        let session_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("自动生成")
        });
        let worktree_branch_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("feat/auth-refactor")
        });
        let worktree_base_ref_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索或输入自定义分支 / Tag...")
        });
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("搜索操作、页面、会话、主机、数据或知识库… (支持 > @ # / 前缀)")
        });
        let sidebar_filter_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("筛选工作区或会话...")
        });
        let shortcuts_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索快捷键名称、说明或按键...")
        });
        let todo_drawer = crate::views::todo_drawer::TodoDrawerState::new(window, cx);
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入新名称"));

        let sub_project_browser = cx.subscribe_in(
            &project_browser,
            window,
            |this, _state, event: &crate::views::dir_browser_view::DirBrowserEvent, window, cx| {
                match event {
                    crate::views::dir_browser_view::DirBrowserEvent::Changed => {
                        this.modal_error = None;
                        cx.notify();
                    }
                    crate::views::dir_browser_view::DirBrowserEvent::Submit => {
                        this.confirm_add_project(window, cx);
                    }
                    crate::views::dir_browser_view::DirBrowserEvent::Toast(msg) => {
                        this.show_toast(msg.clone(), cx);
                    }
                }
            },
        );
        let sub_project_name = cx.subscribe_in(
            &project_name_input,
            window,
            |this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.modal_error = None;
                    cx.notify();
                }
            },
        );
        let sub_worktree_base_ref = cx.subscribe_in(
            &worktree_base_ref_input,
            window,
            |_this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );
        let sub_search = cx.subscribe_in(
            &search_input,
            window,
            |this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.palette.on_query_changed();
                    cx.notify();
                }
            },
        );
        let sub_sidebar_filter = cx.subscribe_in(
            &sidebar_filter_input,
            window,
            |_this, _state, event: &InputEvent, _window, cx| {
                if matches!(
                    event,
                    InputEvent::Change | InputEvent::Focus | InputEvent::Blur
                ) {
                    cx.notify();
                }
            },
        );
        let sub_shortcuts_search = cx.subscribe_in(
            &shortcuts_search_input,
            window,
            |_this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        );

        let sub_rename = cx.subscribe_in(
            &rename_input,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.modal_error = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_active_rename(window, cx);
                }
                _ => {}
            },
        );
        let weak_keys = cx.entity().downgrade();
        let sub_keys = cx.intercept_keystrokes(move |ev, window, cx| {
            let Some(app) = weak_keys.upgrade() else {
                return;
            };
            let handled = app.update(cx, |this, cx| {
                this.handle_composer_keystroke(&ev.keystroke, window, cx)
            });
            if handled {
                window.prevent_default();
                cx.stop_propagation();
            }
        });

        // Discover WSL distros asynchronously for the Add Workspace modal. On the user's
        // very first visit (`!onboarding_completed && projects.is_empty()`), show the
        // onboarding view immediately on frame 1 and probe all environments so we either
        // confirm already-installed Agents (ready for "下一步，进入工作台") or guide installation.
        let show_first_run_onboarding = aio_workbench::should_auto_show_onboarding(
            prefs.onboarding_completed,
            !projects.is_empty(),
        );
        let svc_wsl = Arc::clone(&service);
        cx.spawn(async move |this, cx| {
            let rt = svc_wsl.runtime().clone();
            let distros = rt
                .spawn(async move { ExecutionEnv::discover_wsl_distros().await })
                .await
                .unwrap_or_default();
            if !distros.is_empty() {
                let distros_ui = distros.clone();
                let _ = this.update(cx, |app, cx| {
                    app.wsl_distros = distros_ui;
                    app.project_browser.update(cx, |b, cx| {
                        b.set_wsl_distros(app.wsl_distros.clone(), cx);
                    });
                    app.terminal.update(cx, |view, cx| {
                        view.profiles.extend(
                            app.wsl_distros
                                .iter()
                                .cloned()
                                .map(aio_terminal::Shell::Wsl),
                        );
                        cx.notify();
                    });
                    cx.notify();
                });
            }

            if show_first_run_onboarding {
                let mut envs_to_probe = vec![ExecutionEnv::Local];
                for distro in &distros {
                    envs_to_probe.push(ExecutionEnv::Wsl {
                        distro: distro.clone(),
                    });
                }
                let mut handles = Vec::new();
                for env in envs_to_probe {
                    for kind in AgentKind::ALL {
                        let e = env.clone();
                        handles.push(rt.spawn(async move {
                            let probe = aio_workbench::quick_probe_agent(kind, &e).await;
                            (e, probe)
                        }));
                    }
                }
                let mut results = Vec::with_capacity(handles.len());
                for handle in handles {
                    if let Ok(item) = handle.await {
                        results.push(item);
                    }
                }
                let _ = this.update(cx, |app, cx| {
                    if !app.onboarding.visible {
                        return;
                    }
                    // Prefer Local; if Local has no CLI installed but a WSL distro does, switch
                    // onboarding to that distro so the detected Agent is shown immediately.
                    let local_has_any = results
                        .iter()
                        .any(|(env, probe)| *env == ExecutionEnv::Local && probe.installed);
                    let target_env = if local_has_any {
                        ExecutionEnv::Local
                    } else {
                        results
                            .iter()
                            .find(|(_, probe)| probe.installed)
                            .map(|(env, _)| env.clone())
                            .unwrap_or(ExecutionEnv::Local)
                    };
                    app.onboarding.probing = false;
                    app.onboarding.env = target_env.clone();
                    let mut needs_auth_check = Vec::new();
                    for (env, probe) in results {
                        if env == target_env {
                            let kind = probe.kind;
                            let installed = probe.installed;
                            app.onboarding.apply_quick_probe(&env, probe);
                            if installed {
                                let cached_signed_in = app
                                    .service
                                    .agent_report_for_env(kind, &env)
                                    .health
                                    .signed_in;
                                app.onboarding.card_mut(kind).signed_in = cached_signed_in;
                                if cached_signed_in.is_none() {
                                    needs_auth_check.push(kind);
                                }
                            }
                        }
                    }
                    for kind in needs_auth_check {
                        app.check_onboarding_agent_auth(kind, target_env.clone(), true, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();

        let mut rx = service.subscribe();
        cx.spawn_in(window, async move |this, cx| {
            let apply_ev = |ev: WorkbenchEvent,
                            projects_changed: &mut bool,
                            vault_changed: &mut bool,
                            sessions_changed: &mut bool,
                            todos_changed: &mut bool,
                            cli_health_updated: &mut bool,
                            daily_usage_updated: &mut bool,
                            remote_status_changed: &mut bool,
                            updated_sessions: &mut HashSet<String>,
                            auto_switched: &mut Vec<(String, AgentKind, usize, bool)>,
                            wiki_raw_captured: &mut Vec<(
                                String,
                                Option<String>,
                                Option<String>,
                            )>,
                            mcp_trust_requests: &mut Vec<(String, String, Vec<String>)>| {
                match ev {
                    WorkbenchEvent::ProjectsChanged => {
                        *projects_changed = true;
                    }
                    WorkbenchEvent::SessionUpdated { session_id } => {
                        updated_sessions.insert(session_id);
                    }
                    WorkbenchEvent::SessionsChanged => {
                        *sessions_changed = true;
                    }
                    WorkbenchEvent::AgentAutoSwitched {
                        session_id,
                        to,
                        inherited_turns,
                        fallback,
                    } => {
                        *sessions_changed = true;
                        updated_sessions.insert(session_id.clone());
                        auto_switched.push((session_id, to, inherited_turns, fallback));
                    }
                    WorkbenchEvent::CliHealthUpdated => {
                        *cli_health_updated = true;
                    }
                    WorkbenchEvent::DailyUsageUpdated => {
                        *daily_usage_updated = true;
                    }
                    WorkbenchEvent::VaultChanged => {
                        *vault_changed = true;
                    }
                    WorkbenchEvent::WikiRawCaptured {
                        rel_path,
                        source_project_id,
                        source_session_id,
                    } => {
                        *vault_changed = true;
                        wiki_raw_captured.push((rel_path, source_project_id, source_session_id));
                    }
                    WorkbenchEvent::TodosChanged => {
                        *todos_changed = true;
                    }
                    WorkbenchEvent::RemoteStatusChanged => {
                        *remote_status_changed = true;
                    }
                    WorkbenchEvent::ProjectMcpTrustRequired {
                        project_id,
                        project_name,
                        server_names,
                    } => {
                        mcp_trust_requests.push((project_id, project_name, server_names));
                    }
                }
            };

            // Tracks last-notified `(status, pending_permissions_len, first_perm_id)` for
            // background sessions plus Bot unread count so streaming token deltas on non-visible
            // sessions don't trigger 50 FPS full-window repaints while status/permission/unread
            // transitions repaint immediately.
            let mut last_bg_session_state: HashMap<
                String,
                (SessionStatus, usize, Option<aio_agent::RpcId>),
            > = HashMap::new();
            let mut last_bot_unread: usize = 0;

            loop {
                let mut projects_changed = false;
                let mut vault_changed = false;
                let mut sessions_changed = false;
                let mut todos_changed = false;
                let mut cli_health_updated = false;
                let mut daily_usage_updated = false;
                let mut remote_status_changed = false;
                let mut updated_sessions: HashSet<String> = HashSet::new();
                let mut auto_switched: Vec<(String, AgentKind, usize, bool)> = Vec::new();
                let mut wiki_raw_captured: Vec<(String, Option<String>, Option<String>)> =
                    Vec::new();
                let mut mcp_trust_requests: Vec<(String, String, Vec<String>)> = Vec::new();
                let mut closed = false;

                // Block with zero CPU wakeups when idle until at least one workbench event arrives.
                match rx.recv().await {
                    Ok(ev) => apply_ev(
                        ev,
                        &mut projects_changed,
                        &mut vault_changed,
                        &mut sessions_changed,
                        &mut todos_changed,
                        &mut cli_health_updated,
                        &mut daily_usage_updated,
                        &mut remote_status_changed,
                        &mut updated_sessions,
                        &mut auto_switched,
                        &mut wiki_raw_captured,
                        &mut mcp_trust_requests,
                    ),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        sessions_changed = true;
                        daily_usage_updated = true;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
                // Drain any already-queued events immediately so single actions have 0ms latency.
                loop {
                    match rx.try_recv() {
                        Ok(ev) => apply_ev(
                            ev,
                            &mut projects_changed,
                            &mut vault_changed,
                            &mut sessions_changed,
                            &mut todos_changed,
                            &mut cli_health_updated,
                            &mut daily_usage_updated,
                            &mut remote_status_changed,
                            &mut updated_sessions,
                            &mut auto_switched,
                            &mut wiki_raw_captured,
                            &mut mcp_trust_requests,
                        ),
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                            sessions_changed = true;
                            daily_usage_updated = true;
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                            closed = true;
                            break;
                        }
                    }
                }
                let _ = this.update_in(cx, |app, window, cx| {
                    if vault_changed || sessions_changed || todos_changed {
                        app.at_mentions_revision = app.at_mentions_revision.wrapping_add(1);
                    }
                    let palette_open = matches!(app.active_modal, Some(ActiveModal::CommandPalette));
                    let usage_open = matches!(app.active_modal, Some(ActiveModal::Usage { .. }));
                    if palette_open
                        && (sessions_changed || vault_changed || !updated_sessions.is_empty())
                    {
                        app.palette.invalidate();
                    }
                    if usage_open && (sessions_changed || daily_usage_updated) {
                        app.usage_activity_cache.invalidate();
                    }
                    if vault_changed {
                        app.vault.update(cx, |v, cx| v.reload(cx));
                    }
                    for (rel_path, src_pid, src_sid) in wiki_raw_captured {
                        app.dispatch_wiki_auto_cluster_from_raw(rel_path, src_pid, src_sid, cx);
                    }
                    if app.active_modal.is_none()
                        && let Some((project_id, project_name, server_names)) =
                            mcp_trust_requests.into_iter().last()
                        && !app.service.is_project_mcp_trusted(&project_id)
                    {
                        app.active_modal = Some(ActiveModal::ConfirmProjectMcpTrust {
                            project_id,
                            project_name,
                            server_names,
                        });
                        cx.notify();
                    }
                    let had_auto_switch = !auto_switched.is_empty();
                    for (sid, to, inherited, fallback) in auto_switched {
                        app.connect_session(sid.clone(), cx);
                        if app.selected_session_id.as_deref() == Some(sid.as_str()) {
                            app.refresh_current_agent(false);
                            let msg = if fallback {
                                format!(
                                    "交接摘要未完成，已自动降级切换至 {}（继承 {inherited} 轮）",
                                    to.name()
                                )
                            } else {
                                format!(
                                    "交接摘要已完成，已自动切换至 {}（继承 {inherited} 轮）",
                                    to.name()
                                )
                            };
                            app.show_toast(msg, cx);
                        }
                    }
                    let active_updated = app
                        .selected_session_id
                        .as_deref()
                        .is_some_and(|sid| updated_sessions.contains(sid));
                    let bot_visible_updated = app.bot_dock_open
                        && app
                            .bot_session_id
                            .as_deref()
                            .is_some_and(|sid| updated_sessions.contains(sid));
                    let wiki_visible_updated = app.domain == DomainTab::Vault
                        && app.wiki_ai_open
                        && app
                            .wiki_session_id
                            .as_deref()
                            .is_some_and(|sid| updated_sessions.contains(sid));
                    let wiki_settled = updated_sessions.iter().any(|sid| {
                        app.service.session_record(sid).is_some_and(|r| {
                            r.project_id == WIKI_PROJECT_ID && r.status == SessionStatus::Idle
                        })
                    });
                    if wiki_settled {
                        app.vault.update(cx, |v, cx| v.reload_wiki(cx));
                        if app.wiki_bg_clustering_pending {
                            app.wiki_bg_clustering_pending = false;
                            app.show_toast("知识库自动聚类已完成，可前往「知识库」查看", cx);
                        }
                    }
                    if active_updated {
                        // Only refresh `git status` and sync open Code buffers when the turn
                        // settles to Idle, never on every streaming token chunk.
                        if app
                            .selected_session_id
                            .as_deref()
                            .and_then(|sid| app.service.session_status(sid))
                            == Some(SessionStatus::Idle)
                        {
                            // Clear negative image-exists entries when a turn settles so files
                            // written during the turn are discovered without stale misses.
                            app.inline_image_exists
                                .borrow_mut()
                                .retain(|_, v| !matches!(v, Some(false)));
                            app.refresh_changed_files(cx);
                            app.code.update(cx, |view, cx| {
                                view.sync_open_buffers_from_disk(window, cx);
                                view.sync_project_index_changes();
                            });
                        }
                    }
                    if app.bot_dock_open {
                        app.sync_bot_dock_seen();
                    }
                    let mut bot_discovered = false;
                    if app.bot_session_id.is_none()
                        && let Some(rec) = app
                            .service
                            .list_sessions(Some(BOT_PROJECT_ID))
                            .into_iter()
                            .find(|s| !s.archived)
                    {
                        app.bot_session_id = Some(rec.id);
                        bot_discovered = true;
                    }

                    // For non-visible background sessions, repaint when status, pending permission
                    // count/head ID, Bot unread badge count, or previewed session changes.
                    let mut bg_status_changed = false;
                    for sid in &updated_sessions {
                        let summary = app.service.with_session(sid, |s| {
                            (
                                s.record.status,
                                s.pending_permissions.len(),
                                s.pending_permissions.first().map(|p| p.request_id.clone()),
                            )
                        });
                        match summary {
                            Some(state) => {
                                if last_bg_session_state.insert(sid.clone(), state.clone())
                                    != Some(state)
                                {
                                    bg_status_changed = true;
                                }
                            }
                            None => {
                                if last_bg_session_state.remove(sid).is_some() {
                                    bg_status_changed = true;
                                }
                            }
                        }
                    }
                    if sessions_changed && last_bg_session_state.len() > 256 {
                        last_bg_session_state.clear();
                    }

                    let cur_bot_unread = app.bot_dock_unread_count();
                    let bot_unread_changed = cur_bot_unread != last_bot_unread;
                    last_bot_unread = cur_bot_unread;

                    let preview_session_updated = matches!(
                        &app.active_modal,
                        Some(ActiveModal::ContextRefPreview(kind))
                            if matches!(
                                kind.as_ref(),
                                ContextRefPreviewKind::Session(s)
                                    if updated_sessions.contains(&s.id)
                            )
                    );

                    let needs_notify = projects_changed
                        || sessions_changed
                        || vault_changed
                        || todos_changed
                        || cli_health_updated
                        || (usage_open && daily_usage_updated)
                        || remote_status_changed
                        || had_auto_switch
                        || active_updated
                        || bot_visible_updated
                        || bot_unread_changed
                        || wiki_visible_updated
                        || wiki_settled
                        || bot_discovered
                        || bg_status_changed
                        || preview_session_updated
                        || (palette_open && !updated_sessions.is_empty());
                    if needs_notify {
                        cx.notify();
                    }
                });
                if closed {
                    break;
                }
                // Pace rapid streaming bursts to <=50 FPS; once quiet, the next `rx.recv().await`
                // sleeps indefinitely with zero background wakeups.
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
            }
        })
        .detach();

        let saved_wiki_ai_open = prefs.wiki_ai_open.unwrap_or(true);
        let saved_wiki_root_pref = prefs.wiki_root.clone();
        let initial_wiki_session_id = service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived)
            .map(|s| s.id);
        let initial_bot_session_id = service
            .list_sessions(Some(BOT_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived)
            .map(|s| s.id);
        let initial_bot_seen_len = initial_bot_session_id
            .as_deref()
            .and_then(|sid| service.session_snapshot(sid))
            .map(|s| s.timeline.len())
            .unwrap_or(0);
        let initial_agent_project_id = selected_project_id.clone();
        let initial_agent_session_id = selected_session_id.clone();
        let session_agent = service.agent_settings().default;
        let mut initial_onboarding = crate::views::onboarding::OnboardingState::default();
        if show_first_run_onboarding {
            initial_onboarding.visible = true;
            initial_onboarding.probing = true;
        }
        let role_highlighter_factory = code.read(cx).preview_highlighter_factory();
        let mut app = Self {
            editor: crate::views::settings::AgentEditor::new(session_agent, window, cx),
            extensions: crate::views::settings::ExtensionsEditorState::new(
                role_highlighter_factory,
                window,
                cx,
            ),
            onboarding: initial_onboarding,
            onboarding_completed: prefs.onboarding_completed,
            busy_submit_delivery: prefs.busy_submit_delivery,
            session_agent,
            creating_session: false,
            native_query: 0,
            service,
            domain: DomainTab::Agent,
            code,
            sql,
            vault,
            terminal,
            terminal_external_resizing,
            hosts,
            terminal_prefs: prefs.terminal,
            theme_mode: prefs.theme_mode,
            ui_font_size: prefs.ui_font_size,
            last_applied_rem_size: None,
            settings_section: SettingsSection::Agent,
            dock_open: false,
            dock_maximized: false,
            dock_side: prefs.terminal_dock_side,
            dock_height: prefs.terminal_dock_height.unwrap_or(278.).max(162.),
            dock_width: prefs
                .terminal_dock_width
                .unwrap_or(RightPaneSize::Preview.default_width())
                .max(280.),
            selected_project_id,
            selected_session_id: selected_session_id.clone(),
            expanded_projects,
            main_slot,
            bot_slot,
            session_drafts: SessionDraftStore::new(selected_session_id),
            staged_new_session_code_refs: Vec::new(),
            staged_new_session_context_refs: Vec::new(),
            project_browser,
            project_name_input,
            session_title_input,
            worktree_branch_input,
            worktree_base_ref_input,
            search_input,
            sidebar_filter_input,
            shortcuts_search_input,
            shortcuts_category: ShortcutCategory::All,
            rename_input,
            feedback_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("描述你遇到的问题或建议")),
            iteration_feedback_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("可选：填写审阅意见 / 打回修改要求…")
            }),
            iteration_next_round_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("可选：输入下一轮迭代的新目标或试用反馈…")
            }),
            collapsed_iteration_parents: HashSet::new(),
            new_session_role_id: None,
            new_session_iter_template: None,
            bot_dock_open: false,
            todo_drawer,
            timeline_select_session_id: None,
            timeline_selected_indices: std::collections::BTreeSet::new(),
            bot_session_id: initial_bot_session_id,
            attach_target_slot: crate::views::agent_stage::TimelineSlot::Main,
            bot_dock_seen_timeline_len: initial_bot_seen_len,
            command_busy: HashSet::new(),
            side_parents: prefs.side_parents,
            _subscriptions: vec![
                observe_code,
                sub_code_events,
                observe_sql,
                observe_vault,
                sub_vault,
                observe_hosts,
                sub_hosts,
                sub_credentials,
                sub_terminal,
                sub_composer,
                sub_project_browser,
                sub_project_name,
                sub_worktree_base_ref,
                sub_search,
                sub_sidebar_filter,
                sub_shortcuts_search,
                sub_rename,
                sub_bot_dock_input,
                sub_keys,
            ],
            sidebars,
            right_panes,
            show_archived_sessions: false,
            sidebar_context_menu: None,
            machine_popover: crate::views::machine_popover::MachineLoadPopoverState::default(),
            palette: crate::views::modals::PaletteState::default(),
            usage_activity_cache: crate::views::modals::UsageActivityCache::default(),
            active_modal: None,
            modal_error: None,
            wsl_distros: Vec::new(),
            new_session_workdir: NewSessionWorkdir::ProjectRoot,
            new_session_repo_kind: None,
            worktree_fetch_remote: false,
            worktree_base_refs: Vec::new(),
            worktree_base_refs_loading: false,
            worktree_base_collapsed_groups: HashSet::new(),
            worktree_base_ref_width: std::rc::Rc::new(std::cell::Cell::new(0.0_f32)),
            worktree_busy_repo: None,
            multi_wt_status_cache: None,
            multi_wt_status_seq: 0,
            selected_worktree_repos: HashSet::new(),
            delete_worktree_on_remove: false,
            delete_native_on_remove: true,
            native_sessions: Vec::new(),
            native_loading: false,
            pending_code_refs: Vec::new(),
            vault_picker_ctx: VaultPickerContext::General,
            code_agent_split_open: false,
            code_split_awaiting_session: false,
            terminal_ai_open: false,
            wiki_ai_open: saved_wiki_ai_open,
            wiki_session_id: initial_wiki_session_id,
            wiki_composer_mode: None,
            wiki_bg_clustering_pending: false,
            wiki_root_pref: saved_wiki_root_pref,
            agent_last_project_id: initial_agent_project_id,
            agent_last_session_id: initial_agent_session_id,
            image_browse_dir: dirs::home_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".to_string()),
            image_browse_entries: Vec::new(),
            image_browse_drives: Vec::new(),
            image_browse_seq: 0,
            cached_mono_fonts: crate::views::terminal::collect_mono_fonts(cx),
            at_file_cache: None,
            at_file_cache_inflight_cwd: None,
            at_file_cache_seq: 0,
            at_mentions_revision: 0,
            expanded_thoughts: HashSet::new(),
            expanded_tools: HashSet::new(),
            expanded_tool_groups: HashSet::new(),
            pending_choice_selections: HashMap::new(),
            timeline_show_scroll_to_bottom: false,
            inline_image_exists: std::cell::RefCell::new(HashMap::new()),
            assistant_reply_cache: std::cell::RefCell::new(HashMap::new()),
            preview_markdown_cache: crate::views::markdown::MarkdownTextViewCache::default(),
            inspector_open: false,
            inspector_seam_hovered: false,
            resizing: None,
            inspector_tab: InspectorTab::Changes,
            preview: None,
            inspector_ppt_viewer: None,
            ppt_preview_viewer: None,
            mermaid_preview_viewer: None,
            #[cfg(target_os = "windows")]
            win_external_drag_in_flight: std::rc::Rc::new(std::cell::Cell::new(false)),
            preview_raw: false,
            preview_soft_wrap: true,
            preview_editor,
            preview_highlight_lines,
            _preview_line_decorations: preview_line_decorations,
            preview_target_range: None,
            preview_load_seq: 0,
            changed_files: Vec::new(),
            banner_message: None,
            toast_message: None,
            copied_key: None,
        };

        let weak_for_mermaid = cx.entity().downgrade();
        crate::views::mermaid::register_mermaid_lightbox_host(
            move |kind, source, initial_zoom, svg_light_canvas, cx| {
                let weak = weak_for_mermaid.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.open_mermaid_preview(kind, source, initial_zoom, svg_light_canvas, cx);
                    });
                });
            },
            cx,
        );

        app.refresh_current_agent(false);
        if let Some(sid) = app.selected_session_id.clone() {
            app.main_slot.timeline_list_state.scroll_to_end();
            app.connect_session(sid, cx);
            app.refresh_changed_files(cx);
            app.refresh_multi_worktree_status(cx);
        }
        app
    }

    pub(crate) fn slot(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &ConversationSlotState {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => &self.main_slot,
            crate::views::agent_stage::TimelineSlot::Bot => &self.bot_slot,
        }
    }

    pub(crate) fn slot_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut ConversationSlotState {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => &mut self.main_slot,
            crate::views::agent_stage::TimelineSlot::Bot => &mut self.bot_slot,
        }
    }

    pub(crate) fn timeline_list_state_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &ListState {
        &self.slot(slot).timeline_list_state
    }

    pub(crate) fn timeline_list_sync_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &std::cell::RefCell<TimelineListSync> {
        &self.slot(slot).timeline_list_sync
    }

    pub(crate) fn invalidate_at_mentions(&mut self) {
        self.at_mentions_revision = self.at_mentions_revision.wrapping_add(1);
    }

    pub(crate) fn timeline_text_views_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &std::rc::Rc<std::cell::RefCell<HashMap<usize, Vec<CachedTimelineTextView>>>> {
        &self.slot(slot).timeline_text_views
    }

    pub(crate) fn composer_input_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &Entity<TextareaState> {
        &self.slot(slot).input
    }

    pub(crate) fn pending_images_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &[String] {
        &self.slot(slot).pending_images
    }

    pub(crate) fn pending_images_for_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut Vec<String> {
        &mut self.slot_mut(slot).pending_images
    }

    pub(crate) fn pending_code_refs_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &[CodeSnippetRef] {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => &self.pending_code_refs,
            crate::views::agent_stage::TimelineSlot::Bot => &[],
        }
    }

    pub(crate) fn pending_vault_refs_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &[VaultEntry] {
        &self.slot(slot).pending_vault_refs
    }

    pub(crate) fn pending_vault_refs_for_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut Vec<VaultEntry> {
        &mut self.slot_mut(slot).pending_vault_refs
    }

    pub(crate) fn pending_context_refs_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &[PendingContextRef] {
        &self.slot(slot).pending_context_refs
    }

    pub(crate) fn pending_context_refs_for_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut Vec<PendingContextRef> {
        &mut self.slot_mut(slot).pending_context_refs
    }

    fn composer_history_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &ComposerHistoryState {
        &self.slot(slot).history
    }

    fn composer_history_for_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut ComposerHistoryState {
        &mut self.slot_mut(slot).history
    }

    pub(crate) fn slash_selection_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &ListSelection {
        &self.slot(slot).slash_selection
    }

    pub(crate) fn slash_selection_for_mut(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &mut ListSelection {
        &mut self.slot_mut(slot).slash_selection
    }

    pub(super) fn at_mentions_cache_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> &std::cell::RefCell<Option<AtMentionsMemo>> {
        &self.slot(slot).at_mentions_cache
    }

    pub(crate) fn session_id_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> Option<String> {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => self.selected_session_id.clone(),
            crate::views::agent_stage::TimelineSlot::Bot => {
                self.active_bot_session_snapshot().map(|s| s.record.id)
            }
        }
    }

    pub(crate) fn project_id_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> Option<String> {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => self.selected_project_id.clone(),
            crate::views::agent_stage::TimelineSlot::Bot => {
                Some(aio_workbench::BOT_PROJECT_ID.to_owned())
            }
        }
    }

    pub(crate) fn scope_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> (AgentKind, Option<String>) {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => self.current_scope(),
            crate::views::agent_stage::TimelineSlot::Bot => {
                let kind = self
                    .active_bot_session_snapshot()
                    .map(|s| s.record.agent_kind)
                    .unwrap_or_else(|| self.service.agent_settings().default);
                (kind, Some(aio_workbench::BOT_PROJECT_ID.to_owned()))
            }
        }
    }

    pub(crate) fn env_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
    ) -> ExecutionEnv {
        match slot {
            crate::views::agent_stage::TimelineSlot::Main => self.current_project_env(),
            crate::views::agent_stage::TimelineSlot::Bot => self
                .service
                .get_project(aio_workbench::BOT_PROJECT_ID)
                .map(|p| p.env)
                .unwrap_or(ExecutionEnv::Local),
        }
    }

    pub fn current_scope(&self) -> (AgentKind, Option<String>) {
        if let Some((kind, project)) = self
            .selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_agent(sid))
        {
            return (kind, Some(project));
        }
        (
            self.service.agent_settings().default,
            self.selected_project_id.clone(),
        )
    }

    pub fn current_report(&self) -> AgentReport {
        let (kind, project) = self.current_scope();
        self.service.agent_report(kind, project.as_deref())
    }

    pub fn refresh_current_agent(&self, force: bool) {
        let (kind, project) = self.current_scope();
        self.service.refresh_agent(kind, project, force);
    }

    pub fn current_project_env(&self) -> ExecutionEnv {
        self.current_scope()
            .1
            .as_deref()
            .and_then(|pid| self.service.get_project(pid))
            .map(|p| p.env)
            .unwrap_or(ExecutionEnv::Local)
    }

    pub fn current_snapshot(&self) -> Option<SessionViewSnapshot> {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_snapshot(sid))
    }

    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        let closing_mermaid = matches!(self.active_modal, Some(ActiveModal::MermaidPreview { .. }));
        let closing_new_session = matches!(self.active_modal, Some(ActiveModal::NewSession { .. }));
        if let Some(modal_ppt) = self.ppt_preview_viewer.take() {
            let snap = modal_ppt.read(cx).snapshot();
            if let Some(inspector_ppt) = self.inspector_ppt_viewer.clone()
                && inspector_ppt.read(cx).host_path() == snap.host_path.as_path()
            {
                inspector_ppt.update(cx, |v, cx| v.apply_snapshot(&snap, cx));
            }
            self.code.update(cx, |code_view, cx| {
                code_view.sync_ppt_viewer_snapshot(&snap, cx);
            });
        }
        if closing_new_session {
            self.staged_new_session_code_refs.clear();
            self.staged_new_session_context_refs.clear();
        }
        self.editor.close_picker();
        self.extensions.close_editor();
        self.active_modal = None;
        self.mermaid_preview_viewer = None;
        self.modal_error = None;
        if closing_mermaid {
            crate::views::mermaid::close_mermaid_modal(cx);
        }
        cx.notify();
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.active_modal, Some(ActiveModal::CommandPalette)) {
            self.close_modal(cx);
            return;
        }
        self.close_machine_load_popover(cx);
        self.modal_error = None;
        self.palette.reset();
        self.active_modal = Some(ActiveModal::CommandPalette);
        self.search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_shortcuts_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.active_modal, Some(ActiveModal::Shortcuts)) {
            self.close_modal(cx);
            return;
        }
        self.modal_error = None;
        self.shortcuts_category = ShortcutCategory::All;
        self.active_modal = Some(ActiveModal::Shortcuts);
        self.shortcuts_search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_usage_modal(&mut self, cx: &mut Context<Self>) {
        self.open_usage_modal_for(crate::views::agent_stage::TimelineSlot::Main, cx);
    }

    pub(crate) fn open_usage_modal_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        self.usage_activity_cache.invalidate();
        let (active_kind, project_id) = self.scope_for(slot);
        self.service
            .refresh_quota_for_scope(active_kind, project_id.as_deref(), false);
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::Usage { slot });
        cx.notify();
    }

    pub fn open_mcp_modal(&mut self, cx: &mut Context<Self>) {
        self.close_machine_load_popover(cx);
        self.modal_error = None;
        self.refresh_current_agent(true);
        self.active_modal = Some(ActiveModal::Mcp);
        cx.notify();
    }

    pub(crate) fn open_attach_image_modal_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        cx: &mut Context<Self>,
    ) {
        self.attach_target_slot = slot;
        let snap = match slot {
            crate::views::agent_stage::TimelineSlot::Main => self.current_snapshot(),
            crate::views::agent_stage::TimelineSlot::Bot => self.active_bot_session_snapshot(),
        };
        let project = snap
            .as_ref()
            .and_then(|s| self.service.get_project(&s.record.project_id))
            .or_else(|| {
                self.project_id_for(slot)
                    .as_deref()
                    .and_then(|pid| self.service.get_project(pid))
            });
        let raw_start = snap
            .map(|s| s.record.cwd)
            .or_else(|| project.as_ref().map(|p| p.root_path.clone()));
        let start = raw_start
            .map(|dir| {
                project
                    .as_ref()
                    .map(|p| p.env.to_host_path(&dir).to_string_lossy().into_owned())
                    .unwrap_or(dir)
            })
            .or_else(|| dirs::home_dir().map(|d| d.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "/".to_string());
        self.image_browse_dir = start;
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::AttachImage);
        if cfg!(windows) {
            let runtime = self.service.runtime().clone();
            cx.spawn(async move |this, cx| {
                let drives = runtime
                    .spawn_blocking(aio_platform::env::list_windows_drives)
                    .await
                    .unwrap_or_default();
                let _ = this.update(cx, |app, cx| {
                    if app.image_browse_drives != drives {
                        app.image_browse_drives = drives;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.refresh_image_browse_entries(cx);
        cx.notify();
    }

    /// Resolves a stored image/attachment path to a host `PathBuf` without filesystem syscalls,
    /// safe to call during every render frame.
    pub(crate) fn resolve_attachment_host_path_for(
        &self,
        slot: crate::views::agent_stage::TimelineSlot,
        raw_path: &str,
    ) -> PathBuf {
        resolve_attachment_host_path_for_env(&self.env_for(slot), raw_path)
    }

    pub fn open_image_preview_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        path: String,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        let host_path = self.resolve_attachment_host_path_for(slot, &path);
        let title = host_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "图片预览".to_owned());
        self.active_modal = Some(ActiveModal::ImagePreview {
            host_path,
            title,
            display_path: path,
            zoom_percent: 100,
        });
        cx.notify();
    }

    #[cfg(target_os = "windows")]
    fn maybe_promote_windows_file_drag(
        &mut self,
        event: &gpui::DragMoveEvent<crate::views::code::DraggedCodePath>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if self.win_external_drag_in_flight.get() {
            return;
        }

        let dragged = event.drag(cx);
        let pos = event.event.position;
        let viewport = gpui::Bounds::new(gpui::Point::default(), window.viewport_size());
        let left_viewport = !viewport.contains(&pos);
        let &(ox, oy) = dragged
            .drag_origin
            .get_or_init(|| (f32::from(pos.x), f32::from(pos.y)));
        let dx = f32::from(pos.x) - ox;
        let dy = f32::from(pos.y) - oy;
        // Promote once the pointer leaves the window OR drags >= 16px inside the window so
        // dragging onto Always-on-Top WeChat/DingTalk, Alt+Tab, taskbar, or side-by-side windows
        // all work seamlessly while ignoring accidental sloppy clicks.
        let moved_far = dx * dx + dy * dy >= 16.0 * 16.0;
        if !left_viewport && !moved_far {
            return;
        }

        let path = dragged.path.clone();
        let is_dir = dragged.is_dir;

        // Immediately clear GPUI's in-window drag pill before launching the Windows OLE drag loop.
        self.win_external_drag_in_flight.set(true);
        cx.stop_active_drag(window);

        let in_flight = self.win_external_drag_in_flight.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            struct DragGuard(std::rc::Rc<std::cell::Cell<bool>>);
            impl Drop for DragGuard {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            let _guard = DragGuard(in_flight);

            // Stage WSL files onto local Windows temp off the UI thread so 9P I/O never stalls UI.
            let prepared = runtime
                .spawn_blocking(move || {
                    aio_platform::file_share::prepare_windows_shareable_path(&path, is_dir)
                })
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("准备拖拽文件失败: {e}")));

            let prepared_path = match prepared {
                Ok(p) => p,
                Err(err) => {
                    tracing::warn!(%err, "failed to prepare file for Windows OLE drag");
                    let _ = this.update(cx, |app, cx| {
                        app.show_toast(format!("文件拖出失败：{err}"), cx);
                    });
                    return;
                }
            };

            // Runs on the Win32 STA UI thread OUTSIDE any GPUI `App` / `Window` mutable borrow,
            // so Shell `SHDoDragDrop`'s nested Win32 message loop never triggers re-entrant borrows.
            if let Err(err) =
                aio_platform::file_share::start_windows_ole_file_drag_prepared(&prepared_path)
            {
                tracing::warn!(%err, path = %prepared_path.display(), "Windows OLE SHDoDragDrop failed");
                let _ = this.update(cx, |app, cx| {
                    app.show_toast(format!("文件拖出失败：{err}"), cx);
                });
            } else {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    pub fn open_ppt_preview_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host_path = self.resolve_attachment_host_path_for(slot, &path);
        if self.domain == DomainTab::Code && self.code_agent_split_open {
            self.code.update(cx, |view, cx| {
                view.open_file(host_path, crate::views::code::EditorPane::Primary, None, true, window, cx);
            });
            return;
        }
        if self.domain == DomainTab::Agent
            && slot == crate::views::agent_stage::TimelineSlot::Main
        {
            self.open_ppt_in_inspector(host_path, path, cx);
            return;
        }
        self.open_ppt_preview_host(host_path, path, cx);
    }

    /// Opens a PPT / PPTX deck in the right-side Agent Inspector split pane by default
    /// (left: Agent conversation, right: interactive PPT preview with thumbnail rail and
    /// a toolbar button to expand into fullscreen).
    pub fn open_ppt_in_inspector(
        &mut self,
        host_path: PathBuf,
        display_path: String,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        self.preview_load_seq = self.preview_load_seq.wrapping_add(1);
        self.close_other_right_splits(RightSplitSlot::Inspector, cx);
        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Preview;
        self.preview_raw = false;
        self.preview_target_range = None;
        if let Ok(mut guard) = self.preview_highlight_lines.write() {
            *guard = None;
        }

        let reuse_existing = self
            .inspector_ppt_viewer
            .as_ref()
            .is_some_and(|v| v.read(cx).host_path() == host_path.as_path());
        if !reuse_existing {
            let title = host_path
                .file_name()
                .and_then(|n| n.to_str())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| "PPT 预览".to_owned());
            let runtime = self.service.runtime().clone();
            let weak_app = cx.entity().downgrade();
            let on_fullscreen: crate::views::ppt_viewer::PptFullscreenCallback =
                Arc::new(move |snapshot, _window, cx| {
                    if let Some(app) = weak_app.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_ppt_fullscreen_from_snapshot(snapshot, cx);
                        });
                    }
                });
            let viewer_path = host_path.clone();
            let viewer_display = display_path.clone();
            let viewer = cx.new(|cx| {
                let mut view = crate::views::ppt_viewer::PptViewerView::new(
                    viewer_path,
                    title,
                    viewer_display,
                    runtime,
                    false,
                    None,
                    cx,
                );
                view.set_on_fullscreen(Some(on_fullscreen));
                view
            });
            self.inspector_ppt_viewer = Some(viewer);
        }

        self.preview = Some(PreviewContent::Ppt {
            path: display_path,
            host_path,
        });
        cx.notify();
    }

    /// Expands an embedded PPT viewer (Inspector split or Code Workbench tab) into the
    /// full-viewport modal viewer while preserving its active slide, render mode, and parsed deck.
    pub fn open_ppt_fullscreen_from_snapshot(
        &mut self,
        snapshot: crate::views::ppt_viewer::PptViewerSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        let host_path = snapshot.host_path.clone();
        let title = snapshot.display_title.clone();
        let display_path = snapshot.display_path.clone();
        let runtime = self.service.runtime().clone();
        let weak_app = cx.entity().downgrade();
        let on_close: crate::views::ppt_viewer::PptCloseCallback =
            Arc::new(move |_window, cx| {
                if let Some(app) = weak_app.upgrade() {
                    app.update(cx, |this, cx| this.close_modal(cx));
                }
            });
        let viewer = cx.new(|cx| {
            crate::views::ppt_viewer::PptViewerView::from_snapshot(
                snapshot,
                runtime,
                true,
                true,
                Some(on_close),
                cx,
            )
        });
        self.ppt_preview_viewer = Some(viewer);
        self.active_modal = Some(ActiveModal::PptPreview {
            host_path,
            title,
            display_path,
        });
        cx.notify();
    }

    pub fn open_ppt_preview_host(
        &mut self,
        host_path: PathBuf,
        display_path: String,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        let title = host_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "PPT 预览".to_owned());
        let runtime = self.service.runtime().clone();
        let weak_app = cx.entity().downgrade();
        let on_close: crate::views::ppt_viewer::PptCloseCallback =
            Arc::new(move |_window, cx| {
                if let Some(app) = weak_app.upgrade() {
                    app.update(cx, |this, cx| this.close_modal(cx));
                }
            });
        let viewer_path = host_path.clone();
        let viewer_title = title.clone();
        let viewer_display = display_path.clone();
        let viewer = cx.new(|cx| {
            let mut view = crate::views::ppt_viewer::PptViewerView::new(
                viewer_path,
                viewer_title,
                viewer_display,
                runtime,
                true,
                Some(on_close),
                cx,
            );
            view.set_fullscreen_mode(true);
            view
        });
        self.ppt_preview_viewer = Some(viewer);
        self.active_modal = Some(ActiveModal::PptPreview {
            host_path,
            title,
            display_path,
        });
        cx.notify();
    }

    pub fn open_mermaid_preview(
        &mut self,
        kind: crate::views::mermaid::VectorDiagramSourceKind,
        source: String,
        initial_zoom: Option<f32>,
        svg_light_canvas: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        self.close_machine_load_popover(cx);
        self.modal_error = None;
        self.ppt_preview_viewer = None;
        crate::views::mermaid::prepare_mermaid_modal(
            kind,
            &source,
            initial_zoom,
            svg_light_canvas,
            cx,
        );
        let weak = cx.entity().downgrade();
        let viewer_source = source.clone();
        let viewer = cx.new(|_| {
            crate::views::mermaid::MermaidModalView::new(kind, viewer_source, move |cx| {
                let weak = weak.clone();
                cx.defer(move |cx| {
                    let _ = weak.update(cx, |app, cx| app.close_modal(cx));
                });
            })
        });
        self.mermaid_preview_viewer = Some(viewer);
        self.active_modal = Some(ActiveModal::MermaidPreview { source });
        cx.notify();
    }

    pub fn adjust_image_preview_zoom(&mut self, delta: i16, reset: bool, cx: &mut Context<Self>) {
        if let Some(ActiveModal::ImagePreview { zoom_percent, .. }) = self.active_modal.as_mut() {
            if reset {
                *zoom_percent = 100;
            } else {
                let next = (*zoom_percent as i16 + delta).clamp(50, 300) as u16;
                *zoom_percent = next;
            }
            cx.notify();
        }
    }

    pub fn refresh_image_browse_entries(&mut self, cx: &mut Context<Self>) {
        self.image_browse_seq = self.image_browse_seq.wrapping_add(1);
        let seq = self.image_browse_seq;
        let dir = self.image_browse_dir.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let entries = runtime
                .spawn_blocking(move || crate::views::dir_browser::list_dirs_and_images(&dir))
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |app, cx| {
                if app.image_browse_seq == seq {
                    app.image_browse_entries = entries;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_rename_project_modal(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .service
            .get_project(&project_id)
            .map(|p| p.name)
            .unwrap_or_default();
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::RenameProject { project_id });
        self.rename_input.update(cx, |st, cx| {
            st.set_value(current, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_rename_session_modal(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self
            .service
            .session_snapshot(&session_id)
            .map(|s| s.record.title)
            .unwrap_or_default();
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::RenameSession { session_id });
        self.rename_input.update(cx, |st, cx| {
            st.set_value(current, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn open_confirm_delete_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::ConfirmDeleteProject { project_id });
        cx.notify();
    }

    pub fn open_confirm_delete_session(
        &mut self,
        session_id: String,
        has_worktree: bool,
        cx: &mut Context<Self>,
    ) {
        self.modal_error = None;
        self.delete_worktree_on_remove = false;
        self.delete_native_on_remove = true;
        self.active_modal = Some(ActiveModal::ConfirmDeleteSession {
            session_id,
            has_worktree,
        });
        cx.notify();
    }

    pub fn confirm_active_rename(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let value = self.rename_input.read(cx).value().trim().to_string();
        if value.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::RenameValue,
                message: "名称不能为空".to_string(),
            });
            cx.notify();
            return;
        }
        let res = match self.active_modal.clone() {
            Some(ActiveModal::RenameProject { project_id }) => {
                self.service.rename_project(&project_id, value).map(|_| ())
            }
            Some(ActiveModal::RenameSession { session_id }) => {
                self.service.rename_session(&session_id, value).map(|_| ())
            }
            _ => return,
        };
        match res {
            Ok(()) => {
                self.active_modal = None;
                self.modal_error = None;
            }
            Err(err) => {
                self.modal_error = Some(ModalError {
                    field: ModalErrorField::RenameValue,
                    message: err.to_string(),
                });
            }
        }
        cx.notify();
    }

    pub fn move_project_to_top(&mut self, project_id: String, cx: &mut Context<Self>) {
        match self.service.move_project_to_top(&project_id) {
            Ok(true) => cx.notify(),
            Ok(false) => {}
            Err(err) => {
                self.banner_message = Some(format!("项目排序保存失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn reorder_project(
        &mut self,
        from_project_id: String,
        target_project_id: String,
        cx: &mut Context<Self>,
    ) {
        match self
            .service
            .reorder_project(&from_project_id, &target_project_id)
        {
            Ok(true) => cx.notify(),
            Ok(false) => {}
            Err(err) => {
                self.banner_message = Some(format!("项目排序保存失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn move_project(&mut self, project_id: String, move_up: bool, cx: &mut Context<Self>) {
        match self.service.move_project(&project_id, move_up) {
            Ok(true) => cx.notify(),
            Ok(false) => {}
            Err(err) => {
                self.banner_message = Some(format!("项目排序保存失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn toggle_pin_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let next = self
            .service
            .session_snapshot(&session_id)
            .map(|s| !s.record.pinned)
            .unwrap_or(true);
        if let Err(err) = self.service.set_session_pinned(&session_id, next) {
            self.banner_message = Some(format!("置顶操作失败: {err}"));
        }
        cx.notify();
    }

    pub fn toggle_archive_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let next = self
            .service
            .session_snapshot(&session_id)
            .map(|s| !s.record.archived)
            .unwrap_or(true);
        self.run_command(session_id, aio_workbench::SessionCommand::Archive(next), cx);
    }

    pub fn export_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        match self.service.export_session_markdown(&session_id) {
            Ok(path) => {
                let p_str = path.to_string_lossy().into_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(p_str.clone()));
                self.show_toast(format!("已导出 Markdown（路径已复制）: {p_str}"), cx);
            }
            Err(err) => {
                self.banner_message = Some(format!("导出 Markdown 失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn copy_text_with_feedback(
        &mut self,
        key: impl Into<String>,
        text: String,
        toast: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let key_s = key.into();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied_key = Some(key_s.clone());
        if let Some(msg) = toast {
            self.show_toast(msg, cx);
        } else {
            cx.notify();
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(2))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.copied_key.as_deref() == Some(&key_s) {
                    app.copied_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn show_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let text = msg.into();
        self.toast_message = Some(text.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(3))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_message.as_deref() == Some(&text) {
                    app.toast_message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn attach_image_path(&mut self, path: String, cx: &mut Context<Self>) {
        let slot = self.attach_target_slot;
        let imgs = self.pending_images_for_mut(slot);
        if !imgs.contains(&path) {
            imgs.push(path);
        }
        self.active_modal = None;
        self.show_toast("已添加图片附件", cx);
    }

    pub(crate) fn remove_pending_image_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let imgs = self.pending_images_for_mut(slot);
        if idx < imgs.len() {
            imgs.remove(idx);
            cx.notify();
        }
    }

    pub fn remove_pending_code_ref(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.pending_code_refs.len() {
            self.pending_code_refs.remove(idx);
            cx.notify();
        }
    }

    pub fn clear_pending_code_refs(&mut self, cx: &mut Context<Self>) {
        if !self.pending_code_refs.is_empty() {
            self.pending_code_refs.clear();
            cx.notify();
        }
    }

    pub(crate) fn remove_pending_vault_ref_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let refs = self.pending_vault_refs_for_mut(slot);
        if idx < refs.len() {
            refs.remove(idx);
            cx.notify();
        }
    }

    pub(crate) fn clear_pending_vault_refs_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        cx: &mut Context<Self>,
    ) {
        let refs = self.pending_vault_refs_for_mut(slot);
        if !refs.is_empty() {
            refs.clear();
            cx.notify();
        }
    }

    pub(crate) fn paste_clipboard_image_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        for entry in item.entries() {
            if let ClipboardEntry::Image(img) = entry {
                let raw_bytes = img.bytes().to_vec();
                let seq_hint = self.pending_images_for(slot).len();
                let runtime = self.service.runtime().clone();
                // Offload BMP/TIFF -> PNG transcoding & disk write so large 4K Windows
                // clipboard screenshots never block the UI thread on Ctrl+V.
                cx.spawn(async move |this, cx| {
                    let result = runtime
                        .spawn_blocking(move || -> anyhow::Result<String> {
                            let (bytes, mime) =
                                aio_workbench::normalize_image_payload(raw_bytes, "clipboard")?;
                            let ext = match mime {
                                "image/jpeg" => "jpg",
                                "image/webp" => "webp",
                                "image/gif" => "gif",
                                _ => "png",
                            };
                            let dir = aio_platform::env::clipboard_temp_dir();
                            std::fs::create_dir_all(&dir)?;
                            let ts = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis())
                                .unwrap_or(0);
                            let file = dir.join(format!("paste-{ts}-{seq_hint}.{ext}"));
                            std::fs::write(&file, &bytes)?;
                            Ok(file.to_string_lossy().into_owned())
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| match result {
                        Ok(Ok(path)) => {
                            app.pending_images_for_mut(slot).push(path);
                            app.show_toast("已粘贴剪贴板图片", cx);
                        }
                        Ok(Err(err)) => {
                            app.show_toast(format!("粘贴图片失败: {err}"), cx);
                        }
                        Err(err) => {
                            app.show_toast(format!("粘贴图片任务异常: {err}"), cx);
                        }
                    });
                })
                .detach();
                return true;
            }
        }
        false
    }

    pub fn open_add_project_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected_proj = self
            .selected_project_id
            .as_deref()
            .and_then(|pid| self.service.get_project(pid));
        let env = selected_proj
            .as_ref()
            .map(|p| p.env.clone())
            .unwrap_or(ExecutionEnv::Local);
        let start_dir = selected_proj
            .as_ref()
            .and_then(|p| env.parent_directory(&p.root_path))
            .unwrap_or_else(|| {
                if env.is_wsl() {
                    "/home".to_string()
                } else {
                    dirs::home_dir()
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_string())
                }
            });

        self.modal_error = None;
        self.active_modal = Some(ActiveModal::AddProject);
        let distros = self.wsl_distros.clone();
        self.project_browser.update(cx, |b, cx| {
            b.reset(env, start_dir, distros, false, window, cx);
        });
        self.project_name_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    pub fn open_new_session_modal(
        &mut self,
        project_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_project_id = Some(project_id.clone());
        self.expanded_projects.insert(project_id.clone());
        self.modal_error = None;
        self.selected_worktree_repos.clear();
        if matches!(self.new_session_workdir, NewSessionWorkdir::ReuseWorktree { .. }) {
            self.new_session_workdir = NewSessionWorkdir::CreateWorktree;
        }
        self.worktree_fetch_remote = false;
        self.worktree_base_refs.clear();
        self.worktree_base_collapsed_groups.clear();
        self.new_session_role_id = None;
        self.new_session_iter_template = None;
        self.session_agent = self.service.agent_settings().default;
        // Inherit the project's bound default workflow + its designated orchestrator role.
        if let Some(wf_id) = self
            .service
            .get_project(&project_id)
            .and_then(|p| p.default_workflow_id)
            && let Some(wf) = self
                .service
                .resolve_workflow_for_project(Some(&project_id), &wf_id)
        {
            self.new_session_iter_template = Some(wf.meta.id.clone());
            self.new_session_role_id = Some(wf.meta.orchestrator_role_id.clone());
            if let Some(role) = self
                .service
                .resolve_role_for_project(Some(&project_id), &wf.meta.orchestrator_role_id)
                && let Some(pref_agent) = role.meta.agent
                && self.service.is_agent_enabled(pref_agent)
            {
                self.session_agent = pref_agent;
            }
        }
        for kind in self.service.agent_settings().enabled() {
            self.service
                .refresh_agent(kind, Some(project_id.clone()), false);
        }
        let pid_refs = project_id.clone();
        let pid_kind = project_id.clone();
        self.new_session_repo_kind = None;
        self.active_modal = Some(ActiveModal::NewSession { project_id });
        let svc_kind = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc_kind.runtime().clone();
            let pid_bg = pid_kind.clone();
            let kind = rt
                .spawn_blocking(move || svc_kind.project_repo_kind(&pid_bg))
                .await
                .unwrap_or(aio_platform::worktree::RepoKind::Plain);
            let _ = this.update(cx, |app, cx| {
                if matches!(&app.active_modal, Some(ActiveModal::NewSession { project_id: cur }) if cur == &pid_kind) {
                    app.new_session_repo_kind = Some((pid_kind, kind));
                    cx.notify();
                }
            });
        })
        .detach();
        self.session_title_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.worktree_branch_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.worktree_base_ref_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.refresh_worktree_base_refs(pid_refs, cx);
        cx.notify();
    }

    pub fn refresh_worktree_base_refs(&mut self, project_id: String, cx: &mut Context<Self>) {
        let selected: Vec<String> = self.selected_worktree_repos.iter().cloned().collect();
        self.worktree_base_refs_loading = true;
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let pid = project_id.clone();
            let refs = rt
                .spawn(async move { svc.list_worktree_base_refs(&pid, selected).await })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |app, cx| {
                app.worktree_base_refs_loading = false;
                if matches!(&app.active_modal, Some(ActiveModal::NewSession { project_id: cur }) if cur == &project_id) {
                    app.worktree_base_refs = refs;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn switch_active_session_agent(
        &mut self,
        target: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        match self.service.request_switch_session_agent(&sid, target) {
            Ok(aio_workbench::SwitchAgentOutcome::Switched { inherited_turns }) => {
                self.refresh_current_agent(false);
                self.connect_session(sid, cx);
                self.focus_composer(window, cx);
                let msg = if inherited_turns > 0 {
                    format!(
                        "已切换至 {}（下条消息自动继承前序 {inherited_turns} 轮上下文）",
                        target.name()
                    )
                } else {
                    format!("已切换至 {}", target.name())
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Ok(aio_workbench::SwitchAgentOutcome::SummarizingBeforeSwitch { from, to, .. }) => {
                self.scroll_timeline_to_bottom(cx);
                self.show_toast(
                    format!("正在由 {} 自动生成交接摘要，完成后切换至 {}…", from.name(), to.name()),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("切换 Agent 失败：{err}"), cx);
            }
        }
    }

    pub fn promote_worktree_repo(
        &mut self,
        session_id: String,
        repo_name: String,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_busy_repo.is_some() {
            return;
        }
        let fetch_remote = self.worktree_fetch_remote;
        self.worktree_busy_repo = Some(repo_name.clone());
        let svc = Arc::clone(&self.service);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let sid = session_id.clone();
            let rname = repo_name.clone();
            let res = rt
                .spawn(async move {
                    svc.promote_session_worktree_repo(&sid, &rname, None, fetch_remote)
                        .await
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.worktree_busy_repo = None;
                match res {
                    Ok(Ok(status)) => {
                        app.multi_wt_status_cache = Some((session_id, Some(status)));
                        app.show_toast(
                            format!("已将子仓库「{repo_name}」纳入当前 Worktree 隔离"),
                            cx,
                        );
                        app.refresh_changed_files(cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("纳入子仓库失败：{err}"), cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("纳入子仓库异常：{err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn demote_worktree_repo(
        &mut self,
        session_id: String,
        repo_name: String,
        cx: &mut Context<Self>,
    ) {
        if self.worktree_busy_repo.is_some() {
            return;
        }
        self.worktree_busy_repo = Some(repo_name.clone());
        let svc = Arc::clone(&self.service);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let sid = session_id.clone();
            let rname = repo_name.clone();
            let res = rt
                .spawn(async move { svc.demote_session_worktree_repo(&sid, &rname).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.worktree_busy_repo = None;
                match res {
                    Ok(Ok(status)) => {
                        app.multi_wt_status_cache = Some((session_id, Some(status)));
                        app.show_toast(
                            format!("已将子仓库「{repo_name}」移回只读软链"),
                            cx,
                        );
                        app.refresh_changed_files(cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("{err}"), cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("移除子仓库隔离异常：{err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_new_session_modal_for_current(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self.selected_project_id.clone() {
            self.open_new_session_modal(pid, window, cx);
        } else {
            self.open_add_project_modal(window, cx);
        }
    }

    pub fn open_import_native_modal(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.selected_project_id = Some(project_id.clone());
        self.expanded_projects.insert(project_id.clone());
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::ImportNative {
            project_id: project_id.clone(),
        });
        self.session_agent = self.service.agent_settings().default;
        self.query_history(project_id, cx);
    }

    pub fn query_history(&mut self, project_id: String, cx: &mut Context<Self>) {
        self.modal_error = None;
        let kind = self.session_agent;
        self.native_query += 1;
        let query = self.native_query;
        self.native_loading = true;
        self.native_sessions.clear();
        cx.notify();

        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.list_native_sessions(&project_id, kind).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                if query != app.native_query
                    || !matches!(app.active_modal, Some(ActiveModal::ImportNative { .. }))
                {
                    return;
                }
                app.native_loading = false;
                match res {
                    Ok(Ok(list)) => app.native_sessions = list,
                    Ok(Err(err)) => {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("读取历史对话失败: {err}"),
                        });
                    }
                    Err(err) => {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("读取历史对话异常: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn confirm_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.project_name_input.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectName,
                message: "请输入项目名称".to_string(),
            });
            cx.notify();
            return;
        }
        let (raw_path, host_path, env) = {
            let browser = self.project_browser.read(cx);
            (
                browser.path_value(cx),
                browser.resolved_host_path(cx),
                browser.env().clone(),
            )
        };
        if raw_path.is_empty() {
            self.project_browser.update(cx, |b, cx| {
                b.set_path_error(Some("请选择或输入项目目录".to_string()), cx);
            });
            return;
        }
        let path = if matches!(env, ExecutionEnv::Local) {
            if !host_path.is_dir() {
                self.project_browser.update(cx, |b, cx| {
                    b.set_path_error(Some("目录不存在或不是有效文件夹".to_string()), cx);
                });
                return;
            }
            host_path.to_string_lossy().into_owned()
        } else {
            raw_path
        };

        match self.service.add_project(name, path, env) {
            Ok(proj) => {
                self.selected_project_id = Some(proj.id.clone());
                self.expanded_projects.insert(proj.id);
                self.active_modal = None;
                self.modal_error = None;
                self.project_name_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
            }
            Err(err) => {
                self.modal_error = Some(ModalError {
                    field: ModalErrorField::General,
                    message: format!("添加项目失败: {err}"),
                });
            }
        }
        cx.notify();
    }

    pub fn confirm_create_session(
        &mut self,
        project_id: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title_raw = self.session_title_input.read(cx).value().trim().to_string();
        let branch_raw = self
            .worktree_branch_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let base_ref_raw = self
            .worktree_base_ref_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let title = if title_raw.is_empty() {
            None
        } else {
            Some(title_raw)
        };
        let branch = if branch_raw.is_empty() {
            None
        } else {
            Some(branch_raw)
        };
        let mut selected_repos: Vec<String> = self.selected_worktree_repos.iter().cloned().collect();
        selected_repos.sort();

        let workdir_spec = match &self.new_session_workdir {
            NewSessionWorkdir::ProjectRoot => aio_workbench::SessionWorkdirSpec::ProjectRoot,
            NewSessionWorkdir::ReuseWorktree { cwd, branch } => {
                aio_workbench::SessionWorkdirSpec::ReuseWorktree {
                    cwd: cwd.clone(),
                    branch: branch.clone(),
                }
            }
            NewSessionWorkdir::CreateWorktree => {
                if matches!(
                    self.service.project_repo_kind(&project_id),
                    aio_platform::worktree::RepoKind::MultiRepo(_)
                ) && selected_repos.is_empty()
                {
                    self.modal_error = Some(ModalError {
                        field: ModalErrorField::WorktreeRepos,
                        message: "请至少勾选一个子仓库".to_string(),
                    });
                    cx.notify();
                    return;
                }
                aio_workbench::SessionWorkdirSpec::CreateWorktree {
                    branch_name: branch,
                    selected_repos,
                    options: aio_platform::worktree::WorktreeCreateOptions {
                        base_ref: (!base_ref_raw.is_empty()).then_some(base_ref_raw),
                        fetch_remote: self.worktree_fetch_remote,
                        reuse_worktree: None,
                    },
                }
            }
        };

        let svc = Arc::clone(&self.service);
        self.modal_error = None;
        if self.creating_session {
            return;
        }
        self.creating_session = true;
        cx.notify();
        let kind = self.session_agent;
        let chosen_role_id = self.new_session_role_id.clone();
        let chosen_iter_template = self.new_session_iter_template.clone();
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let pid_inner = project_id.clone();
            let role_for_bg = chosen_role_id.clone();
            let iter_for_bg = chosen_iter_template.clone();
            let handle = rt.spawn(async move {
                let rec = svc
                    .create_session_in_workdir(&pid_inner, kind, title, workdir_spec)
                    .await?;
                if let Some(role_id) = role_for_bg {
                    let _ = svc.set_session_role(&rec.id, Some(role_id));
                }
                if let Some(template_id) = iter_for_bg {
                    let _ = svc.enable_iteration(&rec.id, &template_id, rec.title.clone());
                }
                let sid = rec.id.clone();
                let svc_conn = Arc::clone(&svc);
                svc.runtime().spawn(async move {
                    let _ = svc_conn.ensure_connected(&sid).await;
                });
                Ok::<_, anyhow::Error>(rec)
            });
            let outcome = handle.await;
            let _ = this.update(cx, |app, _| app.creating_session = false);
            match outcome {
                Ok(Ok(rec)) => {
                    let open_iter = chosen_iter_template.is_some();
                    let _ = this.update(cx, |app, cx| {
                        app.active_modal = None;
                        app.modal_error = None;
                        app.new_session_role_id = None;
                        app.new_session_iter_template = None;
                        if !app.is_agent_split_open_in_current_domain() {
                            app.transition_domain_to(DomainTab::Agent, cx);
                        }
                        app.selected_project_id = Some(project_id);
                        app.close_terminal_dock(cx);
                        app.set_selected_session_id(Some(rec.id), cx);
                        if open_iter {
                            app.open_inspector_tab(InspectorTab::Iteration, cx);
                        }
                        for snippet in std::mem::take(&mut app.staged_new_session_code_refs) {
                            app.push_pending_code_ref(snippet);
                        }
                        for ctx_ref in std::mem::take(&mut app.staged_new_session_context_refs) {
                            if !app
                                .main_slot
                                .pending_context_refs
                                .iter()
                                .any(|existing| existing.same_target(&ctx_ref))
                            {
                                app.main_slot.pending_context_refs.push(ctx_ref);
                            }
                        }
                        app.code_split_awaiting_session = false;
                        app.refresh_current_agent(false);
                        app.save_ui_prefs();
                        app.refresh_changed_files(cx);
                        cx.notify();
                    });
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("创建会话失败: {err}"),
                        });
                        cx.notify();
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |app, cx| {
                        app.modal_error = Some(ModalError {
                            field: ModalErrorField::General,
                            message: format!("创建会话任务异常: {err}"),
                        });
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn import_native_session(
        &mut self,
        project_id: &str,
        item: NativeSessionSummary,
        cx: &mut Context<Self>,
    ) {
        match self
            .service
            .import_native_session(project_id, self.session_agent, item)
        {
            Ok(rec) => {
                self.close_modal(cx);
                if !self.is_agent_split_open_in_current_domain() {
                    self.transition_domain_to(DomainTab::Agent, cx);
                }
                self.selected_project_id = Some(project_id.to_string());
                self.expanded_projects.insert(project_id.to_string());
                self.select_session(rec.id, cx);
            }
            Err(err) => {
                self.modal_error = Some(ModalError {
                    field: ModalErrorField::General,
                    message: format!("导入历史对话失败: {err}"),
                });
                cx.notify();
            }
        }
    }

    pub fn delete_project(&mut self, project_id: String, cx: &mut Context<Self>) {
        if let Err(err) = self.service.delete_project(&project_id) {
            self.banner_message = Some(format!("移除工作空间失败: {err}"));
        } else {
            self.expanded_projects.remove(&project_id);
            if self.selected_project_id.as_deref() == Some(&project_id) {
                self.close_terminal_dock(cx);
                if let Some(old_sid) = self.selected_session_id.clone() {
                    self.discard_session_draft(&old_sid);
                }
                self.selected_project_id = self
                    .service
                    .list_projects()
                    .into_iter()
                    .next()
                    .map(|p| p.id);
                let next_sid = self
                    .selected_project_id
                    .as_deref()
                    .and_then(|pid| self.service.list_sessions(Some(pid)).into_iter().next())
                    .map(|s| s.id);
                self.set_selected_session_id(next_sid, cx);
            }
        }
        cx.notify();
    }

    pub fn save_ui_prefs(&self) {
        let (saved_project_id, saved_session_id) = if self.domain == DomainTab::Vault
            || self.selected_project_id.as_deref() == Some(WIKI_PROJECT_ID)
        {
            (
                self.agent_last_project_id.clone(),
                self.agent_last_session_id.clone(),
            )
        } else {
            (
                self.selected_project_id.clone(),
                self.selected_session_id.clone(),
            )
        };
        self.service.spawn_save_ui_prefs(UiPrefs {
            terminal: self.terminal_prefs.clone(),
            terminal_dock_side: self.dock_side,
            terminal_dock_height: Some(self.dock_height),
            terminal_dock_width: Some(self.dock_width),
            side_parents: self.side_parents.clone(),
            sidebar_open: Some(self.sidebars.agent_open),
            settings_sidebar_open: Some(self.sidebars.settings_open),
            ssh_sidebar_open: Some(self.sidebars.ssh_open),
            code_sidebar_open: Some(self.sidebars.code_open),
            sql_sidebar_open: Some(self.sidebars.sql_open),
            vault_sidebar_open: Some(self.sidebars.vault_open),
            wiki_root: self.wiki_root_pref.clone(),
            wiki_ai_open: Some(self.wiki_ai_open),
            sidebar_width: Some(self.sidebars.width),
            inspector_width: Some(self.right_panes.preview),
            code_agent_split_width: Some(self.right_panes.conversation),
            right_compact_width: Some(self.right_panes.compact),
            right_conversation_width: Some(self.right_panes.conversation),
            right_preview_width: Some(self.right_panes.preview),
            bot_dock_width: Some(self.right_panes.conversation),
            theme_mode: self.theme_mode,
            ui_font_size: self.ui_font_size,
            selected_project_id: saved_project_id,
            selected_session_id: saved_session_id,
            onboarding_completed: self.onboarding_completed,
            busy_submit_delivery: self.busy_submit_delivery,
        });
    }

    pub fn set_busy_submit_delivery(
        &mut self,
        delivery: aio_workbench::PromptDelivery,
        cx: &mut Context<Self>,
    ) {
        if self.busy_submit_delivery == delivery {
            return;
        }
        self.busy_submit_delivery = delivery;
        self.save_ui_prefs();
        self.show_toast(
            format!("运行中按 Enter 默认行为已切换为「{}」", delivery.short_label_zh()),
            cx,
        );
        cx.notify();
    }

    pub fn set_theme_mode(&mut self, mode: aio_workbench::UiThemeMode, cx: &mut Context<Self>) {
        if self.theme_mode == mode && crate::theme::active_theme_mode() == mode {
            return;
        }
        self.theme_mode = mode;
        crate::theme::apply_theme_mode(mode, cx);
        let applied = self.effective_ui_font_size();
        crate::theme::apply_ui_font_size(applied, cx);
        self.save_ui_prefs();
        self.code.update(cx, |view, cx| {
            view.reload_active_diff(cx);
            cx.notify();
        });
        let label = match mode {
            aio_workbench::UiThemeMode::Dark => "深色主题 · Graphite Dark",
            aio_workbench::UiThemeMode::Light => "亮色主题 · Pure Light",
        };
        self.show_toast(label, cx);
        cx.notify();
    }

    pub fn toggle_theme_mode(&mut self, cx: &mut Context<Self>) {
        let next = match self.theme_mode {
            aio_workbench::UiThemeMode::Dark => aio_workbench::UiThemeMode::Light,
            aio_workbench::UiThemeMode::Light => aio_workbench::UiThemeMode::Dark,
        };
        self.set_theme_mode(next, cx);
    }

    pub fn effective_ui_font_size(&self) -> u8 {
        self.ui_font_size
            .map(|v| v.clamp(crate::theme::UI_FONT_SIZE_MIN, crate::theme::UI_FONT_SIZE_MAX))
            .unwrap_or(crate::theme::UI_FONT_SIZE_DEFAULT)
    }

    pub fn set_ui_font_size(&mut self, size: Option<u8>, cx: &mut Context<Self>) {
        self.ui_font_size = size
            .map(|v| v.clamp(crate::theme::UI_FONT_SIZE_MIN, crate::theme::UI_FONT_SIZE_MAX))
            .filter(|&v| v != crate::theme::UI_FONT_SIZE_DEFAULT);
        let applied = self.effective_ui_font_size();
        crate::theme::apply_ui_font_size(applied, cx);
        self.last_applied_rem_size = None;
        self.code.update(cx, |view, cx| {
            view.sync_diff_wrap_list_counts(true, cx);
            cx.notify();
        });
        self.save_ui_prefs();
        let pct = ((f32::from(applied) / f32::from(crate::theme::UI_FONT_SIZE_DEFAULT)) * 100.0)
            .round() as u32;
        if self.ui_font_size.is_none() {
            self.show_toast(format!("已恢复标准字号 · {applied}px ({pct}%)"), cx);
        } else {
            self.show_toast(format!("界面字号 · {applied}px ({pct}%)"), cx);
        }
    }

    pub fn step_ui_font_size(&mut self, delta: i8, cx: &mut Context<Self>) {
        let cur = self.effective_ui_font_size() as i16;
        let next = (cur + i16::from(delta)).clamp(
            i16::from(crate::theme::UI_FONT_SIZE_MIN),
            i16::from(crate::theme::UI_FONT_SIZE_MAX),
        ) as u8;
        self.set_ui_font_size(Some(next), cx);
    }

    pub fn scroll_timeline_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.scroll_timeline_to_bottom_for(crate::views::agent_stage::TimelineSlot::Main, cx);
    }

    pub(crate) fn scroll_timeline_to_bottom_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        cx: &mut Context<Self>,
    ) {
        let list_state = self.timeline_list_state_for(slot);
        list_state.set_follow_mode(FollowMode::Tail);
        list_state.scroll_to_end();
        if slot == crate::views::agent_stage::TimelineSlot::Main {
            self.timeline_show_scroll_to_bottom = false;
        }
        cx.notify();
    }

    /// Whether the current non-Agent domain currently displays an embedded right-side AI split.
    pub(crate) fn is_agent_split_open_in_current_domain(&self) -> bool {
        (self.domain == DomainTab::Code && self.code_agent_split_open)
            || (self.domain == DomainTab::Terminal && self.terminal_ai_open)
            || (self.domain == DomainTab::Vault && self.wiki_ai_open)
    }

    /// Single source of truth for toggling Terminal's right-side AI split and syncing its toolbar state.
    pub(crate) fn set_terminal_ai_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open {
            self.close_other_right_splits(RightSplitSlot::TerminalAiSplit, cx);
        }
        self.terminal_ai_open = open;
        self.terminal.update(cx, |view, cx| {
            view.set_ai_split_open(open, cx);
        });
    }

    /// Enforces the 2-column workspace invariant: keeps at most ONE right-side split pane or
    /// drawer open alongside the main stage so the active workspace is never crushed into 3+ columns.
    pub(crate) fn close_other_right_splits(&mut self, keep: RightSplitSlot, cx: &mut Context<Self>) {
        if keep != RightSplitSlot::BotDock && self.bot_dock_open {
            self.close_bot_dock(cx);
        }
        if keep != RightSplitSlot::TodoDrawer && self.todo_drawer.open {
            self.close_todo_drawer(cx);
        }
        if keep != RightSplitSlot::Inspector && self.inspector_open {
            self.inspector_open = false;
            self.inspector_seam_hovered = false;
        }
        if keep != RightSplitSlot::TerminalRightDock
            && self.dock_open
            && self.dock_side == TerminalDockSide::Right
        {
            self.close_terminal_dock(cx);
        }
        if keep != RightSplitSlot::CodeAiSplit && self.code_agent_split_open {
            self.code_agent_split_open = false;
        }
        if keep != RightSplitSlot::CodeBuildPanel {
            self.code.update(cx, |view, cx| {
                view.close_build_panel(cx);
            });
        }
        if keep != RightSplitSlot::TerminalAiSplit && self.terminal_ai_open {
            self.terminal_ai_open = false;
            self.terminal.update(cx, |view, cx| {
                view.set_ai_split_open(false, cx);
            });
        }
        if keep != RightSplitSlot::WikiAiSplit && self.wiki_ai_open {
            self.wiki_ai_open = false;
        }
        if matches!(keep, RightSplitSlot::BotDock | RightSplitSlot::TodoDrawer)
            && self.domain == DomainTab::Ssh
        {
            self.hosts.update(cx, |view, cx| {
                view.close_details(cx);
            });
        }
    }

    /// Applies any queued per-session draft text into `main_slot.input` as soon as a `&mut Window`
    /// is available (called at the start of `render`, keystroke dispatch, prompt submit, and
    /// click-triggered session switches so stale text from another session can never be seen or sent).
    pub(crate) fn flush_pending_main_composer_text(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = self.session_drafts.take_pending_text() {
            self.main_slot.input.update(cx, |st, cx| {
                st.set_value(text, window, cx);
            });
        }
    }

    /// Discards any cached/live composer draft belonging to a deleted session so it is never
    /// saved back or carried into the next selected session.
    pub(crate) fn discard_session_draft(&mut self, sid: &str) {
        if self.session_drafts.discard_session(sid) {
            self.main_slot.clear_pending_attachments();
            self.pending_code_refs.clear();
            self.main_slot.history.reset();
            self.main_slot.slash_selection.reset();
            self.main_slot.at_mentions_cache.borrow_mut().take();
        }
    }

    /// Single source of truth for updating the active session ID and keeping child views
    /// and per-session composer drafts synchronized.
    pub(crate) fn set_selected_session_id(&mut self, sid: Option<String>, cx: &mut Context<Self>) {
        let input_entity = self.main_slot.input.clone();
        let main_slot = &mut self.main_slot;
        let pending_code_refs = &mut self.pending_code_refs;
        if let Some(restored) = self.session_drafts.switch_session(
            sid.clone(),
            || input_entity.read(cx).value().to_string(),
            || {
                (
                    std::mem::take(&mut main_slot.pending_images),
                    std::mem::take(&mut main_slot.pending_vault_refs),
                    std::mem::take(&mut main_slot.pending_context_refs),
                    std::mem::take(pending_code_refs),
                )
            },
        ) {
            main_slot.history.reset();
            main_slot.slash_selection.reset();
            main_slot.at_mentions_cache.borrow_mut().take();
            main_slot.pending_images = restored.pending_images;
            main_slot.pending_vault_refs = restored.pending_vault_refs;
            main_slot.pending_context_refs = restored.pending_context_refs;
            *pending_code_refs = restored.pending_code_refs;
        }
        self.selected_session_id = sid.clone();
        self.terminal.update(cx, |view, _| {
            view.set_active_session_id(sid);
        });
    }

    pub fn select_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let changed = self.selected_session_id.as_ref() != Some(&sid);
        if changed {
            self.close_terminal_dock(cx);
            self.timeline_select_session_id = None;
            self.timeline_selected_indices.clear();
        } else {
            self.set_terminal_dock_maximized(false, cx);
        }
        self.set_selected_session_id(Some(sid.clone()), cx);
        self.code_split_awaiting_session = false;
        if let Some(snap) = self.service.session_snapshot(&sid) {
            self.selected_project_id = Some(snap.record.project_id);
        }
        if changed {
            self.scroll_timeline_to_bottom(cx);
        }
        self.save_ui_prefs();
        self.refresh_current_agent(false);
        self.connect_session(sid, cx);
        self.refresh_changed_files(cx);
        self.refresh_multi_worktree_status(cx);
        cx.notify();
    }

    /// Asynchronously refreshes multi-repo worktree status off the GPUI render thread so
    /// `render_active_session` never performs disk/WSL `stat` syscalls per frame.
    pub fn refresh_multi_worktree_status(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            self.multi_wt_status_cache = None;
            return;
        };
        let is_wt = self
            .service
            .session_record(&sid)
            .is_some_and(|r| r.worktree_branch.is_some());
        if !is_wt {
            self.multi_wt_status_cache = None;
            return;
        }
        self.multi_wt_status_seq = self.multi_wt_status_seq.wrapping_add(1);
        let seq = self.multi_wt_status_seq;
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let sid_query = sid.clone();
            let status = rt
                .spawn_blocking(move || svc.inspect_session_multi_worktree(&sid_query))
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |app, cx| {
                if app.multi_wt_status_seq == seq
                    && app.selected_session_id.as_deref() == Some(sid.as_str())
                {
                    app.multi_wt_status_cache = Some((sid, status));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.close_other_right_splits(RightSplitSlot::Inspector, cx);
        self.inspector_open = true;
        self.inspector_tab = tab;
        if tab == InspectorTab::Changes {
            self.refresh_changed_files(cx);
        }
        cx.notify();
    }

    pub fn set_session_role_for_current(
        &mut self,
        role_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        match self.service.set_session_role(&sid, role_id) {
            Ok(outcome) => {
                if outcome.switched_agent.is_some() {
                    self.refresh_current_agent(false);
                    self.connect_session(sid, cx);
                }
                let mut notes = Vec::new();
                if let Some(agent) = outcome.switched_agent {
                    notes.push(format!("智能体→{}", agent.name()));
                }
                if let Some(model) = outcome.applied_model {
                    notes.push(format!("模型→{model}"));
                }
                if let Some(mode) = outcome.applied_mode {
                    notes.push(format!("权限→{mode}"));
                }
                let msg = match outcome.role_name {
                    Some(name) if !notes.is_empty() => {
                        format!("已切换角色「{name}」（{}）", notes.join(" · "))
                    }
                    Some(name) => format!("已切换角色「{name}」"),
                    None => "已清除会话角色（恢复通用模式）".to_owned(),
                };
                self.show_toast(msg, cx);
                self.focus_composer(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("切换角色失败：{err}"), cx);
            }
        }
    }

    pub fn enable_iteration_for_session(
        &mut self,
        session_id: String,
        template_id: &str,
        cx: &mut Context<Self>,
    ) {
        let goal = self
            .service
            .session_snapshot(&session_id)
            .map(|s| s.record.title)
            .unwrap_or_default();
        let pid_for_name = self
            .service
            .session_record(&session_id)
            .map(|r| r.project_id);
        match self.service.enable_iteration(&session_id, template_id, goal) {
            Ok(iter) => {
                self.collapsed_iteration_parents.remove(&session_id);
                self.open_inspector_tab(InspectorTab::Iteration, cx);
                let tpl_name = self
                    .service
                    .resolve_workflow_for_project(pid_for_name.as_deref(), &iter.template_id)
                    .map(|w| w.meta.name)
                    .or_else(|| {
                        aio_workbench::iteration_template_by_id(&iter.template_id)
                            .map(|t| t.name.to_owned())
                    })
                    .unwrap_or_else(|| iter.template_id.clone());
                self.show_toast(format!("已开启迭代编排（{tpl_name}）"), cx);
            }
            Err(err) => {
                self.show_toast(format!("开启迭代编排失败：{err}"), cx);
            }
        }
    }

    pub fn disable_iteration_for_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        match self.service.disable_iteration(&session_id) {
            Ok(()) => {
                if self.inspector_tab == InspectorTab::Iteration {
                    self.inspector_open = false;
                }
                self.show_toast("已退出迭代编排（保留历史子会话与产物）", cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("退出迭代编排失败：{err}"), cx);
            }
        }
    }

    pub fn toggle_iteration_stage_gate_ui(
        &mut self,
        session_id: String,
        stage_index: usize,
        next_mode: aio_workbench::GateMode,
        cx: &mut Context<Self>,
    ) {
        match self
            .service
            .update_iteration_stage_gate(&session_id, stage_index, next_mode)
        {
            Ok(_) => {
                self.show_toast(
                    format!("阶段闸门已设为「{}」", next_mode.label_zh()),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("切换闸门模式失败：{err}"), cx);
            }
        }
    }

    pub fn dispatch_iteration_stage_ui(
        &mut self,
        session_id: String,
        stage_index: usize,
        cx: &mut Context<Self>,
    ) {
        let stage_ref = stage_index.to_string();
        match self
            .service
            .dispatch_iteration_stage(&session_id, Some(&stage_ref), String::new())
        {
            Ok((iter, sub)) => {
                let stage_title = iter
                    .stages
                    .get(stage_index)
                    .map(|s| s.title.as_str())
                    .unwrap_or("当前阶段");
                self.show_toast(
                    format!("已派发阶段「{stage_title}」至子会话「{}」", sub.title),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("派发阶段失败：{err}"), cx);
            }
        }
    }

    pub fn open_iteration_stage_sub_session_ui(
        &mut self,
        parent_session_id: String,
        stage_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self
            .service
            .ensure_iteration_stage_sub_session(&parent_session_id, stage_index)
        {
            Ok(sub) => {
                self.collapsed_iteration_parents.remove(&parent_session_id);
                self.selected_project_id = Some(sub.project_id);
                self.select_session(sub.id, cx);
                self.flush_pending_main_composer_text(window, cx);
            }
            Err(err) => {
                self.show_toast(format!("打开子角色会话失败：{err}"), cx);
            }
        }
    }

    pub fn approve_current_iteration_gate(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let comment = self
            .iteration_feedback_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let comment_opt = (!comment.is_empty()).then_some(comment);
        match self
            .service
            .approve_iteration_gate(&session_id, comment_opt, true)
        {
            Ok((_, outcome)) => {
                self.iteration_feedback_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                let msg = match outcome {
                    aio_workbench::StageAdvanceOutcome::IterationCompleted => {
                        "迭代全部阶段已完成".to_owned()
                    }
                    aio_workbench::StageAdvanceOutcome::AdvancedTo { next_stage_index } => {
                        format!("闸门已通过，已推进至第 {} 阶段", next_stage_index + 1)
                    }
                    _ => "闸门已确认".to_owned(),
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("确认通过失败：{err}"), cx);
            }
        }
    }

    pub fn reject_current_iteration_gate(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let feedback = self
            .iteration_feedback_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        match self
            .service
            .reject_iteration_gate(&session_id, feedback, None, true)
        {
            Ok((_, target_idx)) => {
                self.iteration_feedback_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                self.show_toast(
                    format!("已打回并派发至第 {} 阶段返工", target_idx + 1),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("打回返工失败：{err}"), cx);
            }
        }
    }

    pub fn skip_current_iteration_stage(&mut self, session_id: String, cx: &mut Context<Self>) {
        match self.service.skip_iteration_stage(&session_id) {
            Ok((_, outcome)) => {
                let msg = match outcome {
                    aio_workbench::StageAdvanceOutcome::IterationCompleted => {
                        "已跳过最后阶段，本轮迭代完成".to_owned()
                    }
                    aio_workbench::StageAdvanceOutcome::AdvancedTo { next_stage_index } => {
                        format!("已跳过当前阶段，推进至第 {} 阶段", next_stage_index + 1)
                    }
                    _ => "已跳过当前阶段".to_owned(),
                };
                self.show_toast(msg, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("跳过阶段失败：{err}"), cx);
            }
        }
    }

    pub fn start_next_iteration_round_ui(
        &mut self,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input_text = self
            .iteration_next_round_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let next_goal = (!input_text.is_empty()).then(|| input_text.clone());
        let feedback = (!input_text.is_empty()).then_some(input_text);
        match self.service.start_next_iteration_round(
            &session_id,
            next_goal,
            feedback,
            None,
            true,
        ) {
            Ok((iter, entry_idx)) => {
                self.iteration_next_round_input.update(cx, |st, cx| {
                    st.set_value("", window, cx);
                });
                let stage_name = iter
                    .stages
                    .get(entry_idx)
                    .map(|s| s.title.as_str())
                    .unwrap_or("起始阶段");
                self.show_toast(
                    format!("已开启第 {} 轮迭代闭环（入口：{}）", iter.round, stage_name),
                    cx,
                );
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("开启下一轮迭代失败：{err}"), cx);
            }
        }
    }

    pub fn connect_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        self.service.runtime().spawn(async move {
            let _ = svc.ensure_connected(&session_id).await;
        });
        cx.notify();
    }

    pub fn delete_session(
        &mut self,
        sid: String,
        has_wt: bool,
        delete_native: bool,
        cx: &mut Context<Self>,
    ) {
        let svc = Arc::clone(&self.service);
        self.discard_session_draft(&sid);
        if self.selected_session_id.as_deref() == Some(&sid) {
            self.close_terminal_dock(cx);
            self.set_selected_session_id(None, cx);
        }
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let outcome = rt
                .spawn(async move { svc.remove_session(&sid, has_wt, delete_native).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(report)) => {
                        if !report.native_failures.is_empty() {
                            let details: Vec<String> = report
                                .native_failures
                                .iter()
                                .map(|(kind, reason)| format!("{}（{reason}）", kind.name()))
                                .collect();
                            app.show_toast(
                                format!(
                                    "已从 AIO 删除会话，但底层原生会话清理失败：{}",
                                    details.join("；")
                                ),
                                cx,
                            );
                        } else if report.native_deleted > 0 {
                            app.show_toast("已删除会话并清理底层原生记录", cx);
                        }
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("删除会话失败：{err}"), cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("删除会话异常：{err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush_pending_main_composer_text(window, cx);
        // Sync GPUI's window rem baseline strictly to the fixed logical root (or explicit user
        // preference) — never rescale fonts automatically by screen resolution or window width.
        let effective_rem = self.effective_ui_font_size();
        if self.last_applied_rem_size != Some(effective_rem) {
            self.last_applied_rem_size = Some(effective_rem);
            crate::theme::apply_ui_font_size(effective_rem, cx);
            window.set_rem_size(px(f32::from(effective_rem)));
        }
        self.terminal_external_resizing
            .store(self.resizing.is_some(), std::sync::atomic::Ordering::Relaxed);
        let radii = window_corner_radii(window, cx);
        // Note: `gpui_component::Root` already wraps the window in `window_border()`
        // outside `TextSelectionLayer`. Adding a second `window_border()` inside `AioApp`
        // swallows bubble-phase `MouseMoveEvent`s before `TextSelectionLayer` receives them,
        // breaking drag-selection across all `TextView`s.
        let root = div()
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(crate::theme::shell_background())
            .text_color(c(TEXT_PRIMARY))
            .flex()
            .flex_col();
        #[cfg(target_os = "windows")]
        let root = root.on_drag_move(cx.listener(
            |this, event: &gpui::DragMoveEvent<crate::views::code::DraggedCodePath>, window, cx| {
                this.maybe_promote_windows_file_drag(event, window, cx);
            },
        ));
        root
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                let Some(target) = this.resizing else {
                    return;
                };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.resizing = None;
                    this.terminal_external_resizing
                        .store(false, std::sync::atomic::Ordering::Relaxed);
                    this.terminal.update(cx, |_, cx| cx.notify());
                    this.save_ui_prefs();
                    cx.notify();
                    return;
                }
                let paddings = window_paddings(window);
                let left_pad = f32::from(paddings.left);
                let right_pad = f32::from(paddings.right);
                let win_w = f32::from(window.viewport_size().width);
                let full_workspace_width = win_w - left_pad - right_pad;
                let bot_dock_reserved = if this.bot_dock_open || this.todo_drawer.open {
                    let (b_min, b_max) =
                        RightPaneSize::Conversation.bounds_for_stage(full_workspace_width);
                    this.right_panes.conversation.clamp(b_min, b_max) + 12.0
                } else {
                    0.0
                };
                let workspace_width = (full_workspace_width - bot_dock_reserved).max(320.0);
                let domain_right_edge = win_w - right_pad - bot_dock_reserved;
                let mx = f32::from(ev.position.x);
                match target {
                    ResizeTarget::Terminal => match this.dock_side {
                        TerminalDockSide::Bottom => {
                            let height = f32::from(window.viewport_size().height);
                            this.dock_height = (height - f32::from(ev.position.y) - 16.0)
                                .clamp(162., (height - 290.).max(162.));
                        }
                        TerminalDockSide::Right => {
                            let sidebar = this.sidebar_layout(workspace_width);
                            let stage_width = workspace_width - sidebar.map_or(0., |s| s.width);
                            let (min_w, max_w) = Self::terminal_dock_width_bounds(stage_width);
                            this.dock_width = (domain_right_edge - mx - 12.0)
                                .round()
                                .clamp(min_w, max_w);
                        }
                    },
                    ResizeTarget::Sidebar => {
                        this.sidebars.set_width(mx - left_pad, workspace_width);
                    }
                    ResizeTarget::Inspector => {
                        let sidebar = this.sidebar_layout(workspace_width);
                        let stage_width = workspace_width - sidebar.map_or(0., |s| s.width);
                        let right_terminal_reserved = if this.domain == DomainTab::Agent
                            && this.dock_open
                            && this.dock_side == TerminalDockSide::Right
                        {
                            let (t_min, t_max) = Self::terminal_dock_width_bounds(stage_width);
                            this.dock_width.clamp(t_min, t_max) + 8.0
                        } else {
                            0.0
                        };
                        let effective_stage = (stage_width - right_terminal_reserved).max(320.0);
                        let tier = RightPanes::tier_for_domain(this.domain);
                        let (min_w, max_w) = tier.bounds_for_stage(effective_stage);
                        this.right_panes.set_width(
                            tier,
                            (domain_right_edge - right_terminal_reserved - mx - 16.0)
                                .round()
                                .clamp(min_w, max_w),
                        );
                    }
                    ResizeTarget::CodeAgentSplit => {
                        let (min_w, max_w) = code_agent_split_bounds(workspace_width);
                        this.right_panes.set_width(
                            RightPaneSize::Conversation,
                            (domain_right_edge - 12.0 - mx - 4.0)
                                .round()
                                .clamp(min_w, max_w),
                        );
                    }
                    ResizeTarget::BotDock => {
                        let (min_w, max_w) =
                            RightPaneSize::Conversation.bounds_for_stage(full_workspace_width);
                        this.right_panes.set_width(
                            RightPaneSize::Conversation,
                            (win_w - right_pad - 12.0 - mx - 6.0)
                                .round()
                                .clamp(min_w, max_w),
                        );
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.is_some() {
                        this.resizing = None;
                        this.terminal_external_resizing
                            .store(false, std::sync::atomic::Ordering::Relaxed);
                        this.terminal.update(cx, |_, cx| cx.notify());
                        this.save_ui_prefs();
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if this.onboarding.visible {
                    if ev.keystroke.key == "f11" {
                        window.toggle_fullscreen();
                    }
                    return;
                }
                if this.active_modal.is_none() && this.domain == DomainTab::Agent
                    && ev.keystroke.modifiers.control && ev.keystroke.key == "`"
                {
                    this.toggle_terminal_dock(window, cx);
                } else if ev.keystroke.key == "f11" {
                    window.toggle_fullscreen();
                } else if ev.keystroke.key == "k"
                    && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
                    && !(this.domain == DomainTab::Code && this.code.read(cx).has_overlay())
                    && !(this.domain == DomainTab::Sql && this.sql.read(cx).has_overlay())
                {
                    this.open_command_palette(window, cx);
                } else if ev.keystroke.key == "escape" && this.active_modal.is_some() {
                    this.close_modal(cx);
                } else if ev.keystroke.key == "escape"
                    && this
                        .sidebar_filter_input
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                {
                    if !this.sidebar_filter_input.read(cx).value().is_empty() {
                        this.sidebar_filter_input.update(cx, |st, cx| {
                            st.set_value("", window, cx);
                        });
                    }
                    window.blur(cx);
                    cx.notify();
                } else if ev.keystroke.key == "escape"
                    && this
                        .main_slot
                        .input
                        .read(cx)
                        .value()
                        .trim_start()
                        .starts_with('/')
                {
                    this.main_slot.input.update(cx, |st, cx| {
                        st.set_value("", window, cx);
                    });
                    cx.notify();
                }
            }))
            .child(self.render_titlebar(window, cx))
            .when(self.onboarding.visible, |d| {
                d.child(self.render_onboarding_view(window, cx))
            })
            .when(!self.onboarding.visible, |d| {
                d.child({
                        let seam_w = 10.0;
                        let paddings = window_paddings(window);
                        let full_workspace_width = f32::from(
                            window.viewport_size().width - paddings.left - paddings.right,
                        );
                        let (bot_min, bot_max) =
                            RightPaneSize::Conversation.bounds_for_stage(full_workspace_width);
                        let bot_dock_w = self.right_panes.conversation.clamp(bot_min, bot_max);
                        let workspace_width = if self.bot_dock_open || self.todo_drawer.open {
                            (full_workspace_width - (bot_dock_w + 12.0)).max(320.0)
                        } else {
                            full_workspace_width
                        };
                        let (code_split_min, code_split_max) =
                            code_agent_split_bounds(workspace_width);
                        let code_split_w = self
                            .right_panes
                            .conversation
                            .clamp(code_split_min, code_split_max);
                        let sidebar_workspace_width = if (self.domain == DomainTab::Code
                            && self.code_agent_split_open)
                            || (self.domain == DomainTab::Vault && self.wiki_ai_open)
                        {
                            (workspace_width - code_split_w - 8.0).max(320.0)
                        } else {
                            workspace_width
                        };
                        let sidebar = self.sidebar_layout(sidebar_workspace_width);
                        let stage_width = workspace_width - sidebar.map_or(0., |s| s.width);
                        let right_terminal_reserved = if self.domain == DomainTab::Agent
                            && self.dock_open
                            && self.dock_side == TerminalDockSide::Right
                        {
                            let (t_min, t_max) = Self::terminal_dock_width_bounds(stage_width);
                            self.dock_width.clamp(t_min, t_max) + 8.0
                        } else {
                            0.0
                        };
                        let inspector_stage_width =
                            (stage_width - right_terminal_reserved).max(320.0);
                        let inspector_tier = RightPanes::tier_for_domain(self.domain);
                        let inspector = InspectorLayout::new(
                            inspector_tier,
                            inspector_stage_width,
                            self.right_panes.width(inspector_tier),
                            self.resizing == Some(ResizeTarget::Inspector),
                        );
                        let show_right_seam = !inspector.overlay && match self.domain {
                            DomainTab::Agent => {
                                self.inspector_open && !(self.dock_open && self.dock_maximized)
                            }
                            DomainTab::Ssh => self.hosts.read(cx).can_resize_details(cx),
                            _ => false,
                        };
                        let right_seam_r =
                            inspector.width + right_terminal_reserved + 16.0 - seam_w / 2.0;
                        let show_right_btn =
                            self.inspector_seam_hovered && self.resizing.is_none();
                        let resizing_inspector = self.resizing == Some(ResizeTarget::Inspector);

                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .pt_2()
                            .overflow_hidden()
                            .flex()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .flex()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .flex()
                                    .child(match self.domain {
                                        DomainTab::Agent => {
                                            let inspector_el = self.inspector_open.then(|| {
                                                self.render_inspector(inspector, cx)
                                                    .into_any_element()
                                            });
                                            div()
                                                .relative()
                                                .flex_1()
                                                .min_w_0()
                                                .h_full()
                                                .flex()
                                                .when_some(sidebar, |d, layout| {
                                                    d.child(self.render_sidebar(layout, window, cx))
                                                })
                                                .child(self.agent_with_terminal(
                                                    inspector_el,
                                                    sidebar.is_some(),
                                                    stage_width,
                                                    window,
                                                    cx,
                                                ))
                                                .into_any_element()
                                        }
                                        DomainTab::Code => {
                                            let agent_split_open = self.code_agent_split_open;
                                            let agent_running = self.is_active_session_running();
                                            let weak_app_for_sessions = cx.entity().downgrade();
                                            let session_loader: crate::views::agent_stage::QuoteSessionLoader =
                                                std::rc::Rc::new(move |cx| {
                                                    weak_app_for_sessions
                                                        .upgrade()
                                                        .map(|app| {
                                                            app.read(cx)
                                                                .build_code_agent_session_options(
                                                                    cx,
                                                                )
                                                        })
                                                        .unwrap_or_default()
                                                });
                                            let split_pane = agent_split_open.then(|| {
                                                div()
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .flex_row()
                                                    .child(self.render_code_agent_split_handle(cx))
                                                    .child(
                                                        crate::ui::island_frame(
                                                            crate::theme::BG_CANVAS,
                                                        )
                                                        .flex_shrink_0()
                                                        .child(self.render_code_agent_split_pane(
                                                            code_split_w,
                                                            cx,
                                                        )),
                                                    )
                                                    .into_any_element()
                                            });
                                            self.code.update(cx, |view, cx| {
                                                view.render_workbench(
                                                    sidebar,
                                                    CodeAgentSplitProps {
                                                        is_open: agent_split_open,
                                                        is_running: agent_running,
                                                        split_width: code_split_w,
                                                        session_loader,
                                                        split_pane,
                                                    },
                                                    window,
                                                    cx,
                                                )
                                                .into_any_element()
                                            })
                                        }
                                        DomainTab::Terminal => div()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .mx_3()
                                            .mb_3()
                                            .flex()
                                            .flex_row()
                                            .child(
                                                crate::ui::island_frame(crate::theme::BG_CANVAS)
                                                    .flex_1()
                                                    .min_w_0()
                                                    .min_h_0()
                                                    .child(self.terminal.clone()),
                                            )
                                            .when(self.terminal_ai_open, |d| {
                                                d.child(self.render_code_agent_split_handle(cx))
                                                    .child(
                                                        crate::ui::island_frame(
                                                            crate::theme::BG_CANVAS,
                                                        )
                                                        .flex_shrink_0()
                                                        .child(
                                                            self.render_terminal_agent_split_pane(
                                                                code_split_w,
                                                                cx,
                                                            ),
                                                        ),
                                                    )
                                            })
                                            .into_any_element(),
                                        DomainTab::Ssh => self.hosts.update(cx, |view, cx| {
                                            view.render_library(sidebar, inspector, workspace_width, window, cx)
                                                .into_any_element()
                                        }),
                                        DomainTab::Sql => self.sql.update(cx, |view, cx| {
                                            view.render_workbench(sidebar, window, cx)
                                                .into_any_element()
                                        }),
                                        DomainTab::Vault => {
                                            let ai_split_pane = self.wiki_ai_open.then(|| {
                                                div()
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .flex_row()
                                                    .child(self.render_code_agent_split_handle(cx))
                                                    .child(
                                                        crate::ui::island_frame(
                                                            crate::theme::BG_CANVAS,
                                                        )
                                                        .flex_shrink_0()
                                                        .child(self.render_wiki_agent_split_pane(
                                                            code_split_w,
                                                            cx,
                                                        )),
                                                    )
                                                    .into_any_element()
                                            });
                                            self.vault.update(cx, |view, cx| {
                                                view.render_workspace(
                                                    sidebar,
                                                    ai_split_pane,
                                                    window,
                                                    cx,
                                                )
                                                .into_any_element()
                                            })
                                        }
                                        DomainTab::Settings => div()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .flex()
                                            .child(self.render_settings_view(sidebar, cx))
                                            .into_any_element(),
                                    }),
                            )
                            .when_some(
                                sidebar.filter(|_| self.can_toggle_sidebar(cx)),
                                |d, layout| d.child(self.render_sidebar_seam(layout, cx)),
                            )
                            .when(show_right_seam, |d| {
                                d.child(
                                    // Unified right seam centered on the inspector's left divider line
                                    div()
                                        .id("inspector-seam-trigger")
                                        .absolute()
                                        .top_0()
                                        .bottom(px(if self.domain == DomainTab::Agent
                                            && self.dock_open
                                            && self.dock_side == TerminalDockSide::Bottom
                                        {
                                            let dock_h = self.dock_height.min(
                                                (f32::from(window.viewport_size().height) - 290.)
                                                    .max(162.),
                                            );
                                            dock_h + 20.0
                                        } else {
                                            12.0
                                        }))
                                        .right(px(right_seam_r))
                                        .w(px(seam_w))
                                        .cursor_col_resize()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.resizing = Some(ResizeTarget::Inspector);
                                                cx.stop_propagation();
                                                cx.notify();
                                            }),
                                        )
                                        .on_hover(cx.listener(|this, hovered, _, cx| {
                                            if this.inspector_seam_hovered != *hovered {
                                                this.inspector_seam_hovered = *hovered;
                                                cx.notify();
                                            }
                                        }))
                                        .when(resizing_inspector, |inner| {
                                            inner.child(
                                                div()
                                                    .w(px(3.0))
                                                    .h(px(40.0))
                                                    .rounded_full()
                                                    .bg(c(ACCENT_BLUE)),
                                            )
                                        })
                                        .when(show_right_btn, |inner| {
                                            inner.child(
                                                div()
                                                    .id("inspector-seam-close-btn")
                                                    .flex_shrink_0()
                                                    .w(px(18.0))
                                                    .h(px(36.0))
                                                    .rounded_md()
                                                    .bg(c(BG_CARD))
                                                    .border_1()
                                                    .border_color(c(BORDER_STRONG))
                                                    .hover(|s| {
                                                        s.bg(c(BG_HOVER))
                                                            .border_color(c(ACCENT_BLUE))
                                                    })
                                                    .cursor_pointer()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .tooltip(tip("收起右侧面板"))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| {
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        match this.domain {
                                                            DomainTab::Ssh => {
                                                                this.hosts.update(cx, |view, cx| {
                                                                    view.close_details(cx)
                                                                });
                                                            }
                                                            _ => {
                                                                this.inspector_open = false;
                                                            }
                                                        }
                                                        this.inspector_seam_hovered = false;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(IconName::ChevronRight, 13.0)
                                                            .text_color(c(TEXT_PRIMARY)),
                                                    ),
                                            )
                                        }),
                                )
                            })
                            )
                            .when(self.bot_dock_open, |d| {
                                d.child(self.render_bot_dock(bot_dock_w, cx))
                            })
                            .when(self.todo_drawer.open, |d| {
                                d.child(self.render_todo_drawer(bot_dock_w, cx))
                            })
                    })
            .when_some(self.toast_message.clone(), |d, msg| {
                d.child(crate::ui::floating_toast_slot(
                    crate::theme::TITLEBAR_HEIGHT + 12.0,
                    crate::ui::floating_toast_card("app-floating-toast", msg, false).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.toast_message = None;
                            cx.notify();
                        }),
                    ),
                ))
            })
            .when_some(self.sidebar_context_menu.clone(), |d, menu| {
                d.child(self.render_sidebar_context_menu(menu, cx))
            })
            .when(self.machine_popover.is_open(), |d| {
                d.child(self.render_machine_load_popover(window, cx))
            })
            .when(self.active_modal.is_some(), |d| {
                d.child(self.render_active_modal(window, cx))
            })
            })
    }
}
