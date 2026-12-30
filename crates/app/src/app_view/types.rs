use std::collections::HashMap;
use std::path::PathBuf;

use aio_agent::SlashCommandInfo;
use aio_workbench::VaultEntry;
use gpui::{Entity, Subscription};
use gpui_base::input::{LineDecoration, LineDecorationProvider};

use crate::views::agent_stage::{AtMentionSuggestion, PendingContextRef};
use crate::views::code::CodeSnippetRef;
use crate::views::commands::CommandDialog;

/// Unsent per-session composer draft (text + attached images/refs) isolated across session switches.
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionComposerDraft {
    pub text: String,
    pub pending_images: Vec<String>,
    pub pending_vault_refs: Vec<VaultEntry>,
    pub pending_context_refs: Vec<PendingContextRef>,
    pub pending_code_refs: Vec<CodeSnippetRef>,
}

impl SessionComposerDraft {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
            && self.pending_images.is_empty()
            && self.pending_vault_refs.is_empty()
            && self.pending_context_refs.is_empty()
            && self.pending_code_refs.is_empty()
    }
}

/// Manages per-session composer draft isolation for `TimelineSlot::Main` so switching between
/// Agent / Wiki / Worktree sessions never leaks unsent text or attachments into another session.
#[derive(Debug, Default)]
pub(crate) struct SessionDraftStore {
    active_session_id: Option<String>,
    drafts: HashMap<String, SessionComposerDraft>,
    /// Deferred text waiting to be applied into `TextareaState::set_value` as soon as a `&mut Window`
    /// is available (e.g., on async session creation before the next `render` or keystroke).
    pending_text: Option<String>,
}

impl SessionDraftStore {
    pub fn new(initial_session_id: Option<String>) -> Self {
        Self {
            active_session_id: initial_session_id,
            drafts: HashMap::new(),
            pending_text: None,
        }
    }

    /// Switches the active composer owner from the current session to `next_sid`.
    /// Returns `Some(restored_draft)` when the active session actually changed and the caller
    /// should replace its live attachments with `restored_draft` (text is queued in `pending_text`
    /// for synchronous flush via [`Self::take_pending_text`]).
    pub fn switch_session(
        &mut self,
        next_sid: Option<String>,
        read_live_text: impl FnOnce() -> String,
        take_live_attachments: impl FnOnce() -> (
            Vec<String>,
            Vec<VaultEntry>,
            Vec<PendingContextRef>,
            Vec<CodeSnippetRef>,
        ),
    ) -> Option<SessionComposerDraft> {
        if self.active_session_id == next_sid {
            return None;
        }
        let outgoing_text = self.pending_text.take().unwrap_or_else(read_live_text);
        let (pending_images, pending_vault_refs, pending_context_refs, pending_code_refs) =
            take_live_attachments();
        let outgoing = SessionComposerDraft {
            text: outgoing_text,
            pending_images,
            pending_vault_refs,
            pending_context_refs,
            pending_code_refs,
        };
        if let Some(old_sid) = self.active_session_id.take() {
            if outgoing.is_empty() {
                self.drafts.remove(&old_sid);
            } else {
                self.drafts.insert(old_sid, outgoing);
            }
        }

        let mut incoming = next_sid
            .as_deref()
            .and_then(|id| self.drafts.remove(id))
            .unwrap_or_default();
        self.pending_text = Some(std::mem::take(&mut incoming.text));
        self.active_session_id = next_sid;
        Some(incoming)
    }

    pub fn take_pending_text(&mut self) -> Option<String> {
        self.pending_text.take()
    }

    /// Discards any saved draft for `sid`. Returns `true` when `sid` was the currently active
    /// composer owner so the caller should clear live attachments immediately and queue an empty
    /// text flush without saving the deleted session's content back.
    pub fn discard_session(&mut self, sid: &str) -> bool {
        self.drafts.remove(sid);
        if self.active_session_id.as_deref() == Some(sid) {
            self.active_session_id = None;
            self.pending_text = Some(String::new());
            true
        } else {
            false
        }
    }
}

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
    RolesAndWorkflows,
    Remote,
    Terminal,
    Appearance,
    Shortcuts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTab {
    Preview,
    Changes,
    Iteration,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_draft_store_isolates_drafts_across_session_switches() {
        let mut store = SessionDraftStore::new(Some("s1".into()));

        // User types in s1 and attaches an image, then switches to s2.
        let restored_s2 = store
            .switch_session(
                Some("s2".into()),
                || "草稿A".into(),
                || (vec!["img_a.png".into()], vec![], vec![], vec![]),
            )
            .expect("switch s1 -> s2");
        assert!(restored_s2.pending_images.is_empty());
        assert_eq!(store.take_pending_text().as_deref(), Some(""));

        // User types in s2, then switches back to s1.
        let restored_s1 = store
            .switch_session(
                Some("s1".into()),
                || "草稿B".into(),
                || (vec![], vec![], vec![], vec![]),
            )
            .expect("switch s2 -> s1");
        assert_eq!(restored_s1.pending_images, vec!["img_a.png".to_string()]);
        assert_eq!(store.take_pending_text().as_deref(), Some("草稿A"));

        // Switching back to s2 restores "草稿B".
        let restored_s2_again = store
            .switch_session(
                Some("s2".into()),
                || "草稿A".into(),
                || (vec!["img_a.png".into()], vec![], vec![], vec![]),
            )
            .expect("switch s1 -> s2 again");
        assert!(restored_s2_again.pending_images.is_empty());
        assert_eq!(store.take_pending_text().as_deref(), Some("草稿B"));
    }

    #[test]
    fn rapid_switches_before_window_flush_never_leak_stale_textarea_value() {
        let mut store = SessionDraftStore::new(Some("s1".into()));

        // Switch s1 -> s2 (do NOT flush yet: live TextareaState still visually holds "草稿A").
        let _ = store.switch_session(
            Some("s2".into()),
            || "草稿A".into(),
            || (vec![], vec![], vec![], vec![]),
        );
        // Immediately switch s2 -> s3 before render flushes TextareaState.
        // Because `pending_text` is `Some("")` for s2, s2 must NOT inherit "草稿A" from live widget!
        let _ = store.switch_session(
            Some("s3".into()),
            || "草稿A".into(),
            || (vec![], vec![], vec![], vec![]),
        );
        assert_eq!(store.take_pending_text().as_deref(), Some(""));

        // Switching back to s2 must still be empty, and s1 must still have "草稿A".
        let _ = store.switch_session(
            Some("s2".into()),
            || "".into(),
            || (vec![], vec![], vec![], vec![]),
        );
        assert_eq!(store.take_pending_text().as_deref(), Some(""));

        let _ = store.switch_session(
            Some("s1".into()),
            || "".into(),
            || (vec![], vec![], vec![], vec![]),
        );
        assert_eq!(store.take_pending_text().as_deref(), Some("草稿A"));
    }

    #[test]
    fn discarding_active_session_drops_draft_without_leaking_to_next_session() {
        let mut store = SessionDraftStore::new(Some("s1".into()));
        assert!(store.discard_session("s1"));
        assert_eq!(store.take_pending_text().as_deref(), Some(""));

        // Subsequent switch to s2 does not resurrect s1's deleted draft.
        let _ = store.switch_session(
            Some("s2".into()),
            || "should-not-be-saved".into(),
            || (vec![], vec![], vec![], vec![]),
        );
        assert_eq!(store.take_pending_text().as_deref(), Some(""));
        assert!(!store.drafts.contains_key("s1"));
    }
}
