use std::path::PathBuf;

use aio_agent::SlashCommandInfo;
use aio_workbench::VaultEntry;
use gpui::{Entity, Subscription};
use gpui_base::input::{LineDecoration, LineDecorationProvider};

use crate::views::agent_stage::AtMentionSuggestion;
use crate::views::commands::CommandDialog;

/// Mutually exclusive working-directory choice in the New Session modal.
/// Prevents stale `ReuseWorktree` selections from surviving after switching back to `ProjectRoot`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum NewSessionWorkdir {
    #[default]
    ProjectRoot,
    CreateWorktree,
    ReuseWorktree {
        cwd: String,
        branch: String,
    },
}

impl NewSessionWorkdir {
    pub fn is_worktree(&self) -> bool {
        !matches!(self, Self::ProjectRoot)
    }

    pub fn reused(&self) -> Option<(&str, &str)> {
        match self {
            Self::ReuseWorktree { cwd, branch } => Some((cwd.as_str(), branch.as_str())),
            _ => None,
        }
    }
}

/// Strongly-typed cache key for [`CachedReplyMeta`].
/// Scopes entries by session, timeline position, message ID, working directory, and execution
/// environment so agents that omit `message_id` (defaulting to `"msg"`) or reuse equal-length
/// text across sessions/worktrees can never collide or leak stale paths.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReplyCacheKey {
    pub session_id: String,
    pub item_idx: usize,
    pub message_id: String,
    pub cwd: String,
    pub env: aio_platform::ExecutionEnv,
}

/// Cached derived metadata for a rendered `AssistantMessage` so streaming updates
/// and scrolling never re-parse Markdown CJK emphasis, shell code fences, interactive
/// choice cards, or image paths for unchanged historical messages.
#[derive(Clone)]
pub struct CachedReplyMeta {
    pub text_len: usize,
    pub text_ptr: std::cell::Cell<usize>,
    pub timeline_revision: std::cell::Cell<u64>,
    pub text_hash: u64,
    pub inline_images: Vec<String>,
    pub inline_ppts: Vec<String>,
    /// True once non-streaming inline image & PPT path checks have all resolved (no in-flight probes).
    pub inline_images_checked: bool,
    pub shell_blocks: Vec<String>,
    pub shell_blocks_checked: bool,
    pub normalized_markdown: String,
    pub has_mermaid_fence: bool,
    pub interactive_checked: bool,
    pub interactive_prompt: Option<crate::views::agent_stage::InteractiveChoicePrompt>,
    pub interactive_markdown: Option<String>,
}

/// Tracks the last synced virtualized timeline shape so `ListState` only splices newly
/// added/removed blocks or re-measures the exact changed rows instead of resetting scroll state.
#[derive(Default)]
pub struct TimelineListSync {
    pub session_id: String,
    pub timeline_revision: u64,
    pub status: Option<aio_workbench::SessionStatus>,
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
    pub text_len: usize,
    pub text_ptr: usize,
    pub timeline_revision: u64,
    pub text_hash: u64,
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
        terminal_ai_open: bool,
        wiki_ai_open: bool,
        composer_focused: bool,
    ) -> bool {
        self == Self::Agent
            || (self == Self::Code && code_split_open)
            || (self == Self::Terminal && terminal_ai_open && composer_focused)
            || (self == Self::Vault && wiki_ai_open && composer_focused)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Agent,
    Extensions,
    Remote,
    Terminal,
    Appearance,
    Shortcuts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTab {
    Preview,
    Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeTarget {
    Sidebar,
    Inspector,
    Terminal,
    CodeAgentSplit,
    BotDock,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveModal {
    AddProject,
    NewSession { project_id: String },
    ImportNative { project_id: String },
    CommandPalette,
    Shortcuts,
    Usage {
        slot: crate::views::agent_stage::TimelineSlot,
    },
    Mcp,
    AttachImage,
    ImagePreview {
        host_path: PathBuf,
        title: String,
        display_path: String,
        zoom_percent: u16,
    },
    PptPreview {
        host_path: PathBuf,
        title: String,
        display_path: String,
    },
    MermaidPreview {
        source: String,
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
    TodoEditor {
        editing_id: Option<String>,
    },
    TodoDetail {
        todo_id: String,
    },
    ContextRefPreview(Box<ContextRefPreviewKind>),
    ExtensionEditor,
    ConfirmProjectMcpTrust {
        project_id: String,
        project_name: String,
        server_names: Vec<String>,
    },
}

/// Unified preview target for clickable `@` reference chips in the composer and timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextRefPreviewKind {
    Session(aio_workbench::SessionMentionInfo),
    Host(aio_platform::ssh::Host),
    Database(crate::views::agent_stage::DbMentionTarget),
    Terminal(crate::views::terminal::TerminalSelectionPayload),
    Vault(aio_workbench::VaultEntry),
    Code(crate::views::code::CodeSnippetRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalErrorField {
    ProjectName,
    WorktreeRepos,
    RenameValue,
    TodoTitle,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModalError {
    pub field: ModalErrorField,
    pub message: String,
}

pub(super) struct PreviewHighlightProvider {
    pub(super) range: std::sync::Arc<std::sync::RwLock<Option<(u32, u32)>>>,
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
            .map(|row| {
                LineDecoration::new(row)
                    .with_background(crate::theme::c(crate::theme::DIFF_MOD_LINE_BG))
            })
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
