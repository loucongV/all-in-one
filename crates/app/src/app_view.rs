use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aio_agent::{AgentKind, AgentReport, ConfigKey, NativeSessionSummary, RpcId, SlashCommandInfo};
use aio_platform::worktree::RepoKind;
use aio_platform::ExecutionEnv;
use aio_platform::worktree::ChangedFile;
use aio_workbench::{
    PreviewContent, PromptDelivery, PromptDispatchOutcome, QueuedPrompt, SessionStatus,
    SessionViewSnapshot, TimelineItem, UiPrefs, VaultEntry, WIKI_PROJECT_ID, WikiAiTaskKind,
    WorkbenchEvent, WorkbenchService, build_wiki_ai_prompt, format_vault_entry_for_agent,
    format_vault_ref_badge, list_workspace_files,
};
use gpui::{
    AppContext, ClipboardEntry, ClipboardItem, Context, Entity, Focusable, FollowMode,
    InteractiveElement, IntoElement, KeyDownEvent, Keystroke, ListAlignment, ListState,
    MouseButton, MouseMoveEvent, ParentElement, Render, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_base::input::{LineDecoration, LineDecorationCollection, LineDecorationProvider};
use gpui_component::input::{EditorState, InputEvent, InputState, Position, TextareaState};
use gpui_component::{window_corner_radii, window_paddings};

use crate::theme::{
    ACCENT_BLUE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE,
    CODE_AGENT_SPLIT_MIN_WIDTH, CODE_AGENT_SPLIT_WIDTH, INSPECTOR_MAX_WIDTH, INSPECTOR_MIN_WIDTH,
    INSPECTOR_WIDTH, IconName, RAIL_WIDTH, SIDEBAR_MIN_WIDTH, TEXT_PRIMARY, c, icon, tip,
};
use crate::views::agent_stage::{
    AtMentionSuggestion, PendingContextRef, build_at_mention_suggestions,
    format_database_for_agent, format_host_for_agent,
};
use crate::views::code::{
    CodeAgentSessionOption, CodeAgentSplitProps, CodeKeyOutcome, CodeSnippetRef,
    CodeWorkbenchEvent, CodeWorkbenchView, EditorPane, compose_prompt_with_code_refs,
};
use crate::views::commands::CommandDialog;
use crate::views::hosts::{Connect, CredentialsChanged, HostsView};
use crate::views::modals::vault_picker::VaultPickerContext;
use crate::views::modals::ListSelection;
use crate::views::shortcuts::ShortcutCategory;
use crate::views::sql::{SqlKeyOutcome, SqlWorkbenchView};
use crate::views::terminal::{TerminalEvent, TerminalView};
use crate::views::vault::{VaultEvent, VaultView};
use crate::views::workspace_sidebar::{InspectorLayout, Sidebars};

/// Cached derived metadata for a rendered `AssistantMessage` so streaming updates
/// and scrolling never re-parse Markdown CJK emphasis, shell code fences, interactive
/// choice cards, or image paths for unchanged historical messages.
#[derive(Clone)]
pub struct CachedReplyMeta {
    pub text_len: usize,
    pub inline_images: Vec<String>,
    pub shell_blocks: Vec<String>,
    pub normalized_markdown: String,
    pub interactive_prompt: Option<crate::views::agent_stage::InteractiveChoicePrompt>,
    pub interactive_markdown: Option<String>,
}

/// Tracks the last synced virtualized timeline shape so `ListState` only splices newly
/// added/removed blocks or re-measures the exact changed rows instead of resetting scroll state.
#[derive(Default)]
pub struct TimelineListSync {
    pub session_id: String,
    pub timeline_revision: u64,
    pub is_running: bool,
    pub blocks: std::rc::Rc<Vec<crate::views::agent_stage::TimelineBlock>>,
    pub running_status_text: Option<String>,
    pub block_fingerprints: Vec<u64>,
}

#[derive(Clone)]
pub struct AtMentionsMemo {
    pub session_id: Option<String>,
    pub project_id: Option<String>,
    pub query: String,
    pub files_len: usize,
    pub revision: u64,
    pub items: Vec<AtMentionSuggestion>,
}

/// Retained `TextViewState` for a virtualized timeline block so `ListState` can track async
/// Markdown/HTML parsing readiness (`> 4KB` replies) via `set_item_measurement_readiness`
/// and never cache a transient 0-height measurement during upward scrolling.
pub struct CachedTimelineTextView {
    pub key: String,
    pub text: String,
    pub state: Entity<gpui_component::text::TextViewState>,
    pub was_parsing: std::rc::Rc<std::cell::Cell<bool>>,
    pub _obs: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainTab {
    Agent,
    Code,
    Terminal,
    Ssh,
    Sql,
    Vault,
    Settings,
}

impl DomainTab {
    /// Whether the Agent composer can receive keystrokes in this domain.
    pub fn accepts_agent_composer(
        self,
        code_split_open: bool,
        wiki_ai_open: bool,
        composer_focused: bool,
    ) -> bool {
        self == Self::Agent
            || (self == Self::Code && code_split_open)
            || (self == Self::Vault && wiki_ai_open && composer_focused)
    }

    /// Whether the global bottom status bar is shown in this domain.
    pub fn has_status_bar(self) -> bool {
        matches!(self, Self::Agent | Self::Settings)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Agent,
    Terminal,
    Appearance,
    Shortcuts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTab {
    Telemetry,
    Preview,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeTarget {
    Sidebar,
    Inspector,
    Terminal,
    CodeAgentSplit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    AddProject,
    NewSession { project_id: String },
    ImportNative { project_id: String },
    CommandPalette,
    Shortcuts,
    Usage,
    Mcp,
    AttachImage,
    ImagePreview {
        host_path: PathBuf,
        title: String,
        display_path: String,
        zoom_percent: u16,
    },
    CliPicker,
    SessionAction { sid: String, dialog: CommandDialog },
    RenameProject { project_id: String },
    RenameSession { session_id: String },
    ConfirmDeleteProject { project_id: String },
    ConfirmDeleteSession {
        session_id: String,
        has_worktree: bool,
    },
    VaultPicker,
    ConfirmProdVaultForAgent {
        entry: Box<VaultEntry>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalErrorField {
    ProjectName,
    ProjectPath,
    WorktreeRepos,
    RenameValue,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalError {
    pub field: ModalErrorField,
    pub message: String,
}

struct PreviewHighlightProvider {
    range: std::sync::Arc<std::sync::RwLock<Option<(u32, u32)>>>,
}

impl LineDecorationProvider for PreviewHighlightProvider {
    fn line_decorations(
        &self,
        rows: std::ops::Range<usize>,
        _cx: &gpui::App,
    ) -> Vec<LineDecoration> {
        let Ok(guard) = self.range.read() else {
            return Vec::new();
        };
        let Some((start_1based, end_1based)) = *guard else {
            return Vec::new();
        };
        let lo = start_1based.saturating_sub(1) as usize;
        let hi = end_1based.saturating_sub(1).max(lo as u32) as usize;
        let start = rows.start.max(lo);
        let end = rows.end.min(hi.saturating_add(1));
        (start..end)
            .map(|row| LineDecoration::new(row).with_background(crate::theme::c(0x203452)))
            .collect()
    }
}

/// Parses a file link or path with an optional `#L468`, `#L468-L485`, `#468-485`, `:468`,
/// `:468-485`, or `:468:12` line reference into `(clean_path, Option<(start_1based, end_1based)>)`.
pub fn parse_preview_target(raw: &str) -> (String, Option<(u32, u32)>) {
    let trimmed = raw.trim();
    let without_scheme = if let Some(rest) = trimmed.strip_prefix("file://") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            &rest[1..]
        } else {
            rest
        }
    } else {
        trimmed
    };

    if let Some((path_part, frag)) = without_scheme.split_once('#') {
        if let Some(range) = parse_line_range_token(frag) {
            return (path_part.to_owned(), Some(range));
        }
        return (path_part.to_owned(), None);
    }

    let min_colon_idx = if without_scheme.as_bytes().get(1) == Some(&b':') {
        2
    } else {
        0
    };
    if let Some(colon_pos) = without_scheme.rfind(':')
        && colon_pos >= min_colon_idx
    {
        let tail = &without_scheme[colon_pos + 1..];
        let head = &without_scheme[..colon_pos];
        if let Some(range) = parse_line_range_token(tail) {
            if range.0 == range.1
                && let Some(prev_colon) = head.rfind(':')
                && prev_colon >= min_colon_idx
                && let Some((ln, _)) = parse_line_range_token(&head[prev_colon + 1..])
            {
                return (head[..prev_colon].to_owned(), Some((ln, ln)));
            }
            return (head.to_owned(), Some(range));
        }
    }

    (without_scheme.to_owned(), None)
}

fn parse_line_range_token(raw: &str) -> Option<(u32, u32)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let parse_one = |part: &str| -> Option<u32> {
        let digits = part
            .trim()
            .strip_prefix('L')
            .or_else(|| part.trim().strip_prefix('l'))
            .unwrap_or(part.trim());
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u32>().ok().filter(|&n| n > 0)
    };
    if let Some((a, b)) = s.split_once('-') {
        let start = parse_one(a)?;
        let end = parse_one(b)?.max(start);
        Some((start, end))
    } else {
        let line = parse_one(s)?;
        Some((line, line))
    }
}

pub struct AioApp {
    pub service: Arc<WorkbenchService>,
    pub domain: DomainTab,
    pub code: Entity<CodeWorkbenchView>,
    pub sql: Entity<SqlWorkbenchView>,
    pub vault: Entity<VaultView>,
    pub hosts: Entity<HostsView>,
    pub terminal: Entity<TerminalView>,
    pub terminal_prefs: aio_terminal::TerminalSettings,
    pub ui_font_size: Option<u8>,
    pub last_auto_ui_font_size: Option<u8>,
    pub settings_section: SettingsSection,
    pub dock_open: bool,
    pub dock_height: f32,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
    pub expanded_projects: HashSet<String>,

    pub composer: Entity<TextareaState>,
    composer_history: ComposerHistoryState,
    pub project_path_input: Entity<InputState>,
    pub project_name_input: Entity<InputState>,
    pub session_title_input: Entity<InputState>,
    pub worktree_branch_input: Entity<InputState>,
    pub worktree_base_ref_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    pub shortcuts_search_input: Entity<InputState>,
    pub shortcuts_category: ShortcutCategory,
    pub rename_input: Entity<InputState>,
    pub feedback_input: Entity<InputState>,
    pub command_busy: HashSet<String>,
    pub side_parents: HashMap<String, String>,
    _subscriptions: Vec<Subscription>,

    pub sidebars: Sidebars,
    pub show_archived_sessions: bool,
    pub sidebar_context_menu: Option<crate::views::sidebar::SidebarContextMenu>,
    pub active_modal: Option<ActiveModal>,
    pub modal_error: Option<ModalError>,
    pub new_project_env: ExecutionEnv,
    pub show_hidden_dirs: bool,
    pub project_browse_entries: Vec<(String, String, RepoKind)>,
    pub project_browse_loading: bool,
    project_browse_seq: u64,
    pub wsl_distros: Vec<String>,
    pub use_worktree_for_new: bool,
    pub reuse_worktree_for_new: Option<(String, String)>,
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
    pub native_sessions: Vec<NativeSessionSummary>,
    pub native_loading: bool,
    pub session_agent: AgentKind,
    native_query: u64,
    pub editor: crate::views::settings::AgentEditor,
    pub creating_session: bool,

    pub pending_images: Vec<String>,
    pub pending_code_refs: Vec<CodeSnippetRef>,
    pub pending_vault_refs: Vec<VaultEntry>,
    pub pending_context_refs: Vec<PendingContextRef>,
    pub vault_picker_ctx: VaultPickerContext,
    pub code_agent_split_open: bool,
    pub code_split_awaiting_session: bool,
    pub code_agent_split_width: f32,
    pub wiki_ai_open: bool,
    pub wiki_session_id: Option<String>,
    pub wiki_composer_mode: Option<WikiAiTaskKind>,
    wiki_root_pref: Option<String>,
    pub agent_last_project_id: Option<String>,
    pub agent_last_session_id: Option<String>,
    pub image_browse_dir: String,
    pub image_browse_entries: Vec<(String, String, bool)>,
    image_browse_seq: u64,
    pub cached_mono_fonts: Vec<(String, String)>,
    pub at_file_cache: Option<(String, Vec<String>)>,
    at_file_cache_inflight_cwd: Option<String>,
    at_file_cache_seq: u64,
    at_mentions_revision: u64,
    at_mentions_cache: std::cell::RefCell<Option<AtMentionsMemo>>,

    pub expanded_thoughts: HashSet<String>,
    pub expanded_tools: HashSet<String>,
    pub expanded_tool_groups: HashSet<String>,
    /// Draft selections for multi-question interactive choice prompts (`"{session_id}:{idx}"` -> option number per question).
    pub pending_choice_selections: HashMap<String, Vec<Option<usize>>>,
    pub slash_selection: ListSelection,
    /// Virtualized variable-height list for the Agent conversation timeline so long-context
    /// sessions only lay out and paint visible viewport blocks (+ overdraw).
    pub timeline_list_state: ListState,
    pub timeline_list_sync: std::cell::RefCell<TimelineListSync>,
    pub timeline_text_views:
        std::rc::Rc<std::cell::RefCell<HashMap<usize, CachedTimelineTextView>>>,
    pub timeline_show_scroll_to_bottom: bool,
    /// Memoizes existence checks for inline image paths referenced inside Markdown replies
    /// so `render()` does not repeat `stat` syscalls on every paint frame.
    pub inline_image_exists: std::cell::RefCell<HashMap<String, bool>>,
    /// Memoizes parsed shell blocks and inline image paths per `(message_id, text_len)`
    /// so streaming `MessageDelta` updates avoid re-scanning historical replies.
    pub assistant_reply_cache: std::cell::RefCell<HashMap<String, CachedReplyMeta>>,

    pub inspector_open: bool,
    pub inspector_width: f32,
    pub inspector_seam_hovered: bool,
    pub resizing: Option<ResizeTarget>,
    pub inspector_tab: InspectorTab,
    pub preview: Option<PreviewContent>,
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
        let terminal = cx.new(|cx| {
            TerminalView::new(prefs.terminal.clone(), service.clone(), window, cx)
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
        let saved_inspector_width = prefs
            .inspector_width
            .map(|w| w.clamp(INSPECTOR_MIN_WIDTH, INSPECTOR_MAX_WIDTH))
            .unwrap_or(INSPECTOR_WIDTH);
        let saved_code_agent_split_width = prefs
            .code_agent_split_width
            .map(|w| w.clamp(CODE_AGENT_SPLIT_MIN_WIDTH, 960.0))
            .unwrap_or(CODE_AGENT_SPLIT_WIDTH);

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 7)
                .submit_on_enter(true)
                .placeholder("输入任务、/ 命令或 @ 引用主机/数据库/凭据/文件，Enter 发送 · Shift+Enter 换行")
        });
        let project_path_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("/home/user/repo")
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
            InputState::new(window, cx).placeholder("搜索会话或快速操作...")
        });
        let shortcuts_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索快捷键名称、说明或按键...")
        });
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入新名称"));

        let sub_composer = cx.subscribe_in(
            &composer,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    if !this.composer_history.applying {
                        this.composer_history.reset();
                    }
                    this.slash_selection.reset();
                    if this.active_at_query(cx).is_some() {
                        this.ensure_at_file_cache(cx);
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { shift: false, .. } => {
                    this.submit_prompt(window, cx);
                }
                _ => {}
            },
        );
        let sub_project_path = cx.subscribe_in(
            &project_path_input,
            window,
            |this, _state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.modal_error = None;
                    this.refresh_project_browse_entries(cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.confirm_add_project(window, cx);
                }
                _ => {}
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
            |_this, _state, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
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

        // Discover WSL distros asynchronously for the Add Workspace modal
        let svc_wsl = Arc::clone(&service);
        cx.spawn(async move |this, cx| {
            let rt = svc_wsl.runtime().clone();
            let distros = rt
                .spawn(async move { ExecutionEnv::discover_wsl_distros().await })
                .await
                .unwrap_or_default();
            if !distros.is_empty() {
                let _ = this.update(cx, |app, cx| {
                    app.wsl_distros = distros;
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
        })
        .detach();

        let mut rx = service.subscribe();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let mut saw_any = false;
                let mut vault_changed = false;
                let mut sessions_changed = false;
                let mut updated_sessions: HashSet<String> = HashSet::new();
                let mut auto_switched: Vec<(String, AgentKind, usize, bool)> = Vec::new();
                let mut closed = false;
                loop {
                    match rx.try_recv() {
                        Ok(ev) => {
                            saw_any = true;
                            match ev {
                                WorkbenchEvent::SessionUpdated { session_id } => {
                                    updated_sessions.insert(session_id);
                                }
                                WorkbenchEvent::SessionsChanged => {
                                    sessions_changed = true;
                                }
                                WorkbenchEvent::AgentAutoSwitched {
                                    session_id,
                                    to,
                                    inherited_turns,
                                    fallback,
                                } => {
                                    sessions_changed = true;
                                    updated_sessions.insert(session_id.clone());
                                    auto_switched.push((session_id, to, inherited_turns, fallback));
                                }
                                WorkbenchEvent::VaultChanged => {
                                    vault_changed = true;
                                }
                                _ => {}
                            }
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {
                            saw_any = true;
                            sessions_changed = true;
                        }
                        Err(tokio::sync::broadcast::error::TryRecvError::Empty) => break,
                        Err(tokio::sync::broadcast::error::TryRecvError::Closed) => {
                            closed = true;
                            break;
                        }
                    }
                }
                if saw_any {
                    let _ = this.update_in(cx, |app, window, cx| {
                        if vault_changed || sessions_changed {
                            app.at_mentions_revision = app.at_mentions_revision.wrapping_add(1);
                        }
                        if vault_changed {
                            app.vault.update(cx, |v, cx| v.reload(cx));
                        }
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
                        let wiki_settled = updated_sessions.iter().any(|sid| {
                            app.service.session_record(sid).is_some_and(|r| {
                                r.project_id == WIKI_PROJECT_ID && r.status == SessionStatus::Idle
                            })
                        });
                        if wiki_settled {
                            app.vault.update(cx, |v, cx| v.reload_wiki(cx));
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
                                app.refresh_changed_files(cx);
                                app.code.update(cx, |view, cx| {
                                    view.sync_open_buffers_from_disk(window, cx);
                                    view.sync_project_index_changes();
                                });
                            }
                        }
                        cx.notify();
                    });
                }
                if closed {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(24))
                    .await;
            }
        })
        .detach();

        let timeline_text_views: std::rc::Rc<
            std::cell::RefCell<HashMap<usize, CachedTimelineTextView>>,
        > = std::rc::Rc::new(std::cell::RefCell::new(HashMap::new()));
        let timeline_list_state = {
            // Use `ListAlignment::Top` + `FollowMode::Tail` (matching GPUI's follow-tail contract):
            // short conversations start naturally at the top, long conversations follow the tail
            // until the user scrolls up, and shrinking/collapsing tail items never clears
            // `scroll_anchor` back to bottom.
            let state = ListState::new(0, ListAlignment::Top, px(1200.0));
            state.set_follow_mode(FollowMode::Tail);
            let tv_ready = std::rc::Rc::clone(&timeline_text_views);
            state.set_item_measurement_readiness(move |block_ix, cx| {
                tv_ready
                    .borrow()
                    .get(&block_ix)
                    .is_none_or(|entry| !entry.state.read(cx).is_parsing())
            });
            let weak_app = cx.entity().downgrade();
            state.set_scroll_handler(move |ev, _window, cx| {
                // Never borrow `app.timeline_list_state` inside `scroll_handler` — GPUI
                // invokes this callback while holding `RefCell::borrow_mut()` on `ListState`.
                let show = !ev.is_following_tail;
                let _ = weak_app.update(cx, |app, cx| {
                    if app.timeline_show_scroll_to_bottom != show {
                        app.timeline_show_scroll_to_bottom = show;
                        cx.notify();
                    }
                });
            });
            state
        };

        let saved_wiki_ai_open = prefs.wiki_ai_open.unwrap_or(true);
        let saved_wiki_root_pref = prefs.wiki_root.clone();
        let initial_wiki_session_id = service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived)
            .map(|s| s.id);
        let initial_agent_project_id = selected_project_id.clone();
        let initial_agent_session_id = selected_session_id.clone();
        let session_agent = service.agent_settings().default;
        let mut app = Self {
            editor: crate::views::settings::AgentEditor::new(session_agent, window, cx),
            session_agent,
            creating_session: false,
            native_query: 0,
            service,
            domain: DomainTab::Agent,
            code,
            sql,
            vault,
            terminal,
            hosts,
            terminal_prefs: prefs.terminal,
            ui_font_size: prefs.ui_font_size,
            last_auto_ui_font_size: None,
            settings_section: SettingsSection::Agent,
            dock_open: false,
            dock_height: 278.,
            selected_project_id,
            selected_session_id,
            expanded_projects,
            composer,
            composer_history: ComposerHistoryState::default(),
            project_path_input,
            project_name_input,
            session_title_input,
            worktree_branch_input,
            worktree_base_ref_input,
            search_input,
            shortcuts_search_input,
            shortcuts_category: ShortcutCategory::All,
            rename_input,
            feedback_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("描述你遇到的问题或建议")),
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
                sub_project_path,
                sub_project_name,
                sub_worktree_base_ref,
                sub_search,
                sub_shortcuts_search,
                sub_rename,
                sub_keys,
            ],
            sidebars,
            show_archived_sessions: false,
            sidebar_context_menu: None,
            active_modal: None,
            modal_error: None,
            new_project_env: ExecutionEnv::Local,
            show_hidden_dirs: false,
            project_browse_entries: Vec::new(),
            project_browse_loading: false,
            project_browse_seq: 0,
            wsl_distros: Vec::new(),
            use_worktree_for_new: false,
            reuse_worktree_for_new: None,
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
            native_sessions: Vec::new(),
            native_loading: false,
            pending_images: Vec::new(),
            pending_code_refs: Vec::new(),
            pending_vault_refs: Vec::new(),
            pending_context_refs: Vec::new(),
            vault_picker_ctx: VaultPickerContext::General,
            code_agent_split_open: false,
            code_split_awaiting_session: false,
            code_agent_split_width: saved_code_agent_split_width,
            wiki_ai_open: saved_wiki_ai_open,
            wiki_session_id: initial_wiki_session_id,
            wiki_composer_mode: None,
            wiki_root_pref: saved_wiki_root_pref,
            agent_last_project_id: initial_agent_project_id,
            agent_last_session_id: initial_agent_session_id,
            image_browse_dir: dirs::home_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".to_string()),
            image_browse_entries: Vec::new(),
            image_browse_seq: 0,
            cached_mono_fonts: crate::views::terminal::collect_mono_fonts(cx),
            at_file_cache: None,
            at_file_cache_inflight_cwd: None,
            at_file_cache_seq: 0,
            at_mentions_revision: 0,
            at_mentions_cache: std::cell::RefCell::new(None),
            expanded_thoughts: HashSet::new(),
            expanded_tools: HashSet::new(),
            expanded_tool_groups: HashSet::new(),
            pending_choice_selections: HashMap::new(),
            slash_selection: ListSelection::new(),
            timeline_list_state,
            timeline_list_sync: std::cell::RefCell::new(TimelineListSync::default()),
            timeline_text_views,
            timeline_show_scroll_to_bottom: false,
            inline_image_exists: std::cell::RefCell::new(HashMap::new()),
            assistant_reply_cache: std::cell::RefCell::new(HashMap::new()),
            inspector_open: false,
            inspector_width: saved_inspector_width,
            inspector_seam_hovered: false,
            resizing: None,
            inspector_tab: InspectorTab::Telemetry,
            preview: None,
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

        app.refresh_current_agent(false);
        if let Some(sid) = app.selected_session_id.clone() {
            app.timeline_list_state.scroll_to_end();
            app.connect_session(sid, cx);
            app.refresh_changed_files(cx);
            app.refresh_multi_worktree_status(cx);
        }
        app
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
        self.editor.close_picker();
        self.active_modal = None;
        self.modal_error = None;
        cx.notify();
    }

    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::CommandPalette);
        self.search_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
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
        self.refresh_current_agent(true);
        self.modal_error = None;
        self.active_modal = Some(ActiveModal::Usage);
        cx.notify();
    }

    pub fn open_mcp_modal(&mut self, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.refresh_current_agent(true);
        self.active_modal = Some(ActiveModal::Mcp);
        cx.notify();
    }

    pub fn open_attach_image_modal(&mut self, cx: &mut Context<Self>) {
        let project = self
            .current_snapshot()
            .and_then(|s| self.service.get_project(&s.record.project_id))
            .or_else(|| {
                self.selected_project_id
                    .as_deref()
                    .and_then(|pid| self.service.get_project(pid))
            });
        let raw_start = self
            .current_snapshot()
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
        self.refresh_image_browse_entries(cx);
        cx.notify();
    }

    /// Resolves a stored image/attachment path to a host `PathBuf` without filesystem syscalls,
    /// safe to call during every render frame.
    pub fn resolve_attachment_host_path(&self, raw_path: &str) -> PathBuf {
        resolve_attachment_host_path_for_env(&self.current_project_env(), raw_path)
    }

    pub fn open_image_preview(&mut self, path: String, cx: &mut Context<Self>) {
        let host_path = self.resolve_attachment_host_path(&path);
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

    pub fn refresh_project_browse_entries(&mut self, cx: &mut Context<Self>) {
        self.project_browse_seq = self.project_browse_seq.wrapping_add(1);
        let seq = self.project_browse_seq;
        let env = self.new_project_env.clone();
        let dir = self.project_path_input.read(cx).value().to_string();
        let include_hidden = self.show_hidden_dirs;
        self.project_browse_loading = true;
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let entries = runtime
                .spawn_blocking(move || {
                    crate::views::dir_browser::list_subdirectories(&env, &dir, include_hidden)
                        .into_iter()
                        .map(|d| (d.name, d.env_path, d.repo_kind))
                        .collect()
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |app, cx| {
                if app.project_browse_seq == seq {
                    app.project_browse_entries = entries;
                    app.project_browse_loading = false;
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
        if !self.pending_images.contains(&path) {
            self.pending_images.push(path);
        }
        self.active_modal = None;
        self.show_toast("已添加图片附件", cx);
    }

    pub fn remove_pending_image(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.pending_images.len() {
            self.pending_images.remove(idx);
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

    pub fn remove_pending_vault_ref(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.pending_vault_refs.len() {
            self.pending_vault_refs.remove(idx);
            cx.notify();
        }
    }

    pub fn clear_pending_vault_refs(&mut self, cx: &mut Context<Self>) {
        if !self.pending_vault_refs.is_empty() {
            self.pending_vault_refs.clear();
            cx.notify();
        }
    }

    pub fn is_active_session_running(&self) -> bool {
        self.selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_status(sid))
            .is_some_and(|status| {
                matches!(
                    status,
                    SessionStatus::Running
                        | SessionStatus::Connecting
                        | SessionStatus::WaitingPermission
                )
            })
    }

    pub fn matching_project_id_for_code_workspace(&self, cx: &gpui::App) -> Option<String> {
        let ws_root = self.code.read(cx).active_workspace_root()?;
        let ws_norm = normalize_path_for_match(&ws_root);
        let projects = self.service.list_projects();
        let proj_envs: HashMap<String, ExecutionEnv> = projects
            .iter()
            .map(|p| (p.id.clone(), p.env.clone()))
            .collect();
        // Match Worktree sessions directly so a Worktree opened in Code Workbench still
        // resolves back to its parent project for quoting & split session grouping.
        for sess in self.service.list_sessions(None) {
            let env = proj_envs
                .get(&sess.project_id)
                .cloned()
                .unwrap_or(ExecutionEnv::Local);
            let sess_norm = normalize_path_for_match(&env.to_host_path(&sess.cwd));
            if sess_norm == ws_norm || ws_norm.starts_with(&format!("{sess_norm}/")) {
                return Some(sess.project_id);
            }
        }
        // Prefer exact match first, then parent/child containment.
        let mut best: Option<(u8, String)> = None;
        for proj in projects {
            let host = proj.env.to_host_path(&proj.root_path);
            let proj_norm = normalize_path_for_match(&host);
            let rank = if proj_norm == ws_norm {
                Some(0)
            } else if ws_norm.starts_with(&format!("{proj_norm}/"))
                || proj_norm.starts_with(&format!("{ws_norm}/"))
            {
                Some(1)
            } else {
                None
            };
            if let Some(r) = rank
                && best.as_ref().is_none_or(|(br, _)| r < *br)
            {
                best = Some((r, proj.id));
            }
        }
        best.map(|(_, id)| id)
    }

    pub fn build_code_agent_session_options(&self, cx: &gpui::App) -> Vec<CodeAgentSessionOption> {
        let matching_pid = self.matching_project_id_for_code_workspace(cx);
        let active_sid = self.selected_session_id.as_deref();
        let project_names: HashMap<String, String> = self
            .service
            .list_projects()
            .into_iter()
            .map(|p| (p.id, p.name))
            .collect();

        self.service
            .list_sessions(None)
            .into_iter()
            .filter(|s| !s.archived)
            .map(|s| CodeAgentSessionOption {
                matches_workspace: matching_pid.as_deref() == Some(s.project_id.as_str()),
                is_active: active_sid == Some(s.id.as_str()),
                project_name: project_names
                    .get(&s.project_id)
                    .cloned()
                    .unwrap_or_default(),
                agent_name: s.agent_kind.name(),
                status: s.status,
                id: s.id,
                title: s.title,
            })
            .collect()
    }

    fn push_pending_code_ref(&mut self, snippet: CodeSnippetRef) -> String {
        let label = snippet.chip_label();
        if let Some(existing) = self
            .pending_code_refs
            .iter_mut()
            .find(|r| r.same_range(&snippet))
        {
            *existing = snippet;
        } else {
            self.pending_code_refs.push(snippet);
        }
        label
    }

    pub fn toggle_code_agent_split(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code_agent_split_open = !self.code_agent_split_open;
        if self.code_agent_split_open {
            if self.current_snapshot().is_none() {
                self.code_split_awaiting_session = true;
            } else if !self.code_split_awaiting_session {
                self.scroll_timeline_to_bottom(cx);
                self.focus_composer(window, cx);
            }
        } else {
            self.code.update(cx, |view, cx| {
                view.focus_active_editor(window, cx);
            });
        }
        cx.notify();
    }

    pub fn quote_code_to_session(
        &mut self,
        snippet: CodeSnippetRef,
        session_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        let session_title = self
            .service
            .session_snapshot(&session_id)
            .map(|s| s.record.title)
            .unwrap_or_else(|| "目标会话".to_string());
        self.select_session(session_id, cx);
        self.code_split_awaiting_session = false;
        self.code_agent_split_open = true;
        self.scroll_timeline_to_bottom(cx);
        self.focus_composer(window, cx);
        self.show_toast(format!("已引用 {label} 到「{session_title}」"), cx);
    }

    pub fn quote_code_to_new_session(
        &mut self,
        snippet: CodeSnippetRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        self.code_agent_split_open = true;
        self.code_split_awaiting_session = true;
        self.open_new_session_modal_for_code_split(window, cx);
        self.show_toast(format!("已暂存引用 {label}，新建会话后自动带入"), cx);
    }

    /// Jumps from an Agent session to the Code Workbench, opening or focusing the session's
    /// exact workspace directory or Worktree (and optionally opening a specific file & line).
    pub fn open_session_in_code(
        &mut self,
        session_id: &str,
        file_and_line: Option<(String, Option<u32>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.service.session_snapshot(session_id) else {
            self.show_toast("未找到对应会话", cx);
            return;
        };
        let project = self.service.get_project(&snap.record.project_id);
        let env = project
            .as_ref()
            .map(|p| p.env.clone())
            .unwrap_or(ExecutionEnv::Local);
        let project_name = project
            .as_ref()
            .map(|p| p.name.trim().to_owned())
            .filter(|n| !n.is_empty());
        let is_wt = snap.record.worktree_branch.is_some();
        let preferred_name = match (project_name, snap.record.worktree_branch.as_deref()) {
            (Some(pname), Some(branch)) => Some(format!("{pname} · {branch}")),
            (None, Some(branch)) => Some(branch.to_owned()),
            (Some(pname), None) => Some(pname),
            (None, None) => None,
        };
        let host_dir = env.to_host_path(&snap.record.cwd);
        let open_result = self.code.update(cx, |view, cx| {
            view.open_or_select_workspace_path(host_dir, preferred_name, window, cx)
        });
        let ws_name = match open_result {
            Ok(name) => name,
            Err(err) => {
                self.show_toast(format!("无法打开工作区目录：{err}"), cx);
                return;
            }
        };

        self.selected_project_id = Some(snap.record.project_id.clone());
        if self.selected_session_id.as_deref() != Some(session_id) {
            self.select_session(session_id.to_owned(), cx);
        }
        self.code_split_awaiting_session = false;

        if let Some((raw_file, start_line)) = file_and_line {
            let resolved_str = if is_absolute_any_os_path(&raw_file) {
                raw_file
            } else {
                join_env_path(&snap.record.cwd, &raw_file)
            };
            let host_file = resolve_attachment_host_path_for_env(&env, &resolved_str);
            let target_pos = start_line.map(|line| (line.saturating_sub(1), 0));
            self.code.update(cx, |view, cx| {
                view.open_file(host_file, EditorPane::Primary, target_pos, true, window, cx);
            });
        }

        if self.domain != DomainTab::Code {
            self.select_domain(DomainTab::Code, window, cx);
        }
        let kind_label = if is_wt { "Worktree" } else { "工作区" };
        self.show_toast(format!("已打开 {kind_label}：{ws_name}"), cx);
    }

    /// Jumps from a registered project workspace in the sidebar directly into the Code Workbench.
    pub fn open_project_in_code(
        &mut self,
        project_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.service.get_project(project_id) else {
            self.show_toast("未找到对应工作区", cx);
            return;
        };
        let host_dir = project.env.to_host_path(&project.root_path);
        let preferred_name = (!project.name.trim().is_empty()).then(|| project.name.clone());
        let open_result = self.code.update(cx, |view, cx| {
            view.open_or_select_workspace_path(host_dir, preferred_name, window, cx)
        });
        match open_result {
            Ok(ws_name) => {
                self.selected_project_id = Some(project.id);
                if self.domain != DomainTab::Code {
                    self.select_domain(DomainTab::Code, window, cx);
                }
                self.show_toast(format!("已打开工作区：{ws_name}"), cx);
            }
            Err(err) => {
                self.show_toast(format!("无法打开工作区目录：{err}"), cx);
            }
        }
    }

    /// Invoked by `Ctrl+L` or editor context menu when no specific session was clicked:
    /// if a session is already visibly open in the right split pane, quotes into it;
    /// otherwise opens the explicit session picker in the split pane instead of auto-selecting.
    pub fn quote_code_prompt_session(
        &mut self,
        snippet: CodeSnippetRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self.push_pending_code_ref(snippet);
        if self.code_agent_split_open
            && !self.code_split_awaiting_session
            && self.current_snapshot().is_some()
        {
            self.scroll_timeline_to_bottom(cx);
            self.focus_composer(window, cx);
            self.show_toast(format!("已引用 {label} 到当前分屏会话"), cx);
        } else {
            self.code_agent_split_open = true;
            self.code_split_awaiting_session = true;
            self.show_toast(format!("已暂存 {label}，请选择目标会话"), cx);
        }
    }

    pub fn open_new_session_modal_for_code_split(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(pid) = self
            .matching_project_id_for_code_workspace(cx)
            .or_else(|| self.selected_project_id.clone())
        {
            self.open_new_session_modal(pid, window, cx);
        } else {
            self.open_add_project_modal(window, cx);
        }
    }

    fn render_code_agent_split_handle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.resizing == Some(ResizeTarget::CodeAgentSplit);
        div()
            .id("code-agent-split-handle")
            .w(px(4.0))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .bg(if active {
                c(ACCENT_BLUE)
            } else {
                c(BG_CHROME)
            })
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .hover(|s| s.bg(c(ACCENT_BLUE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.resizing = Some(ResizeTarget::CodeAgentSplit);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    pub fn paste_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else {
            return false;
        };
        for entry in item.entries() {
            if let ClipboardEntry::Image(img) = entry {
                let raw_bytes = img.bytes().to_vec();
                let seq_hint = self.pending_images.len();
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
                            app.pending_images.push(path);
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
        self.new_project_env = env;
        self.active_modal = Some(ActiveModal::AddProject);
        self.project_path_input.update(cx, |st, cx| {
            st.set_value(start_dir, window, cx);
        });
        self.project_name_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.refresh_project_browse_entries(cx);
        cx.notify();
    }

    pub fn select_new_project_env(
        &mut self,
        env: ExecutionEnv,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.new_project_env == env {
            return;
        }
        self.new_project_env = env.clone();
        self.modal_error = None;
        let fallback = crate::views::dir_browser::initial_env_browse_dir(&env);
        self.set_browse_dir(fallback, window, cx);
        if env.is_wsl() {
            self.browse_home_dir(window, cx);
        }
    }

    pub fn set_browse_dir(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_error = None;
        self.project_path_input.update(cx, |st, cx| {
            st.set_value(path, window, cx);
        });
        self.refresh_project_browse_entries(cx);
        cx.notify();
    }

    pub fn browse_home_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.new_project_env.clone();
        if !env.is_wsl() {
            let home = dirs::home_dir()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".to_string());
            self.set_browse_dir(home, window, cx);
            return;
        }
        let runtime = self.service.runtime().clone();
        let target_env = env.clone();
        cx.spawn_in(window, async move |this, cx| {
            let home = runtime
                .spawn(async move { target_env.home_directory().await })
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or_else(|| "/home".to_string());
            let _ = this.update_in(cx, |view, window, cx| {
                if view.new_project_env == env {
                    view.set_browse_dir(home, window, cx);
                }
            });
        })
        .detach();
    }

    pub fn browse_parent_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cur = self.project_path_input.read(cx).value().to_string();
        let fallback = if self.new_project_env.is_wsl() {
            "/".to_string()
        } else {
            cur.trim().to_string()
        };
        let parent = self
            .new_project_env
            .parent_directory(cur.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        self.set_browse_dir(parent, window, cx);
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
        self.reuse_worktree_for_new = None;
        self.worktree_fetch_remote = false;
        self.worktree_base_refs.clear();
        self.worktree_base_collapsed_groups.clear();
        self.session_agent = self.service.agent_settings().default;
        for kind in self.service.agent_settings().enabled() {
            self.service
                .refresh_agent(kind, Some(project_id.clone()), false);
        }
        let pid_refs = project_id.clone();
        self.active_modal = Some(ActiveModal::NewSession { project_id });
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
        let path = self.project_path_input.read(cx).value().trim().to_string();
        if path.is_empty() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectPath,
                message: "请选择或输入项目目录".to_string(),
            });
            cx.notify();
            return;
        }
        if matches!(self.new_project_env, ExecutionEnv::Local) && !Path::new(&path).is_dir() {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::ProjectPath,
                message: "目录不存在或不是有效文件夹".to_string(),
            });
            cx.notify();
            return;
        }

        match self
            .service
            .add_project(name, path, self.new_project_env.clone())
        {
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
        let reuse_wt = self.reuse_worktree_for_new.clone();
        let worktree_opts = aio_platform::worktree::WorktreeCreateOptions {
            base_ref: (!base_ref_raw.is_empty()).then_some(base_ref_raw),
            fetch_remote: self.worktree_fetch_remote,
            reuse_worktree: reuse_wt.clone(),
        };
        let use_wt = self.use_worktree_for_new;
        let mut selected_repos: Vec<String> = self.selected_worktree_repos.iter().cloned().collect();
        selected_repos.sort();

        if use_wt
            && reuse_wt.is_none()
            && matches!(
                self.service.project_repo_kind(&project_id),
                aio_platform::worktree::RepoKind::MultiRepo(_)
            )
            && selected_repos.is_empty()
        {
            self.modal_error = Some(ModalError {
                field: ModalErrorField::WorktreeRepos,
                message: "请至少勾选一个子仓库".to_string(),
            });
            cx.notify();
            return;
        }

        let svc = Arc::clone(&self.service);
        self.modal_error = None;
        if self.creating_session {
            return;
        }
        self.creating_session = true;
        cx.notify();
        let kind = self.session_agent;
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let pid_inner = project_id.clone();
            let handle = rt.spawn(async move {
                let rec = svc
                    .create_session_with_options(
                        &pid_inner,
                        kind,
                        title,
                        use_wt,
                        branch,
                        selected_repos,
                        worktree_opts,
                    )
                    .await?;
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
                    let _ = this.update(cx, |app, cx| {
                        app.active_modal = None;
                        app.modal_error = None;
                        if !(app.domain == DomainTab::Code && app.code_agent_split_open) {
                            app.domain = DomainTab::Agent;
                        }
                        app.selected_project_id = Some(project_id);
                        app.dock_open = false;
                        app.selected_session_id = Some(rec.id);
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
                self.active_modal = None;
                self.modal_error = None;
                if !(self.domain == DomainTab::Code && self.code_agent_split_open) {
                    self.domain = DomainTab::Agent;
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
                self.dock_open = false;
                self.selected_project_id = self
                    .service
                    .list_projects()
                    .into_iter()
                    .next()
                    .map(|p| p.id);
                self.selected_session_id = self
                    .selected_project_id
                    .as_deref()
                    .and_then(|pid| self.service.list_sessions(Some(pid)).into_iter().next())
                    .map(|s| s.id);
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
            inspector_width: Some(self.inspector_width),
            code_agent_split_width: Some(self.code_agent_split_width),
            ui_font_size: self.ui_font_size,
            selected_project_id: saved_project_id,
            selected_session_id: saved_session_id,
        });
    }

    pub fn enter_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() != Some(WIKI_PROJECT_ID) {
            self.agent_last_project_id = self.selected_project_id.clone();
            self.agent_last_session_id = self.selected_session_id.clone();
        }
        let _ = self.service.ensure_wiki_project();
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.at_file_cache = None;

        let target_sid = self
            .wiki_session_id
            .clone()
            .filter(|sid| {
                self.service.session_snapshot(sid).is_some_and(|s| {
                    s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
                })
            })
            .or_else(|| {
                self.service
                    .list_sessions(Some(WIKI_PROJECT_ID))
                    .into_iter()
                    .find(|s| !s.archived)
                    .map(|s| s.id)
            })
            .or_else(|| self.service.create_wiki_session(None, None).ok().map(|r| r.id));

        self.wiki_session_id = target_sid.clone();
        self.selected_session_id = target_sid.clone();
        self.dock_open = false;
        self.refresh_current_agent(false);
        if let Some(sid) = target_sid {
            self.scroll_timeline_to_bottom(cx);
            self.connect_session(sid, cx);
        }
    }

    pub fn leave_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() == Some(WIKI_PROJECT_ID) {
            self.wiki_session_id = self.selected_session_id.clone();
        }
        self.wiki_composer_mode = None;
        self.at_file_cache = None;
        self.selected_project_id = self.agent_last_project_id.clone();
        self.selected_session_id = self.agent_last_session_id.clone();
        self.refresh_current_agent(false);
        cx.notify();
    }

    pub fn set_wiki_ai_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.wiki_ai_open != open {
            self.wiki_ai_open = open;
            self.save_ui_prefs();
            cx.notify();
        }
    }

    pub fn select_wiki_session(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wiki_session_id = Some(sid.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.selected_session_id = Some(sid.clone());
        self.scroll_timeline_to_bottom(cx);
        self.refresh_current_agent(false);
        self.connect_session(sid, cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn create_wiki_session(
        &mut self,
        agent_kind: Option<AgentKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.service.create_wiki_session(agent_kind, None) {
            Ok(rec) => {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.selected_session_id = Some(rec.id.clone());
                self.scroll_timeline_to_bottom(cx);
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
                self.focus_composer(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("新建知识库会话失败：{err}"), cx);
            }
        }
    }

    pub fn delete_wiki_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let remaining_next = self
            .service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived && s.id != sid)
            .map(|s| s.id);
        if self.wiki_session_id.as_deref() == Some(sid.as_str()) {
            self.wiki_session_id = remaining_next.clone();
        }
        if self.selected_session_id.as_deref() == Some(sid.as_str()) {
            self.selected_session_id = remaining_next.clone();
            self.refresh_current_agent(false);
            if let Some(next_id) = remaining_next {
                self.scroll_timeline_to_bottom(cx);
                self.connect_session(next_id, cx);
            }
        }
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let _ = rt
                .spawn(async move { svc.remove_session(&sid, false).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.show_toast("已删除知识库会话", cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn toggle_wiki_composer_mode(
        &mut self,
        kind: WikiAiTaskKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wiki_composer_mode == Some(kind) {
            self.wiki_composer_mode = None;
        } else {
            self.wiki_composer_mode = Some(kind);
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn handle_wiki_root_changed(&mut self, cx: &mut Context<Self>) {
        self.wiki_root_pref = self.service.load_ui_prefs().wiki_root;
        self.at_file_cache = None;
        self.at_file_cache_inflight_cwd = None;
        if self.domain == DomainTab::Vault {
            let _ = self.service.ensure_wiki_project();
            // Create a fresh session pointing at the new wiki_root directory so the CLI cwd matches.
            if let Ok(rec) = self.service.create_wiki_session(None, None) {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.selected_session_id = Some(rec.id.clone());
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
            }
        }
        cx.notify();
    }

    fn vault_secret_titles(&self) -> Vec<String> {
        self.service
            .list_vault_entries()
            .into_iter()
            .filter(|e| e.kind == aio_workbench::VaultEntryKind::Secret)
            .map(|e| e.title)
            .collect()
    }

    pub fn trigger_wiki_ingest(
        &mut self,
        raw_paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.wiki_ai_open {
            self.wiki_ai_open = true;
            self.save_ui_prefs();
        }
        let sid = match self.ensure_active_wiki_session(cx) {
            Some(sid) => sid,
            None => {
                self.show_toast("请先在设置中启用至少一个 AI Agent", cx);
                return;
            }
        };
        let secret_titles = self.vault_secret_titles();
        let display_text = if raw_paths.is_empty() {
            "整理收件箱".to_owned()
        } else {
            format!("整理收件箱：{}", raw_paths.join("、"))
        };
        let wire_text = build_wiki_ai_prompt(
            WikiAiTaskKind::Ingest,
            "",
            &raw_paths,
            &secret_titles,
        );
        self.banner_message = None;
        let outcome = self.service.spawn_send_prompt_masked(
            sid,
            display_text,
            wire_text,
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom(cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn ensure_active_wiki_session(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let existing = self.selected_session_id.clone().filter(|sid| {
            self.service.session_snapshot(sid).is_some_and(|s| {
                s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
            })
        });
        if let Some(sid) = existing {
            return Some(sid);
        }
        let rec = self.service.create_wiki_session(None, None).ok()?;
        self.wiki_session_id = Some(rec.id.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.selected_session_id = Some(rec.id.clone());
        self.refresh_current_agent(false);
        self.connect_session(rec.id.clone(), cx);
        Some(rec.id)
    }

    pub fn effective_ui_font_size(&self, cx: &gpui::App) -> u8 {
        self.ui_font_size
            .map(|v| v.clamp(crate::theme::UI_FONT_SIZE_MIN, crate::theme::UI_FONT_SIZE_MAX))
            .or(self.last_auto_ui_font_size)
            .unwrap_or_else(|| {
                cx.primary_display()
                    .map(|d| {
                        crate::theme::recommended_ui_font_size(f32::from(d.bounds().size.width))
                    })
                    .unwrap_or(crate::theme::UI_FONT_SIZE_DEFAULT)
            })
    }

    pub fn set_ui_font_size(&mut self, size: Option<u8>, cx: &mut Context<Self>) {
        self.ui_font_size = size
            .map(|v| v.clamp(crate::theme::UI_FONT_SIZE_MIN, crate::theme::UI_FONT_SIZE_MAX));
        if self.ui_font_size.is_none() {
            self.last_auto_ui_font_size = None;
        }
        let applied = self.effective_ui_font_size(cx);
        crate::theme::apply_ui_font_size(applied, cx);
        self.save_ui_prefs();
        let pct = ((f32::from(applied) / f32::from(crate::theme::UI_FONT_SIZE_DEFAULT)) * 100.0)
            .round() as u32;
        if self.ui_font_size.is_none() {
            self.show_toast(format!("已恢复分辨率自适应字号 · {applied}px ({pct}%)"), cx);
        } else {
            self.show_toast(format!("界面字号 · {applied}px ({pct}%)"), cx);
        }
    }

    pub fn step_ui_font_size(&mut self, delta: i8, cx: &mut Context<Self>) {
        let cur = self.effective_ui_font_size(cx) as i16;
        let next = (cur + i16::from(delta)).clamp(
            i16::from(crate::theme::UI_FONT_SIZE_MIN),
            i16::from(crate::theme::UI_FONT_SIZE_MAX),
        ) as u8;
        self.set_ui_font_size(Some(next), cx);
    }

    pub fn scroll_timeline_to_bottom(&mut self, cx: &mut Context<Self>) {
        self.timeline_list_state.set_follow_mode(FollowMode::Tail);
        self.timeline_list_state.scroll_to_end();
        self.timeline_show_scroll_to_bottom = false;
        cx.notify();
    }

    pub fn select_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let changed = self.selected_session_id.as_ref() != Some(&sid);
        if changed {
            self.dock_open = false;
        }
        self.selected_session_id = Some(sid.clone());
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

    pub fn toggle_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        if self.inspector_open && self.inspector_tab == tab {
            self.inspector_open = false;
        } else {
            self.inspector_open = true;
            self.inspector_tab = tab;
            if tab == InspectorTab::Changes {
                self.refresh_changed_files(cx);
            }
        }
        cx.notify();
    }

    pub fn open_inspector_tab(&mut self, tab: InspectorTab, cx: &mut Context<Self>) {
        self.inspector_open = true;
        self.inspector_tab = tab;
        if tab == InspectorTab::Changes {
            self.refresh_changed_files(cx);
        }
        cx.notify();
    }

    pub fn connect_session(&mut self, session_id: String, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        self.service.runtime().spawn(async move {
            let _ = svc.ensure_connected(&session_id).await;
        });
        cx.notify();
    }

    pub fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_prompt_with_delivery(PromptDelivery::QueueIfBusy, window, cx);
    }

    /// `Alt+M` live steer / interject: injects the current draft (or next queued prompt when the
    /// composer is empty) directly into the running turn without waiting for completion.
    pub fn submit_steer_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty()
            && self.pending_images.is_empty()
            && self.pending_code_refs.is_empty()
            && self.pending_vault_refs.is_empty()
            && self.pending_context_refs.is_empty()
        {
            let Some(sid) = self.selected_session_id.clone() else {
                return;
            };
            if let Some(outcome) = self.service.steer_next_queued_prompt(&sid) {
                self.notify_prompt_dispatch_outcome(outcome, cx);
                self.scroll_timeline_to_bottom(cx);
            }
            return;
        }
        self.submit_prompt_with_delivery(PromptDelivery::SteerImmediate, window, cx);
    }

    fn submit_prompt_with_delivery(
        &mut self,
        delivery: PromptDelivery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.composer.read(cx).value().trim().to_string();
        let is_wiki_domain = self.domain == DomainTab::Vault;
        let has_wiki_pill = is_wiki_domain && self.wiki_composer_mode.is_some();
        if text.is_empty()
            && self.pending_images.is_empty()
            && self.pending_code_refs.is_empty()
            && self.pending_vault_refs.is_empty()
            && self.pending_context_refs.is_empty()
            && !has_wiki_pill
        {
            return;
        }
        // Intercept ephemeral UI meta-commands so they never pollute chat history
        if !has_wiki_pill
            && self.pending_code_refs.is_empty()
            && self.pending_vault_refs.is_empty()
            && self.pending_context_refs.is_empty()
            && self.try_run_meta_command(&text, window, cx)
        {
            return;
        }
        let sid = if is_wiki_domain {
            match self.ensure_active_wiki_session(cx) {
                Some(sid) => sid,
                None => {
                    self.banner_message =
                        Some("请先在设置中启用至少一个 AI Agent 再管理知识库".to_string());
                    cx.notify();
                    return;
                }
            }
        } else {
            match self.selected_session_id.clone() {
                Some(sid) => sid,
                None => {
                    self.banner_message = Some("请先新建或选择一个会话".to_string());
                    cx.notify();
                    return;
                }
            }
        };
        if self.command_busy.contains(&sid) {
            self.show_toast("请等待当前指令完成", cx);
            return;
        }
        if !self.service.agent_settings().is_enabled(self.current_scope().0) {
            self.banner_message = Some("当前 Agent 已停用，请在设置中启用后再发送".into());
            cx.notify();
            return;
        }
        let images = std::mem::take(&mut self.pending_images);
        let code_refs = std::mem::take(&mut self.pending_code_refs);
        let vault_refs = std::mem::take(&mut self.pending_vault_refs);
        let context_refs = std::mem::take(&mut self.pending_context_refs);
        let wiki_mode = if is_wiki_domain {
            self.wiki_composer_mode.take()
        } else {
            None
        };
        let has_extra_refs =
            !images.is_empty() || !vault_refs.is_empty() || !context_refs.is_empty();
        let display_text = if is_wiki_domain {
            match wiki_mode {
                Some(kind) if text.is_empty() => kind.label_zh().to_owned(),
                Some(kind) => format!("{}：{text}", kind.label_zh()),
                None => compose_prompt_with_code_refs(&code_refs, &text, has_extra_refs),
            }
        } else {
            compose_prompt_with_code_refs(&code_refs, &text, has_extra_refs)
        };
        let mut vault_badges = Vec::with_capacity(vault_refs.len() + context_refs.len());
        let mut wire_blocks = Vec::with_capacity(vault_refs.len() + context_refs.len() + 1);
        let mut referenced_session_ids = Vec::new();
        for entry in &vault_refs {
            let secret = self.service.load_vault_secret(&entry.id).ok().flatten();
            wire_blocks.push(format_vault_entry_for_agent(entry, secret.as_ref()));
            vault_badges.push(format_vault_ref_badge(entry));
            self.service.record_vault_use(&entry.id);
        }
        if !context_refs.is_empty() {
            let all_hosts = self.service.load_hosts().unwrap_or_default();
            for ctx_ref in &context_refs {
                vault_badges.push(ctx_ref.masked_badge());
                match ctx_ref {
                    PendingContextRef::Session(sess) => {
                        if !referenced_session_ids.iter().any(|id| id == &sess.id) {
                            referenced_session_ids.push(sess.id.clone());
                        }
                    }
                    PendingContextRef::Host(host) => {
                        let secret = aio_platform::ssh::read_secret(host).ok().flatten();
                        wire_blocks.push(format_host_for_agent(
                            host,
                            secret.as_ref().map(|s| s.as_str()),
                        ));
                    }
                    PendingContextRef::Database(db) => {
                        let password = self.sql.read(cx).load_source_password(&db.id);
                        let linked_host = db
                            .ssh_host_id
                            .and_then(|hid| all_hosts.iter().find(|h| h.id == hid));
                        let linked_secret = linked_host
                            .and_then(|h| aio_platform::ssh::read_secret(h).ok().flatten());
                        let linked = linked_host.map(|h| {
                            (h, linked_secret.as_ref().map(|s| s.as_str()))
                        });
                        wire_blocks.push(format_database_for_agent(
                            db,
                            password.as_deref(),
                            linked,
                        ));
                    }
                }
            }
        }
        let main_wire_body = if is_wiki_domain {
            let secret_titles = self.vault_secret_titles();
            build_wiki_ai_prompt(
                wiki_mode.unwrap_or(WikiAiTaskKind::Custom),
                &text,
                &[],
                &secret_titles,
            )
        } else {
            display_text.clone()
        };
        if !main_wire_body.is_empty() {
            wire_blocks.push(main_wire_body);
        }
        let wire_text = if wire_blocks.is_empty() {
            display_text.clone()
        } else {
            wire_blocks.join("\n\n")
        };
        self.composer_history.reset();
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.banner_message = None;
        let outcome = self.service.spawn_send_prompt_with_sessions(
            sid,
            display_text,
            wire_text,
            vault_badges,
            referenced_session_ids,
            images,
            delivery,
        );
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom(cx);
    }

    fn notify_prompt_dispatch_outcome(
        &mut self,
        outcome: PromptDispatchOutcome,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            PromptDispatchOutcome::Sent => {}
            PromptDispatchOutcome::Steered => {
                self.show_toast("已立即插话到当前执行轮次", cx);
            }
            PromptDispatchOutcome::Queued => {
                self.show_toast("已加入待发送队列（Alt+M 可立即插话）", cx);
            }
            PromptDispatchOutcome::PrioritizedInQueue => {
                self.show_toast("当前 Agent 暂不支持运行中直接插话，已置顶待发送队列", cx);
            }
        }
    }

    /// Sends a clicked interactive multiple-choice option directly to the active session.
    pub fn submit_quick_choice(
        &mut self,
        choice_text: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = choice_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        if self.command_busy.contains(&sid) {
            self.show_toast("请等待当前指令完成", cx);
            return;
        }
        self.banner_message = None;
        let queued = self
            .service
            .spawn_send_prompt(sid, trimmed.to_owned(), Vec::new());
        if queued {
            self.show_toast("已加入待发送队列，当前轮次完成后自动发送", cx);
        }
        self.scroll_timeline_to_bottom(cx);
    }

    pub fn select_multi_choice_option(
        &mut self,
        key: String,
        question_count: usize,
        q_idx: usize,
        option_number: usize,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .pending_choice_selections
            .entry(key)
            .or_insert_with(|| vec![None; question_count]);
        if entry.len() != question_count {
            entry.resize(question_count, None);
        }
        if q_idx < entry.len() {
            entry[q_idx] = Some(option_number);
        }
        cx.notify();
    }

    pub fn select_all_recommended_choices(
        &mut self,
        key: String,
        recommended: Vec<Option<usize>>,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .pending_choice_selections
            .entry(key)
            .or_insert_with(|| vec![None; recommended.len()]);
        if entry.len() != recommended.len() {
            entry.resize(recommended.len(), None);
        }
        for (slot, rec) in entry.iter_mut().zip(recommended) {
            if let Some(num) = rec {
                *slot = Some(num);
            }
        }
        cx.notify();
    }

    pub fn submit_multi_choice_answers(
        &mut self,
        key: &str,
        questions: &[(String, Vec<(usize, String)>)],
        cx: &mut Context<Self>,
    ) {
        let selections = self
            .pending_choice_selections
            .get(key)
            .cloned()
            .unwrap_or_else(|| vec![None; questions.len()]);
        let unanswered: Vec<usize> = (0..questions.len())
            .filter(|&i| selections.get(i).copied().flatten().is_none())
            .map(|i| i + 1)
            .collect();
        if !unanswered.is_empty() {
            let list = unanswered
                .iter()
                .map(|n| format!("Q{n}"))
                .collect::<Vec<_>>()
                .join("、");
            self.show_toast(format!("请先完成所有问题的选择（未选：{list}）"), cx);
            return;
        }

        let mut lines = Vec::with_capacity(questions.len());
        for (i, (_prompt, options)) in questions.iter().enumerate() {
            if let Some(chosen_num) = selections.get(i).copied().flatten()
                && let Some((_, label)) = options.iter().find(|(n, _)| *n == chosen_num)
            {
                lines.push(format!("A{}: [{}] {}", i + 1, chosen_num, label));
            }
        }
        if lines.is_empty() {
            return;
        }
        self.pending_choice_selections.remove(key);
        self.submit_quick_choice(lines.join("\n"), cx);
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |st, cx| {
            st.focus(window, cx);
        });
    }

    fn try_run_meta_command(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let cmd = raw.trim().to_ascii_lowercase();
        if !cmd.starts_with('/') {
            return false;
        }
        if !self.pending_images.is_empty()
            && (is_ui_meta_command(&cmd[1..])
                || (!self.current_agent_actions().is_empty()
                    && crate::views::commands::split_command(raw).is_some()))
        {
            self.show_toast("请移除附件后再执行指令", cx);
            return true;
        }
        match cmd.as_str() {
            "/usage" => {
                self.clear_composer_after_meta(window, cx);
                self.open_usage_modal(cx);
                true
            }
            "/mcp" => {
                self.clear_composer_after_meta(window, cx);
                self.open_mcp_modal(cx);
                true
            }
            "/diff" => {
                self.clear_composer_after_meta(window, cx);
                self.open_inspector_tab(InspectorTab::Changes, cx);
                true
            }
            "/new" => {
                self.clear_composer_after_meta(window, cx);
                self.open_new_session_modal_for_current(window, cx);
                true
            }
            _ => self.try_agent_command(raw, window, cx),
        }
    }

    pub(crate) fn clear_composer_after_meta(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_history.reset();
        self.slash_selection.reset();
        self.composer.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
    }

    pub fn cancel_current_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.cancel_turn(sid)
        {
            self.banner_message = Some(format!("中断失败: {err}"));
            cx.notify();
        }
    }

    pub fn respond_permission(
        &mut self,
        request_id: RpcId,
        option_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(sid) = &self.selected_session_id
            && let Err(err) = self.service.respond_permission(sid, request_id, &option_id)
        {
            self.banner_message = Some(format!("发送审批结果失败: {err}"));
            cx.notify();
        }
    }

    pub fn set_config(&mut self, config_id: ConfigKey, value: String, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        if config_id == ConfigKey::Mode
            && self
                .service
                .provider(self.current_scope().0)
                .full_access_mode()
                == Some(value.as_str())
        {
            self.active_modal = Some(ActiveModal::SessionAction {
                sid,
                dialog: CommandDialog::FullAccess(value),
            });
        } else {
            self.service.spawn_set_config_option(sid, config_id, value);
        }
        cx.notify();
    }

    pub fn apply_slash_command(
        &mut self,
        cmd_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = command_text(cmd_name);
        if self.try_run_meta_command(&full, window, cx) {
            return;
        }
        self.complete_slash_command(full, window, cx);
    }

    fn complete_slash_command(&mut self, full: String, window: &mut Window, cx: &mut Context<Self>) {
        self.slash_selection.reset();
        let text = format!("{full} ");
        self.composer.update(cx, |st, cx| {
            st.set_value(text, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    /// Returns filtered, relevance-sorted slash commands when composer starts with `/<prefix>`.
    pub fn current_slash_suggestions(&self, cx: &Context<Self>) -> Vec<SlashCommandInfo> {
        // 历史翻页回显期间不弹补全菜单，避免回显到 `/cmd` 时截走后续 ↑/↓ 翻页按键。
        if self.composer_history.is_browsing() {
            return Vec::new();
        }
        let draft = self.composer.read(cx).value().to_string();
        let Some(prefix) = draft
            .trim_start()
            .strip_prefix('/')
            .filter(|rest| !rest.contains(char::is_whitespace))
        else {
            return Vec::new();
        };

        let q = prefix.to_lowercase();
        let mut source = default_meta_commands();
        let session_meta = self.selected_session_id.as_deref().and_then(|sid| {
            self.service
                .with_session(sid, |s| (s.config.fast_mode, s.commands.clone()))
        });
        let fast = session_meta
            .as_ref()
            .is_some_and(|(fast_mode, _)| *fast_mode == Some(true));
        source.extend(crate::views::commands::agent_actions(
            self.current_agent_actions(),
            fast,
        ));
        if self
            .selected_session_id
            .as_ref()
            .is_some_and(|sid| self.side_parents.contains_key(sid))
        {
            source.push(SlashCommandInfo {
                name: "back".into(),
                description: "返回原会话".into(),
            });
        }
        let mut seen: HashSet<String> = source.iter().map(|c| c.name.to_lowercase()).collect();
        let agent_cmds = session_meta.map(|(_, cmds)| cmds).unwrap_or_default();
        let agent_cmds = agent_cmds.into_iter().chain(self.current_report().commands);
        for cmd in agent_cmds {
            if seen.insert(cmd.name.to_lowercase()) {
                source.push(cmd);
            }
        }

        let mut matches: Vec<(u8, SlashCommandInfo)> = source
            .into_iter()
            .filter_map(|cmd| {
                let name_l = cmd.name.to_lowercase();
                if q.is_empty() || name_l.starts_with(&q) {
                    Some((0, cmd))
                } else if name_l.contains(&q) {
                    Some((1, cmd))
                } else if cmd.description.to_lowercase().contains(&q) {
                    Some((2, cmd))
                } else {
                    None
                }
            })
            .collect();

        matches.sort_by_key(|(rank, cmd)| (*rank, !cmd.name.eq_ignore_ascii_case(&q)));
        matches.into_iter().map(|(_, cmd)| cmd).collect()
    }

    /// Extracts trailing `@<query>` token at the end of composer text for file autocomplete.
    pub fn active_at_query(&self, cx: &Context<Self>) -> Option<(usize, String)> {
        if self.composer_history.is_browsing() {
            return None;
        }
        let draft = self.composer.read(cx).value().to_string();
        let at_pos = draft.rfind('@')?;
        if at_pos > 0 {
            let prev = draft[..at_pos].chars().next_back()?;
            if !prev.is_whitespace() {
                return None;
            }
        }
        let query = &draft[at_pos + 1..];
        if query.contains(char::is_whitespace) {
            return None;
        }
        Some((at_pos, query.to_string()))
    }

    /// Populates the `@` workspace file list off the UI thread so typing `@` never blocks GPUI.
    pub fn ensure_at_file_cache(&mut self, cx: &mut Context<Self>) {
        let Some(cwd) = self
            .selected_session_id
            .as_deref()
            .and_then(|sid| self.service.session_record(sid))
            .map(|r| r.cwd)
            .or_else(|| {
                self.selected_project_id
                    .as_deref()
                    .and_then(|pid| self.service.get_project(pid))
                    .map(|p| p.root_path)
            })
        else {
            return;
        };
        let already_cached = self
            .at_file_cache
            .as_ref()
            .is_some_and(|(cached_cwd, _)| cached_cwd == &cwd);
        let already_inflight = self.at_file_cache_inflight_cwd.as_deref() == Some(cwd.as_str());
        if already_cached || already_inflight {
            return;
        }
        self.at_file_cache_inflight_cwd = Some(cwd.clone());
        self.at_file_cache_seq = self.at_file_cache_seq.wrapping_add(1);
        let seq = self.at_file_cache_seq;
        let rt = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let cwd_walk = cwd.clone();
            let files = rt
                .spawn_blocking(move || list_workspace_files(&cwd_walk, 1200))
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |app, cx| {
                if app.at_file_cache_seq == seq {
                    app.at_file_cache = Some((cwd, files));
                    app.at_file_cache_inflight_cwd = None;
                    app.at_mentions_revision = app.at_mentions_revision.wrapping_add(1);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn remove_pending_context_ref(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.pending_context_refs.len() {
            self.pending_context_refs.remove(idx);
            cx.notify();
        }
    }

    pub fn clear_pending_context_refs(&mut self, cx: &mut Context<Self>) {
        if !self.pending_context_refs.is_empty() {
            self.pending_context_refs.clear();
            cx.notify();
        }
    }

    pub fn insert_at_trigger(
        &mut self,
        trigger: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_at_file_cache(cx);
        self.slash_selection.reset();
        self.composer.update(cx, |st, cx| {
            let cur = st.value().to_string();
            let next = if cur.is_empty() || cur.ends_with(char::is_whitespace) {
                format!("{cur}{trigger}")
            } else {
                format!("{cur} {trigger}")
            };
            st.set_value(next, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub fn current_at_mentions(&self, cx: &Context<Self>) -> Vec<AtMentionSuggestion> {
        let Some((_, query)) = self.active_at_query(cx) else {
            return Vec::new();
        };
        let files = self
            .at_file_cache
            .as_ref()
            .map(|(_, f)| f.as_slice())
            .unwrap_or(&[]);
        if let Some(memo) = self.at_mentions_cache.borrow().as_ref()
            && memo.session_id == self.selected_session_id
            && memo.project_id == self.selected_project_id
            && memo.query == query
            && memo.files_len == files.len()
            && memo.revision == self.at_mentions_revision
        {
            return memo.items.clone();
        }
        let hosts = self.service.load_hosts().unwrap_or_default();
        let dbs = self.sql.read(cx).list_mention_targets();
        let secrets = self.service.list_vault_entries();
        let sessions = self
            .service
            .list_mentionable_sessions(self.selected_session_id.as_deref());
        let items = build_at_mention_suggestions(
            &query,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            self.selected_project_id.as_deref(),
            files,
        );
        *self.at_mentions_cache.borrow_mut() = Some(AtMentionsMemo {
            session_id: self.selected_session_id.clone(),
            project_id: self.selected_project_id.clone(),
            query,
            files_len: files.len(),
            revision: self.at_mentions_revision,
            items: items.clone(),
        });
        items
    }

    pub fn apply_at_mention(
        &mut self,
        item: &AtMentionSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.composer.read(cx).value().to_string();
        match item {
            AtMentionSuggestion::Session(sess) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query(cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Session(sess.clone());
                if !self
                    .pending_context_refs
                    .iter()
                    .any(|existing| existing.same_target(&target))
                {
                    self.pending_context_refs.push(target);
                }
                self.slash_selection.reset();
                self.composer.update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!(
                        "已挂载会话「{}」（{} 轮，发送时自动注入上下文）",
                        sess.title, sess.turn_count
                    ),
                    cx,
                );
            }
            AtMentionSuggestion::File(rel_path) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query(cx) {
                    format!("{}@{} ", &draft[..at_pos], rel_path)
                } else {
                    format!("{draft}@{rel_path} ")
                };
                self.slash_selection.reset();
                self.composer.update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
            }
            AtMentionSuggestion::Host(host) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query(cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Host(host.clone());
                if !self
                    .pending_context_refs
                    .iter()
                    .any(|existing| existing.same_target(&target))
                {
                    self.pending_context_refs.push(target);
                }
                self.slash_selection.reset();
                self.composer.update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!("已挂载主机「{}」（发送时提供连接信息与凭据，记录脱敏）", host.name),
                    cx,
                );
            }
            AtMentionSuggestion::Database(db) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query(cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Database(db.clone());
                if !self
                    .pending_context_refs
                    .iter()
                    .any(|existing| existing.same_target(&target))
                {
                    self.pending_context_refs.push(target);
                }
                self.slash_selection.reset();
                self.composer.update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!("已挂载数据库「{}」（发送时提供连接信息与凭据，记录脱敏）", db.name),
                    cx,
                );
            }
            AtMentionSuggestion::Secret(entry) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query(cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                self.slash_selection.reset();
                self.composer.update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.attach_vault_entry_to_agent(entry.clone(), window, cx);
            }
        }
        cx.notify();
    }

    /// Handles `/` slash menu, `@` file menu, and `Ctrl+V` clipboard image paste before Textarea keybindings.
    pub fn handle_composer_keystroke(
        &mut self,
        keystroke: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Global Ctrl+Shift+K opens/toggles the Quick Vault Picker from ANY domain (including focused terminals).
        if keystroke.key == "escape" && self.sidebar_context_menu.is_some() {
            self.sidebar_context_menu = None;
            cx.notify();
            return true;
        }
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && keystroke.key.eq_ignore_ascii_case("k")
        {
            if matches!(self.active_modal, Some(ActiveModal::VaultPicker)) {
                self.close_modal(cx);
            } else {
                self.open_vault_picker(window, cx);
            }
            return true;
        }
        if matches!(
            self.active_modal,
            Some(ActiveModal::VaultPicker | ActiveModal::ConfirmProdVaultForAgent { .. })
        ) {
            if keystroke.key == "escape" {
                if matches!(self.active_modal, Some(ActiveModal::VaultPicker))
                    && self.vault.read(cx).is_editing_secret()
                {
                    self.vault.update(cx, |v, cx| v.cancel_secret_editing(cx));
                } else {
                    self.close_modal(cx);
                }
                return true;
            }
            if matches!(self.active_modal, Some(ActiveModal::VaultPicker))
                && !self.vault.read(cx).is_editing_secret()
            {
                if keystroke.key == "up" {
                    self.vault.update(cx, |v, cx| v.move_secret_selection(-1, cx));
                    return true;
                }
                if keystroke.key == "down" {
                    self.vault.update(cx, |v, cx| v.move_secret_selection(1, cx));
                    return true;
                }
                if keystroke.key == "enter" {
                    let ctx = self.vault_picker_ctx;
                    self.vault.update(cx, |v, cx| v.confirm_secret_primary(ctx, cx));
                    return true;
                }
            }
            return false;
        }
        // Global Ctrl+/ toggles the Keyboard Shortcuts preview modal from any domain,
        // except when a Code editor has focus (where Ctrl+/ toggles line comments like IDEA).
        let code_editor_wants_comment = self.domain == DomainTab::Code
            && self.active_modal.is_none()
            && self.code.read(cx).has_editor_focus(window, cx);
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
            && keystroke.key == "/"
            && !code_editor_wants_comment
        {
            self.open_shortcuts_modal(window, cx);
            return true;
        }
        if matches!(
            self.active_modal,
            Some(ActiveModal::Shortcuts | ActiveModal::ImagePreview { .. })
        ) && keystroke.key == "escape"
        {
            self.close_modal(cx);
            return true;
        }
        if matches!(self.active_modal, Some(ActiveModal::ImagePreview { .. })) {
            match keystroke.key.as_str() {
                "+" | "=" => {
                    self.adjust_image_preview_zoom(25, false, cx);
                    return true;
                }
                "-" => {
                    self.adjust_image_preview_zoom(-25, false, cx);
                    return true;
                }
                "0" => {
                    self.adjust_image_preview_zoom(0, true, cx);
                    return true;
                }
                _ => {}
            }
        }
        if (self.domain == DomainTab::Terminal || (self.domain == DomainTab::Agent && self.dock_open))
            && self.terminal.read(cx).has_focus(window, cx)
        {
            return false;
        }
        if self.domain == DomainTab::Code && self.active_modal.is_none() {
            let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
            let alt = keystroke.modifiers.alt;
            let shift = keystroke.modifiers.shift;
            if alt && !ctrl && !shift && keystroke.key == "7" {
                self.toggle_code_agent_split(window, cx);
                return true;
            }
            let agent_composer_focused = self.code_agent_split_open
                && self.composer.read(cx).focus_handle(cx).is_focused(window);
            if !agent_composer_focused {
                // Allow copying dragged text inside the right-side Agent timeline when the Code editor
                // does not hold focus.
                if self.code_agent_split_open
                    && ctrl
                    && !alt
                    && !shift
                    && keystroke.key == "c"
                    && !self.code.read(cx).has_editor_focus(window, cx)
                    && gpui_base::TextSelection::has_selection(window, cx)
                {
                    let text = gpui_base::TextSelection::selected_text(window, cx)
                        .trim()
                        .to_string();
                    if !text.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        self.show_toast("已复制选中内容".to_string(), cx);
                        return true;
                    }
                }
                let outcome = self
                    .code
                    .update(cx, |view, cx| view.handle_keystroke(keystroke, window, cx));
                return match outcome {
                    CodeKeyOutcome::ToggleSidebar => {
                        if self.resizing.is_none() && self.can_toggle_sidebar(cx) {
                            self.toggle_sidebar(cx);
                        }
                        true
                    }
                    CodeKeyOutcome::Handled => true,
                    CodeKeyOutcome::Ignored => {
                        // Never hijack Ctrl+B in Code domain (reserved for IDEA Go to Definition).
                        false
                    }
                };
            }
        }
        if self.domain == DomainTab::Vault
            && self.active_modal.is_none()
            && keystroke.key == "escape"
            && self.vault.update(cx, |v, cx| v.handle_escape(cx))
        {
            return true;
        }
        if self.domain == DomainTab::Sql && self.active_modal.is_none() {
            let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
            let alt = keystroke.modifiers.alt;
            let shift = keystroke.modifiers.shift;
            if alt && !ctrl && !shift && keystroke.key == "1" {
                if self.resizing.is_none() && self.can_toggle_sidebar(cx) {
                    self.toggle_sidebar(cx);
                }
                return true;
            }
            let outcome = self.sql.update(cx, |view, cx| {
                view.handle_key_down(&keystroke.key, ctrl, alt, shift, window, cx)
            });
            if outcome == SqlKeyOutcome::Handled {
                return true;
            }
        }
        if keystroke.key == "b"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.shift
            && !keystroke.modifiers.alt
            && self.resizing.is_none()
            && self.can_toggle_sidebar(cx)
        {
            self.toggle_sidebar(cx);
            return true;
        }
        // Global UI zoom (Ctrl+= / Ctrl+- / Ctrl+0) outside focused terminal emulator,
        // which keeps its own terminal font zoom shortcut.
        if (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.alt
            && self.active_modal.is_none()
            && self.domain != DomainTab::Terminal
            && !self.terminal.read(cx).is_terminal_focused(window)
        {
            match keystroke.key.as_str() {
                "=" | "+" => {
                    self.step_ui_font_size(1, cx);
                    return true;
                }
                "-" if !keystroke.modifiers.shift => {
                    self.step_ui_font_size(-1, cx);
                    return true;
                }
                "0" if !keystroke.modifiers.shift => {
                    self.set_ui_font_size(None, cx);
                    return true;
                }
                _ => {}
            }
        }
        let composer_focused = self.composer.read(cx).focus_handle(cx).is_focused(window);
        let agent_composer_domain = self.domain.accepts_agent_composer(
            self.code_agent_split_open,
            self.wiki_ai_open,
            composer_focused,
        );
        // 输入框聚焦但没有框选文本时，Ctrl+C 仍会被 Textarea 自己的 Copy 动作吞掉，
        // 导致在对话区划选的文本无法复制；仅在非弹窗且输入框自身无选区时优先复制窗口文本选区。
        let composer_has_selection = agent_composer_domain
            && self.composer.read(cx).focus_handle(cx).is_focused(window)
            && !self.composer.read(cx).selected_range().is_empty();
        if self.active_modal.is_none()
            && !composer_has_selection
            && keystroke.key == "c"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && !keystroke.modifiers.shift
            && gpui_base::TextSelection::has_selection(window, cx)
        {
            let text = gpui_base::TextSelection::selected_text(window, cx)
                .trim()
                .to_string();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.show_toast("已复制选中内容".to_string(), cx);
                return true;
            }
        }
        if self.active_modal.is_some() || !agent_composer_domain {
            return false;
        }
        if keystroke.modifiers.alt
            && !keystroke.modifiers.control
            && !keystroke.modifiers.platform
            && !keystroke.modifiers.shift
            && keystroke.key.eq_ignore_ascii_case("m")
        {
            self.submit_steer_prompt(window, cx);
            return true;
        }
        if keystroke.key == "v"
            && (keystroke.modifiers.control || keystroke.modifiers.platform)
            && self.paste_clipboard_image(cx)
        {
            return true;
        }

        let slash_items = self.current_slash_suggestions(cx);
        if !slash_items.is_empty() {
            let len = slash_items.len();
            return match keystroke.key.as_str() {
                "up" => {
                    self.slash_selection.move_up(len);
                    cx.notify();
                    true
                }
                "down" => {
                    self.slash_selection.move_down(len);
                    cx.notify();
                    true
                }
                "tab" => {
                    let idx = self.slash_selection.clamped(len);
                    self.complete_slash_command(command_text(&slash_items[idx].name), window, cx);
                    true
                }
                "enter" if !keystroke.modifiers.shift => {
                    let idx = self.slash_selection.clamped(len);
                    let selected = &slash_items[idx];
                    let draft = self.composer.read(cx).value().to_string();
                    let prefix = draft.trim_start().strip_prefix('/').unwrap_or("");
                    if is_ui_meta_command(&selected.name)
                        || self
                            .current_agent_actions()
                            .iter()
                            .any(|c| c.name() == selected.name)
                        || !selected.name.eq_ignore_ascii_case(prefix)
                    {
                        let name = selected.name.clone();
                        self.apply_slash_command(&name, window, cx);
                        true
                    } else {
                        false
                    }
                }
                "escape" => {
                    self.slash_selection.reset();
                    self.composer.update(cx, |st, cx| {
                        st.set_value("", window, cx);
                    });
                    cx.notify();
                    true
                }
                _ => false,
            };
        }

        if self.active_at_query(cx).is_some() {
            self.ensure_at_file_cache(cx);
        }
        let at_items = self.current_at_mentions(cx);
        if !at_items.is_empty() {
            let len = at_items.len();
            return match keystroke.key.as_str() {
                "up" => {
                    self.slash_selection.move_up(len);
                    cx.notify();
                    true
                }
                "down" => {
                    self.slash_selection.move_down(len);
                    cx.notify();
                    true
                }
                "tab" | "enter" if !keystroke.modifiers.shift => {
                    let idx = self.slash_selection.clamped(len);
                    let item = at_items[idx].clone();
                    self.apply_at_mention(&item, window, cx);
                    true
                }
                "escape" => {
                    if let Some((at_pos, _)) = self.active_at_query(cx) {
                        let draft = self.composer.read(cx).value().to_string();
                        let trimmed = draft[..at_pos].to_string();
                        self.slash_selection.reset();
                        self.composer.update(cx, |st, cx| {
                            st.set_value(trimmed, window, cx);
                        });
                        cx.notify();
                        true
                    } else {
                        false
                    }
                }
                _ => false,
            };
        }

        let no_mods = !keystroke.modifiers.control
            && !keystroke.modifiers.alt
            && !keystroke.modifiers.shift
            && !keystroke.modifiers.platform;
        if no_mods
            && self.composer.read(cx).focus_handle(cx).is_focused(window)
            && matches!(keystroke.key.as_str(), "up" | "down")
        {
            return self.try_step_composer_history(keystroke.key == "up", window, cx);
        }

        false
    }

    fn try_step_composer_history(
        &mut self,
        step_up: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sid) = self.selected_session_id.clone() else {
            return false;
        };
        if self.composer_history.session_id.as_deref() != Some(sid.as_str()) {
            self.composer_history.reset();
        }
        let (current_text, sel) = {
            let composer = self.composer.read(cx);
            (composer.value().to_string(), composer.selected_range())
        };
        if !cursor_allows_history_step(
            &current_text,
            sel,
            self.composer_history.is_browsing(),
            step_up,
        ) {
            return false;
        }
        let Some(snap) = self.service.session_snapshot(&sid) else {
            return false;
        };
        let history = collect_session_prompt_history(&snap.timeline, &snap.queued_prompts);
        if history.is_empty() {
            return false;
        }

        let Some((next_index, next_text)) = step_prompt_history(
            &history,
            self.composer_history.index,
            &mut self.composer_history.draft,
            &current_text,
            step_up,
        ) else {
            // 已在最早一条历史记录时继续按 ↑，吞掉按键避免光标跳回行首。
            return step_up && self.composer_history.index == Some(0);
        };

        self.composer_history.session_id = next_index.map(|_| sid);
        self.composer_history.index = next_index;
        self.composer_history.applying = true;
        self.slash_selection.reset();
        self.composer.update(cx, |st, cx| {
            st.set_value(next_text, window, cx);
            let end = st.value().len();
            st.set_selected_range(end..end, cx);
        });
        self.composer_history.applying = false;
        cx.notify();
        true
    }

    pub fn open_preview(
        &mut self,
        raw_path: String,
        is_diff: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(sid) = self.selected_session_id.clone() else {
            return;
        };
        let (clean, target_range) = parse_preview_target(&raw_path);
        // In Knowledge Base split mode, clicking a Markdown file link inside the AI reply opens
        // that document directly in the center Wiki reader instead of opening a Code inspector.
        if self.domain == DomainTab::Vault && self.wiki_ai_open && !is_diff {
            let wiki_root = self.service.wiki_root();
            let candidate_rel = if is_absolute_any_os_path(&clean) {
                let env = self.current_project_env();
                let host = resolve_attachment_host_path_for_env(&env, &clean);
                host.strip_prefix(&wiki_root)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
            } else {
                Some(clean.trim_start_matches("./").replace('\\', "/"))
            };
            if let Some(rel) = candidate_rel
                && rel.ends_with(".md")
                && wiki_root.join(&rel).is_file()
            {
                self.vault.update(cx, |v, cx| {
                    v.reload_wiki(cx);
                    v.open_wiki_doc_by_path(rel, cx);
                });
                return;
            }
        }
        // In Code + Agent side-by-side split mode, clicking a file/line link in an Agent reply
        // opens and jumps directly inside the left Code editor instead of opening the Inspector.
        if self.domain == DomainTab::Code && self.code_agent_split_open && !is_diff {
            let env = self.current_project_env();
            let resolved_str = if is_absolute_any_os_path(&clean) {
                clean.clone()
            } else if let Some(cwd) = self.current_snapshot().map(|s| s.record.cwd) {
                join_env_path(&cwd, &clean)
            } else if let Some(ws_root) = self.code.read(cx).active_workspace_root() {
                ws_root.join(&clean).to_string_lossy().into_owned()
            } else {
                clean.clone()
            };
            if is_image_path_ext(&resolved_str) {
                self.open_image_preview(resolved_str, cx);
                return;
            }
            let host_path = resolve_attachment_host_path_for_env(&env, &resolved_str);
            let target_pos = target_range.map(|(start_line, _)| (start_line.saturating_sub(1), 0));
            self.code.update(cx, |view, cx| {
                view.open_file(host_path, EditorPane::Primary, target_pos, true, window, cx);
            });
            return;
        }
        self.preview_load_seq = self.preview_load_seq.wrapping_add(1);
        let seq = self.preview_load_seq;

        self.inspector_open = true;
        self.inspector_tab = InspectorTab::Preview;
        self.preview_raw = false;
        self.preview_target_range = target_range;
        if let Ok(mut guard) = self.preview_highlight_lines.write() {
            *guard = target_range;
        }
        self.preview = Some(PreviewContent::Text {
            path: clean.clone(),
            content: "加载中...".to_string(),
            is_diff: false,
        });
        self.preview_editor.update(cx, |st, cx| {
            st.set_value("加载中...", window, cx);
        });
        cx.notify();

        let svc = Arc::clone(&self.service);
        cx.spawn_in(window, async move |this, cx| {
            let rt = svc.runtime().clone();
            let content = rt
                .spawn(async move {
                    if is_diff {
                        svc.load_file_diff(&sid, &clean).await
                    } else {
                        svc.load_preview(&sid, &clean).await
                    }
                })
                .await
                .unwrap_or_else(|e| PreviewContent::Error {
                    path: raw_path,
                    message: e.to_string(),
                });
            let _ = this.update_in(cx, |app, window, cx| {
                if app.preview_load_seq != seq {
                    return;
                }
                if let PreviewContent::Text {
                    ref path,
                    ref content,
                    is_diff: false,
                } = content
                {
                    let lang_id = app
                        .code
                        .read(cx)
                        .detect_language_id(std::path::Path::new(path), content.lines().next());
                    let text_for_editor = content.clone();
                    app.preview_editor.update(cx, |st, cx| {
                        st.set_highlighter(lang_id, cx);
                        st.set_readonly(true, cx);
                        st.set_value(text_for_editor, window, cx);
                        if let Some((start_line, _)) = target_range {
                            st.set_cursor_position(
                                Position {
                                    line: start_line.saturating_sub(1),
                                    character: 0,
                                },
                                window,
                                cx,
                            );
                        }
                    });
                    if let Some((start_line, _)) = target_range {
                        let target_0based = start_line.saturating_sub(1);
                        cx.on_next_frame(window, move |app, window, cx| {
                            if app.preview_load_seq != seq {
                                return;
                            }
                            app.preview_editor.update(cx, |st, cx| {
                                st.set_cursor_position(
                                    Position {
                                        line: target_0based,
                                        character: 0,
                                    },
                                    window,
                                    cx,
                                );
                            });
                            cx.notify();
                        });
                    }
                }
                app.preview = Some(content);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_changed_files(&mut self, cx: &mut Context<Self>) {
        let Some(sid) = self.selected_session_id.clone() else {
            self.changed_files.clear();
            return;
        };
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let res = rt
                .spawn(async move { svc.changed_files(&sid).await })
                .await;
            if let Ok(Ok(files)) = res {
                let _ = this.update(cx, |app, cx| {
                    app.changed_files = files;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_session(&mut self, sid: String, has_wt: bool, cx: &mut Context<Self>) {
        let svc = Arc::clone(&self.service);
        if self.selected_session_id.as_deref() == Some(&sid) {
            self.dock_open = false;
            self.selected_session_id = None;
        }
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let _ = rt
                .spawn(async move { svc.remove_session(&sid, has_wt).await })
                .await;
            let _ = this.update(cx, |_app, cx| cx.notify());
        })
        .detach();
    }
}

impl Render for AioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.ui_font_size.is_none() {
            let viewport_w = f32::from(window.viewport_size().width);
            let ref_w = if viewport_w > 100.0 {
                viewport_w
            } else {
                window
                    .display(cx)
                    .or_else(|| cx.primary_display())
                    .map(|d| f32::from(d.bounds().size.width))
                    .unwrap_or(1440.0)
            };
            let auto_size = crate::theme::recommended_ui_font_size(ref_w);
            if self.last_auto_ui_font_size != Some(auto_size) {
                self.last_auto_ui_font_size = Some(auto_size);
                crate::theme::apply_ui_font_size(auto_size, cx);
                window.set_rem_size(px(f32::from(auto_size)));
            }
        }
        let radii = window_corner_radii(window, cx);
        // Note: `gpui_component::Root` already wraps the window in `window_border()`
        // outside `TextSelectionLayer`. Adding a second `window_border()` inside `AioApp`
        // swallows bubble-phase `MouseMoveEvent`s before `TextSelectionLayer` receives them,
        // breaking drag-selection across all `TextView`s.
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(c(BG_CANVAS))
            .text_color(c(TEXT_PRIMARY))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                let Some(target) = this.resizing else {
                    return;
                };
                if ev.pressed_button != Some(MouseButton::Left) {
                    this.resizing = None;
                    this.save_ui_prefs();
                    cx.notify();
                    return;
                }
                let paddings = window_paddings(window);
                let left_pad = f32::from(paddings.left);
                let right_pad = f32::from(paddings.right);
                let win_w = f32::from(window.viewport_size().width);
                let workspace_width = win_w - left_pad - right_pad - RAIL_WIDTH;
                let mx = f32::from(ev.position.x);
                match target {
                    ResizeTarget::Terminal => {
                        let height = f32::from(window.viewport_size().height);
                        this.dock_height = (height - f32::from(ev.position.y) - crate::theme::STATUSBAR_HEIGHT)
                            .clamp(162., (height - 290.).max(162.));
                    }
                    ResizeTarget::Sidebar => {
                        this.sidebars.width = (mx - left_pad - RAIL_WIDTH)
                            .round()
                            .clamp(SIDEBAR_MIN_WIDTH, Sidebars::max_width(workspace_width));
                    }
                    ResizeTarget::Inspector => {
                        let sidebar = this.sidebar_layout(workspace_width);
                        let stage_width = workspace_width - sidebar.map_or(0., |s| s.width);
                        let max_w = InspectorLayout::max_width(stage_width);
                        this.inspector_width =
                            (win_w - right_pad - mx).clamp(INSPECTOR_MIN_WIDTH, max_w);
                    }
                    ResizeTarget::CodeAgentSplit => {
                        let (min_w, max_w) = code_agent_split_bounds(workspace_width);
                        this.code_agent_split_width = (win_w - right_pad - mx)
                            .round()
                            .clamp(min_w, max_w);
                    }
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing.is_some() {
                        this.resizing = None;
                        this.save_ui_prefs();
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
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
                    && this.composer.read(cx).value().trim_start().starts_with('/')
                {
                    this.composer.update(cx, |st, cx| {
                        st.set_value("", window, cx);
                    });
                    cx.notify();
                }
            }))
            .child(self.render_titlebar(window, cx))
            .child({
                        let seam_w = 10.0;
                        let paddings = window_paddings(window);
                        let workspace_width = f32::from(
                            window.viewport_size().width - paddings.left - paddings.right,
                        ) - RAIL_WIDTH;
                        let (code_split_min, code_split_max) =
                            code_agent_split_bounds(workspace_width);
                        let code_split_w = self
                            .code_agent_split_width
                            .clamp(code_split_min, code_split_max);
                        let sidebar_workspace_width =
                            if self.domain == DomainTab::Code && self.code_agent_split_open {
                                (workspace_width - code_split_w - 4.0).max(320.0)
                            } else {
                                workspace_width
                            };
                        let sidebar = self.sidebar_layout(sidebar_workspace_width);
                        let stage_width = workspace_width - sidebar.map_or(0., |s| s.width);
                        let inspector = InspectorLayout::new(
                            stage_width,
                            self.inspector_width,
                            self.resizing == Some(ResizeTarget::Inspector),
                        );
                        let show_right_seam = !inspector.overlay && match self.domain {
                            DomainTab::Agent => self.inspector_open,
                            DomainTab::Ssh => self.hosts.read(cx).can_resize_details(cx),
                            DomainTab::Vault => self.wiki_ai_open,
                            _ => false,
                        };
                        let show_vault_right_expand = self.domain == DomainTab::Vault
                            && self.active_modal.is_none()
                            && self.resizing.is_none()
                            && !self.wiki_ai_open;
                        let right_seam_r = inspector.width - seam_w / 2.0;
                        let show_right_btn =
                            self.inspector_seam_hovered && self.resizing.is_none();

                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .overflow_hidden()
                            .flex()
                            .child(self.render_activity_rail(cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .overflow_hidden()
                                    .flex()
                                    .child(match self.domain {
                                        DomainTab::Agent => div()
                                            .relative()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .flex()
                                            .when_some(sidebar, |d, layout| {
                                                d.child(self.render_sidebar(layout, cx))
                                            })
                                            .child(self.agent_with_terminal(window, cx))
                                            .when(self.inspector_open, |d| {
                                                d.child(self.render_inspector(inspector, cx))
                                            })
                                            .into_any_element(),
                                        DomainTab::Code => {
                                            let agent_split_open = self.code_agent_split_open;
                                            let agent_running = self.is_active_session_running();
                                            let agent_sessions =
                                                self.build_code_agent_session_options(cx);
                                            let split_pane = agent_split_open.then(|| {
                                                div()
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .overflow_hidden()
                                                    .child(self.render_code_agent_split_handle(cx))
                                                    .child(self.render_code_agent_split_pane(
                                                        code_split_w,
                                                        cx,
                                                    ))
                                                    .into_any_element()
                                            });
                                            self.code.update(cx, |view, cx| {
                                                view.render_workbench(
                                                    sidebar,
                                                    CodeAgentSplitProps {
                                                        is_open: agent_split_open,
                                                        is_running: agent_running,
                                                        sessions: &agent_sessions,
                                                        split_pane,
                                                    },
                                                    window,
                                                    cx,
                                                )
                                                .into_any_element()
                                            })
                                        }
                                        DomainTab::Terminal => self.terminal.clone().into_any_element(),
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
                                                self.render_wiki_agent_split_pane(inspector, cx)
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
                                        DomainTab::Settings => {
                                            self.render_settings_view(sidebar, cx).into_any_element()
                                        }
                                    }),
                            )
                            .when(self.can_toggle_sidebar(cx), |d| {
                                d.child(self.render_sidebar_seam(sidebar, cx))
                            })
                            .when(show_right_seam, |d| {
                                d.child(
                                    // Unified right seam centered on the inspector's left divider line
                                    div()
                                        .id("inspector-seam-trigger")
                                        .absolute()
                                        .top_0()
                                        .bottom(px(if self.domain == DomainTab::Ssh {
                                            crate::theme::STATUSBAR_HEIGHT
                                        } else {
                                            0.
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
                                                            DomainTab::Vault => {
                                                                this.set_wiki_ai_open(false, cx);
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
                            .when(show_vault_right_expand, |d| {
                                d.child(
                                    div()
                                        .id("vault-right-seam-expand")
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .right_0()
                                        .w(px(22.0))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(
                                            div()
                                                .id("vault-right-seam-expand-btn")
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
                                                .tooltip(tip("展开 AI 知识库管理员"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.set_wiki_ai_open(true, cx);
                                                }))
                                                .child(
                                                    icon(IconName::ChevronLeft, 13.0)
                                                        .text_color(c(TEXT_PRIMARY)),
                                                ),
                                        ),
                                )
                            })
                    })
            .when(self.domain.has_status_bar(), |d| d.child(self.render_status_bar(window, cx)))
            .when_some(self.sidebar_context_menu.clone(), |d, menu| {
                d.child(self.render_sidebar_context_menu(menu, cx))
            })
            .when(self.active_modal.is_some(), |d| {
                d.child(self.render_active_modal(cx))
            })
    }
}

pub(crate) fn resolve_attachment_host_path_for_env(
    env: &ExecutionEnv,
    raw_path: &str,
) -> PathBuf {
    if aio_platform::env::is_windows_host_path(raw_path) {
        return PathBuf::from(raw_path);
    }
    if env.is_wsl()
        && !cfg!(windows)
        && std::path::Path::new(raw_path).starts_with(aio_platform::env::clipboard_temp_dir())
    {
        return PathBuf::from(raw_path);
    }
    env.to_host_path(raw_path)
}

fn code_agent_split_bounds(workspace_width: f32) -> (f32, f32) {
    let available = workspace_width.max(580.0);
    let min_code_width = 320.0;
    let max_w = (available - min_code_width)
        .min((available * 0.62).max(280.0))
        .max(260.0);
    let min_w = CODE_AGENT_SPLIT_MIN_WIDTH.min(max_w);
    (min_w, max_w)
}

fn normalize_path_for_match(path: &Path) -> String {
    let clean = aio_code::format_clean_host_path(path);
    let trimmed = clean.trim().replace('\\', "/");
    let stripped = trimmed.trim_end_matches('/');
    if cfg!(windows) {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_string()
    }
}

fn is_absolute_any_os_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with('\\')
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
}

fn join_env_path(base: &str, rel: &str) -> String {
    let clean_rel = rel.trim_start_matches("./").trim_start_matches(".\\");
    if base.contains('\\') && !base.starts_with('/') {
        let b = base.trim_end_matches(['\\', '/']);
        format!("{b}\\{}", clean_rel.replace('/', "\\"))
    } else {
        let b = base.trim_end_matches('/');
        format!("{b}/{}", clean_rel.replace('\\', "/"))
    }
}

fn is_image_path_ext(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
            )
        })
}

pub fn is_ui_meta_command(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "usage" | "mcp" | "diff" | "new"
    )
}

pub(crate) fn default_meta_commands() -> Vec<SlashCommandInfo> {
    [
        ("usage", "打开用量与配额弹窗"),
        ("mcp", "查看当前 Agent 的 MCP 服务器状态"),
        ("diff", "打开当前工作区变更 Diff 面板"),
        ("new", "为当前项目新建会话"),
    ]
    .into_iter()
    .map(|(name, desc)| SlashCommandInfo {
        name: name.to_string(),
        description: desc.to_string(),
    })
    .collect()
}

pub fn command_text(name: &str) -> String {
    if name.starts_with(['$', '/']) {
        name.to_owned()
    } else {
        format!("/{name}")
    }
}

/// Tracks shell-style ↑/↓ prompt history navigation state for the active session composer.
#[derive(Debug, Default)]
struct ComposerHistoryState {
    session_id: Option<String>,
    index: Option<usize>,
    draft: Option<String>,
    applying: bool,
}

impl ComposerHistoryState {
    fn is_browsing(&self) -> bool {
        self.index.is_some()
    }

    fn reset(&mut self) {
        self.session_id = None;
        self.index = None;
        self.draft = None;
    }
}

fn collect_session_prompt_history(
    timeline: &[TimelineItem],
    queued_prompts: &[QueuedPrompt],
) -> Vec<String> {
    let mut history: Vec<String> = Vec::new();
    let mut push_dedup = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        if history.last().is_some_and(|prev| prev == trimmed) {
            return;
        }
        history.push(trimmed.to_owned());
    };
    for item in timeline {
        if let TimelineItem::UserMessage { text, .. } = item {
            push_dedup(text);
        }
    }
    for queued in queued_prompts {
        push_dedup(&queued.text);
    }
    history
}

fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut pos = byte_idx.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Decides whether ↑/↓ should step prompt history instead of moving the caret within the textarea.
fn cursor_allows_history_step(
    text: &str,
    sel: Range<usize>,
    browsing: bool,
    step_up: bool,
) -> bool {
    if !sel.is_empty() {
        return false;
    }
    let pos = clamp_char_boundary(text, sel.start);
    if step_up {
        let on_first_line = !text[..pos].contains('\n');
        // 连续按 ↑ 翻阅历史时，即使上一条是多行内容（光标落在末尾），也允许直接继续往前翻；
        // 一旦用户用 ← 或鼠标把光标移进正文中间，则恢复正常多行上下移动。
        on_first_line || (browsing && pos == text.len())
    } else {
        browsing && !text[pos..].contains('\n')
    }
}

fn step_prompt_history(
    history: &[String],
    current_index: Option<usize>,
    saved_draft: &mut Option<String>,
    current_text: &str,
    step_up: bool,
) -> Option<(Option<usize>, String)> {
    if history.is_empty() {
        return None;
    }
    if step_up {
        match current_index {
            None => {
                *saved_draft = Some(current_text.to_owned());
                let idx = history.len() - 1;
                Some((Some(idx), history[idx].clone()))
            }
            Some(0) => None,
            Some(idx) => {
                let next = idx.min(history.len() - 1).saturating_sub(1);
                Some((Some(next), history[next].clone()))
            }
        }
    } else {
        let idx = current_index?;
        let next = idx + 1;
        if next < history.len() {
            Some((Some(next), history[next].clone()))
        } else {
            let restored = saved_draft.take().unwrap_or_default();
            Some((None, restored))
        }
    }
}

#[cfg(test)]
mod composer_history_tests {
    use super::*;

    fn user_msg(text: &str) -> TimelineItem {
        TimelineItem::UserMessage {
            id: "m".into(),
            text: text.into(),
            image_paths: Vec::new(),
            vault_refs: Vec::new(),
        }
    }

    fn queued(text: &str) -> QueuedPrompt {
        QueuedPrompt {
            id: "q".into(),
            text: text.into(),
            wire_text: None,
            vault_refs: Vec::new(),
            referenced_session_ids: Vec::new(),
            image_paths: Vec::new(),
        }
    }

    #[test]
    fn collect_history_preserves_order_and_dedups_adjacent() {
        let timeline = vec![
            user_msg("  第一个问题  "),
            user_msg(""),
            user_msg("第一个问题"),
            TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "reply".into(),
                agent_kind: None,
            },
            user_msg("第二个问题"),
            user_msg("第一个问题"),
        ];
        let queue = vec![queued("第一个问题"), queued("排队中的问题")];

        let history = collect_session_prompt_history(&timeline, &queue);
        assert_eq!(
            history,
            vec!["第一个问题", "第二个问题", "第一个问题", "排队中的问题"]
        );
    }

    #[test]
    fn step_history_up_and_down_restores_unsent_draft() {
        let history = vec!["第一条".to_string(), "第二条".to_string()];
        let mut draft = None;

        // Fresh draft -> Up recalls newest and saves draft.
        let (idx, text) = step_prompt_history(&history, None, &mut draft, "未发送草稿", true)
            .expect("should recall newest");
        assert_eq!(idx, Some(1));
        assert_eq!(text, "第二条");
        assert_eq!(draft.as_deref(), Some("未发送草稿"));

        // Up again recalls oldest.
        let (idx, text) =
            step_prompt_history(&history, idx, &mut draft, &text, true).expect("should recall oldest");
        assert_eq!(idx, Some(0));
        assert_eq!(text, "第一条");

        // Up at oldest returns None.
        assert!(step_prompt_history(&history, idx, &mut draft, &text, true).is_none());

        // Down moves forward to newest.
        let (idx, text) =
            step_prompt_history(&history, idx, &mut draft, &text, false).expect("should step down");
        assert_eq!(idx, Some(1));
        assert_eq!(text, "第二条");

        // Down past newest restores original unsent draft.
        let (idx, text) = step_prompt_history(&history, idx, &mut draft, &text, false)
            .expect("should restore draft");
        assert_eq!(idx, None);
        assert_eq!(text, "未发送草稿");
        assert_eq!(draft, None);

        // Down when not browsing returns None.
        assert!(step_prompt_history(&history, None, &mut draft, &text, false).is_none());
    }

    #[test]
    fn cursor_gate_respects_multiline_editing_and_browsing() {
        let single = "你好世界";
        assert!(cursor_allows_history_step(single, 0..0, false, true));
        assert!(cursor_allows_history_step(single, single.len()..single.len(), false, true));
        assert!(!cursor_allows_history_step(single, single.len()..single.len(), false, false));
        assert!(!cursor_allows_history_step(single, 0..3, false, true));

        let multi = "第一行\n第二行";
        let line1_end = "第一行".len();
        let line2_mid = line1_end + 1 + "第".len();
        let end = multi.len();

        // Fresh multiline draft: line 1 triggers Up, line 2 moves caret up instead.
        assert!(cursor_allows_history_step(multi, line1_end..line1_end, false, true));
        assert!(!cursor_allows_history_step(multi, line2_mid..line2_mid, false, true));
        assert!(!cursor_allows_history_step(multi, end..end, false, true));

        // Browsing multiline history: caret at end fast-flips Up and Down; caret mid-line-2 edits normally.
        assert!(cursor_allows_history_step(multi, end..end, true, true));
        assert!(cursor_allows_history_step(multi, end..end, true, false));
        assert!(!cursor_allows_history_step(multi, line2_mid..line2_mid, true, true));
        assert!(cursor_allows_history_step(multi, line2_mid..line2_mid, true, false));
        assert!(!cursor_allows_history_step(multi, line1_end..line1_end, true, false));
    }
}
