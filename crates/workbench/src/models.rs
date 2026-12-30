use std::path::PathBuf;
use std::sync::Arc;

use aio_agent::{
    AgentEvent, AgentKind, PermissionRequest, RpcId, SessionConfigState, SlashCommandInfo,
    ToolCallState,
};
use aio_platform::ExecutionEnv;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub env: ExecutionEnv,
    #[serde(default)]
    pub sort_order: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workflow_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Connecting,
    Running,
    WaitingPermission,
    Interrupted,
    Error,
}

impl SessionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Running => "running",
            Self::WaitingPermission => "waiting_permission",
            Self::Interrupted => "interrupted",
            Self::Error => "error",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "connecting" => Self::Connecting,
            "running" => Self::Running,
            "waiting_permission" => Self::WaitingPermission,
            "interrupted" => Self::Interrupted,
            "error" => Self::Error,
            _ => Self::Idle,
        }
    }

    pub fn display_zh(&self) -> &'static str {
        match self {
            Self::Idle => "空闲",
            Self::Connecting => "连接中",
            Self::Running => "执行中",
            Self::WaitingPermission => "待审批",
            Self::Interrupted => "已中断",
            Self::Error => "异常",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub project_id: String,
    pub agent_kind: AgentKind,
    pub native_session_id: Option<String>,
    pub title: String,
    pub cwd: String,
    pub worktree_branch: Option<String>,
    pub status: SessionStatus,
    pub model_id: Option<String>,
    pub thought_level: Option<String>,
    pub mode_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_iteration_session_id: Option<String>,
    pub context_used: u64,
    pub context_size: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_thought_tokens: u64,
    pub total_cached_tokens: u64,
    pub last_error: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub title_locked: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Per-day incremental token ledger entry persisted in SQLite `token_usage_daily`.
/// Decoupled from `sessions` so cross-day long sessions, session deletions, and mid-session
/// Agent switches never retroactively move or erase historical daily token activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyTokenUsageRecord {
    /// Local calendar date in `YYYY-MM-DD` format.
    pub local_date: String,
    pub agent_kind: AgentKind,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thought_tokens: u64,
    pub cached_tokens: u64,
    pub turns: u64,
}

impl DailyTokenUsageRecord {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.thought_tokens)
    }
}

/// Application color theme preference persisted in `UiPrefs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiThemeMode {
    #[default]
    Dark,
    Light,
}

/// Dock orientation for the embedded Terminal island inside the Agent workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalDockSide {
    #[default]
    Bottom,
    Right,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub theme_mode: UiThemeMode,
    #[serde(default)]
    pub terminal: aio_terminal::TerminalSettings,
    #[serde(default)]
    pub terminal_dock_side: TerminalDockSide,
    #[serde(default)]
    pub terminal_dock_height: Option<f32>,
    #[serde(default)]
    pub terminal_dock_width: Option<f32>,
    #[serde(default)]
    pub side_parents: std::collections::HashMap<String, String>,
    pub sidebar_open: Option<bool>,
    pub settings_sidebar_open: Option<bool>,
    pub ssh_sidebar_open: Option<bool>,
    pub code_sidebar_open: Option<bool>,
    pub sql_sidebar_open: Option<bool>,
    #[serde(default)]
    pub vault_sidebar_open: Option<bool>,
    #[serde(default)]
    pub wiki_root: Option<String>,
    #[serde(default)]
    pub wiki_ai_open: Option<bool>,
    pub sidebar_width: Option<f32>,
    pub inspector_width: Option<f32>,
    #[serde(default)]
    pub code_agent_split_width: Option<f32>,
    #[serde(default)]
    pub right_compact_width: Option<f32>,
    #[serde(default)]
    pub right_conversation_width: Option<f32>,
    #[serde(default)]
    pub right_preview_width: Option<f32>,
    #[serde(default)]
    pub bot_dock_width: Option<f32>,
    #[serde(default)]
    pub ui_font_size: Option<u8>,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
    #[serde(default)]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub busy_submit_delivery: PromptDelivery,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDelivery {
    /// Send immediately when idle, queue behind an active turn (default to avoid accidental interrupts).
    #[default]
    QueueIfBusy,
    /// Inject directly into a running turn when supported (`Alt+M` when Queue is default, or `Enter` when selected).
    SteerImmediate,
}

impl PromptDelivery {
    pub const ALL: [Self; 2] = [Self::QueueIfBusy, Self::SteerImmediate];

    pub const fn opposite(self) -> Self {
        match self {
            Self::QueueIfBusy => Self::SteerImmediate,
            Self::SteerImmediate => Self::QueueIfBusy,
        }
    }

    pub const fn short_label_zh(self) -> &'static str {
        match self {
            Self::QueueIfBusy => "排队",
            Self::SteerImmediate => "立即插话",
        }
    }

    pub const fn menu_label_zh(self) -> &'static str {
        match self {
            Self::QueueIfBusy => "加入待发送队列",
            Self::SteerImmediate => "立即插话",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TimelineItem {
    UserMessage {
        id: String,
        text: String,
        image_paths: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        vault_refs: Vec<String>,
    },
    Thought {
        id: String,
        text: String,
    },
    AssistantMessage {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_kind: Option<AgentKind>,
    },
    ToolCall(ToolCallState),
    Permission {
        request: PermissionRequest,
        resolved_option: Option<String>,
    },
    SystemNotice {
        level: NoticeLevel,
        message: String,
    },
    AgentSwitched {
        from: AgentKind,
        to: AgentKind,
        inherited_turns: usize,
    },
    RoleSwitched {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_role_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_role_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_role_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to_role_name: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedPrompt {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire_text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vault_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub referenced_session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authorized_creds: Vec<crate::remote::AuthorizedCredentialRef>,
    pub image_paths: Vec<String>,
}

/// Real-time and per-turn token generation throughput (`tok/s`) tracker.
///
/// Measures active decode bursts only (pauses during tool executions and permission waits so
/// long shell commands do not artificially drag down generation speed). Streams an immediate
/// BPE-calibrated estimate while deltas arrive, then calibrates to exact provider-reported
/// `output_tokens + thought_tokens` when `TurnFinished` lands.
#[derive(Debug, Clone, Copy, Default)]
pub struct GenerationSpeed {
    /// Most recent measured throughput (`tokens / sec`), retained across idle state until the
    /// next turn begins streaming.
    pub tokens_per_sec: Option<f64>,
    /// True when calibrated from exact provider `TurnUsage`; false while live-estimating deltas.
    pub exact: bool,
    turn_active: bool,
    est_tokens: f64,
    active_gen_secs: f64,
    burst_started_at: Option<std::time::Instant>,
    last_delta_at: Option<std::time::Instant>,
}

impl GenerationSpeed {
    fn pause_burst(&mut self) {
        if let (Some(start), Some(end)) = (self.burst_started_at.take(), self.last_delta_at.take()) {
            let dt = end.saturating_duration_since(start).as_secs_f64();
            self.active_gen_secs += dt;
        }
    }

    fn current_active_secs(&self, now: std::time::Instant) -> f64 {
        let live = self
            .burst_started_at
            .map(|start| now.saturating_duration_since(start).as_secs_f64())
            .unwrap_or(0.0);
        self.active_gen_secs + live
    }

    /// Updates generation speed from a live (non-replayed) `AgentEvent`.
    pub fn observe_live_event(&mut self, event: &AgentEvent, now: std::time::Instant) {
        match event {
            AgentEvent::MessageDelta { text, .. } | AgentEvent::ThoughtDelta { text, .. } => {
                if text.is_empty() {
                    return;
                }
                if !self.turn_active {
                    self.turn_active = true;
                    self.est_tokens = 0.0;
                    self.active_gen_secs = 0.0;
                    self.burst_started_at = None;
                    self.last_delta_at = None;
                }
                if self.burst_started_at.is_none() {
                    self.burst_started_at = Some(now);
                }
                self.last_delta_at = Some(now);
                self.est_tokens += estimate_text_tokens(text);
                let elapsed = self.current_active_secs(now);
                if elapsed >= 0.25 && self.est_tokens >= 2.0 {
                    self.tokens_per_sec = Some(self.est_tokens / elapsed);
                    self.exact = false;
                }
            }
            AgentEvent::ToolCall { .. } | AgentEvent::PermissionRequested { .. } => {
                self.pause_burst();
            }
            AgentEvent::TurnFinished { usage, .. } => {
                self.pause_burst();
                if let Some(u) = usage {
                    let generated = u.output_tokens.saturating_add(u.thought_tokens);
                    if generated > 0 && self.active_gen_secs >= 0.1 {
                        self.tokens_per_sec = Some(generated as f64 / self.active_gen_secs);
                        self.exact = true;
                    }
                } else if self.active_gen_secs >= 0.25 && self.est_tokens >= 2.0 {
                    self.tokens_per_sec = Some(self.est_tokens / self.active_gen_secs);
                    self.exact = false;
                }
                self.turn_active = false;
            }
            AgentEvent::ProcessExited { .. } => {
                self.pause_burst();
                self.turn_active = false;
            }
            _ => {}
        }
    }
}

/// Estimates BPE token count for live streaming deltas (~4 ASCII chars/tok, ~1.5 CJK/non-ASCII chars/tok).
fn estimate_text_tokens(text: &str) -> f64 {
    let mut ascii = 0usize;
    let mut non_ascii = 0usize;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    (ascii as f64 / 4.0) + (non_ascii as f64 / 1.5)
}

impl AsRef<TimelineItem> for TimelineItem {
    fn as_ref(&self) -> &Self {
        self
    }
}

#[derive(Debug, Clone)]
pub struct SessionViewSnapshot {
    pub record: SessionRecord,
    pub config: SessionConfigState,
    pub commands: Vec<SlashCommandInfo>,
    /// Per-item `Arc` enables O(1) structural sharing on streaming CoW updates so
    /// `Arc::make_mut` during active UI rendering never deep-clones historical turns.
    pub timeline: Arc<Vec<Arc<TimelineItem>>>,
    pub timeline_revision: u64,
    pub pending_permissions: Vec<PermissionRequest>,
    pub queued_prompts: Vec<QueuedPrompt>,
    pub connected: bool,
    pub generation_speed: GenerationSpeed,
}

impl SessionViewSnapshot {
    /// Returns a mutable reference to the timeline `Vec` via copy-on-write and advances
    /// `timeline_revision` so UI/persistence layers can skip work when unchanged.
    /// Cloning the outer `Vec` only bumps `Arc` refcounts without deep-cloning historical items.
    pub fn timeline_mut(&mut self) -> &mut Vec<Arc<TimelineItem>> {
        self.timeline_revision = self.timeline_revision.wrapping_add(1);
        Arc::make_mut(&mut self.timeline)
    }

    /// Appends a single `TimelineItem` wrapped in `Arc` and advances `timeline_revision`.
    pub fn push_timeline(&mut self, item: TimelineItem) {
        self.timeline_mut().push(Arc::new(item));
    }

    /// Returns a mutable reference to the last `TimelineItem`, copy-on-writing only that item.
    pub fn last_timeline_mut(&mut self) -> Option<&mut TimelineItem> {
        self.timeline_mut().last_mut().map(Arc::make_mut)
    }
}

#[derive(Debug, Clone)]
pub enum PreviewContent {
    Text {
        path: String,
        content: String,
        is_diff: bool,
    },
    Image {
        path: String,
        host_path: PathBuf,
    },
    Ppt {
        path: String,
        host_path: PathBuf,
    },
    Error {
        path: String,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum WorkbenchEvent {
    ProjectsChanged,
    SessionsChanged,
    SessionUpdated {
        session_id: String,
    },
    AgentAutoSwitched {
        session_id: String,
        to: AgentKind,
        inherited_turns: usize,
        fallback: bool,
    },
    CliHealthUpdated,
    DailyUsageUpdated,
    VaultChanged,
    /// Emitted when an Agent submits curated Markdown to `raw/` via `aio_wiki_save_raw`
    /// with `auto_cluster = true`, instructing the desktop app to trigger background
    /// clustering in the dedicated `WIKI_PROJECT_ID` session.
    WikiRawCaptured {
        rel_path: String,
        source_project_id: Option<String>,
        source_session_id: Option<String>,
    },
    TodosChanged,
    RemoteStatusChanged,
    /// Emitted when `open_session` discovers enabled project-scoped MCP server definitions
    /// inside an untrusted repository so the UI can ask the user for explicit per-project trust.
    ProjectMcpTrustRequired {
        project_id: String,
        project_name: String,
        server_names: Vec<String>,
    },
}

/// Applies an incoming `AgentEvent` onto the in-memory `SessionViewSnapshot`.
/// Pure state transition function so both live events and replayed events stay consistent.
pub fn apply_agent_event(snapshot: &mut SessionViewSnapshot, event: &AgentEvent) {
    match event {
        AgentEvent::SessionPersisted { session_id } => {
            snapshot.record.native_session_id = Some(session_id.clone());
        }
        AgentEvent::SessionInitialized {
            session_id,
            config,
            resumable,
            ..
        } => {
            snapshot.record.native_session_id = resumable.then(|| session_id.clone());
            // Preserve user-saved session preferences instead of overwriting them with
            // fresh process defaults; only fill gaps when not yet chosen.
            if snapshot.record.model_id.is_none() {
                snapshot.record.model_id = config.model.clone();
            }
            if snapshot.record.thought_level.is_none() {
                snapshot.record.thought_level = config.thought_level.clone();
            }
            if snapshot.record.mode_id.is_none() {
                snapshot.record.mode_id = config.mode.clone();
            }
            let mut merged_cfg = config.clone();
            if snapshot.record.model_id.is_some() {
                merged_cfg.model = snapshot.record.model_id.clone();
            }
            if snapshot.record.thought_level.is_some() {
                merged_cfg.thought_level = snapshot.record.thought_level.clone();
            }
            if snapshot.record.mode_id.is_some() {
                merged_cfg.mode = snapshot.record.mode_id.clone();
            }
            snapshot.config = merged_cfg;
            snapshot.connected = true;
            if matches!(snapshot.record.status, SessionStatus::Connecting) {
                snapshot.record.status = SessionStatus::Idle;
            }
        }
        AgentEvent::TitleUpdated { title } => {
            if !snapshot.record.title_locked && !title.trim().is_empty() {
                snapshot.record.title = title.clone();
            }
        }
        AgentEvent::AvailableCommands { commands } => {
            snapshot.commands = commands.clone();
        }
        AgentEvent::ConfigUpdated { config } => {
            if config.model.is_some() {
                snapshot.record.model_id = config.model.clone();
            }
            if config.thought_level.is_some() {
                snapshot.record.thought_level = config.thought_level.clone();
            }
            if config.mode.is_some() {
                snapshot.record.mode_id = config.mode.clone();
            }
            snapshot.config = config.clone();
        }
        AgentEvent::UserMessageReplayed { text } => {
            if !text.is_empty() {
                snapshot.push_timeline(TimelineItem::UserMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    text: text.clone(),
                    image_paths: Vec::new(),
                    vault_refs: Vec::new(),
                });
            }
        }
        AgentEvent::ThoughtDelta { text, message_id } => {
            let key = message_id.clone().unwrap_or_else(|| "thought".to_string());
            let matches_last = matches!(
                snapshot.timeline.last().map(Arc::as_ref),
                Some(TimelineItem::Thought { id, .. }) if *id == key
            );
            if matches_last
                && let Some(TimelineItem::Thought { text: buf, .. }) = snapshot.last_timeline_mut()
            {
                buf.push_str(text);
                return;
            }
            snapshot.push_timeline(TimelineItem::Thought {
                id: key,
                text: text.clone(),
            });
        }
        AgentEvent::MessageDelta { text, message_id } => {
            let key = message_id.clone().unwrap_or_else(|| "msg".to_string());
            let matches_last = matches!(
                snapshot.timeline.last().map(Arc::as_ref),
                Some(TimelineItem::AssistantMessage { id, .. }) if *id == key
            );
            if matches_last
                && let Some(TimelineItem::AssistantMessage { text: buf, .. }) =
                    snapshot.last_timeline_mut()
            {
                buf.push_str(text);
                return;
            }
            let active_agent = snapshot.record.agent_kind;
            snapshot.push_timeline(TimelineItem::AssistantMessage {
                id: key,
                text: text.clone(),
                agent_kind: Some(active_agent),
            });
        }
        AgentEvent::ToolCall { tool_call } => {
            let existing_idx = snapshot.timeline.iter().rposition(|item| {
                matches!(
                    item.as_ref(),
                    TimelineItem::ToolCall(tc) if tc.tool_call_id == tool_call.tool_call_id
                )
            });
            if let Some(idx) = existing_idx {
                let slot = &mut snapshot.timeline_mut()[idx];
                *slot = Arc::new(TimelineItem::ToolCall(tool_call.clone()));
            } else {
                snapshot.push_timeline(TimelineItem::ToolCall(tool_call.clone()));
            }
        }
        AgentEvent::PermissionRequested { request } => {
            snapshot.record.status = SessionStatus::WaitingPermission;
            snapshot.pending_permissions.push(request.clone());
            snapshot.push_timeline(TimelineItem::Permission {
                request: request.clone(),
                resolved_option: None,
            });
        }
        AgentEvent::PermissionResolved {
            request_id,
            option_id,
        } => {
            mark_permission_resolved(snapshot, request_id, option_id);
        }
        AgentEvent::UsageUpdated {
            context,
            turn_usage: _,
        } => {
            snapshot.record.context_used = context.used;
            if context.size > 0 {
                snapshot.record.context_size = context.size;
            }
        }
        AgentEvent::TurnFinished {
            stop_reason,
            usage,
            empty_reply,
        } => {
            if let Some(u) = usage {
                snapshot.record.total_input_tokens += u.input_tokens;
                snapshot.record.total_output_tokens += u.output_tokens;
                snapshot.record.total_thought_tokens += u.thought_tokens;
                snapshot.record.total_cached_tokens += u.cached_read_tokens;
            }
            if stop_reason == "compacted" {
                snapshot.record.status = SessionStatus::Idle;
                snapshot.record.last_error = None;
                snapshot.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Info,
                    message: "上下文已压缩，历史消息保留在会话中。".into(),
                });
            } else if stop_reason == "cancelled" {
                snapshot.record.status = SessionStatus::Interrupted;
                snapshot.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: "当前轮次已手动中断，保留已有进度，可继续发送消息。".to_string(),
                });
            } else if *empty_reply {
                snapshot.record.status = SessionStatus::Interrupted;
                snapshot.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: "本轮未收到回复内容，已保留进度，可直接继续发送。".to_string(),
                });
            } else {
                snapshot.record.status = SessionStatus::Idle;
                snapshot.record.last_error = None;
            }
        }
        AgentEvent::ProcessExited {
            code,
            stderr_tail,
            unexpected,
        } => {
            snapshot.connected = false;
            snapshot.pending_permissions.clear();
            if *unexpected {
                let msg = if stderr_tail.trim().is_empty() {
                    format!("Agent 进程意外退出 (code: {:?})，可基于原会话续接。", code)
                } else {
                    format!(
                        "Agent 进程意外退出 (code: {:?}): {}",
                        code,
                        stderr_tail.lines().last().unwrap_or_default().trim()
                    )
                };
                snapshot.record.status = SessionStatus::Error;
                snapshot.record.last_error = Some(msg.clone());
                snapshot.push_timeline(TimelineItem::SystemNotice {
                    level: NoticeLevel::Error,
                    message: msg,
                });
            } else if snapshot.record.status == SessionStatus::Running {
                snapshot.record.status = SessionStatus::Idle;
            }
        }
        AgentEvent::Error { message } => {
            snapshot.record.status = SessionStatus::Error;
            snapshot.record.last_error = Some(message.clone());
            snapshot.push_timeline(TimelineItem::SystemNotice {
                level: NoticeLevel::Error,
                message: message.clone(),
            });
        }
        AgentEvent::Notice { message } => {
            let trimmed = message.trim();
            if trimmed.is_empty() {
                return;
            }
            let duplicate = snapshot.timeline.iter().rev().take(6).any(|item| {
                matches!(
                    item.as_ref(),
                    TimelineItem::SystemNotice {
                        level: NoticeLevel::Warning,
                        message: existing,
                    } if existing == trimmed
                )
            });
            if duplicate {
                return;
            }
            let item = TimelineItem::SystemNotice {
                level: NoticeLevel::Warning,
                message: trimmed.to_owned(),
            };
            // Background notices (such as Codex MCP health warnings) can arrive mid-stream;
            // insert them before the trailing active Thought/AssistantMessage burst so subsequent
            // streaming deltas keep appending to the same reply bubble.
            if matches!(
                snapshot.record.status,
                SessionStatus::Running | SessionStatus::WaitingPermission
            ) {
                let mut insert_idx = snapshot.timeline.len();
                while insert_idx > 0
                    && matches!(
                        snapshot.timeline[insert_idx - 1].as_ref(),
                        TimelineItem::AssistantMessage { .. } | TimelineItem::Thought { .. }
                    )
                {
                    insert_idx -= 1;
                }
                snapshot.timeline_mut().insert(insert_idx, Arc::new(item));
            } else {
                snapshot.push_timeline(item);
            }
        }
    }
}

fn mark_permission_resolved(
    snapshot: &mut SessionViewSnapshot,
    request_id: &RpcId,
    option_id: &str,
) {
    snapshot
        .pending_permissions
        .retain(|r| &r.request_id != request_id);
    if let Some(idx) = snapshot.timeline.iter().rposition(|item| {
        matches!(
            item.as_ref(),
            TimelineItem::Permission { request, .. } if &request.request_id == request_id
        )
    }) && let TimelineItem::Permission {
        resolved_option, ..
    } = Arc::make_mut(&mut snapshot.timeline_mut()[idx])
    {
        *resolved_option = Some(option_id.to_string());
    }
    if snapshot.pending_permissions.is_empty()
        && snapshot.record.status == SessionStatus::WaitingPermission
    {
        snapshot.record.status = SessionStatus::Running;
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;
    use aio_agent::{ToolCallState, TurnUsage};
    use std::time::{Duration, Instant};

    #[test]
    fn excludes_tool_wait_and_calibrates_on_turn_finished() {
        let mut speed = GenerationSpeed::default();
        let t0 = Instant::now();

        // First streaming burst: 1.0s
        speed.observe_live_event(
            &AgentEvent::MessageDelta {
                text: "a".repeat(80),
                message_id: Some("m1".into()),
            },
            t0,
        );
        speed.observe_live_event(
            &AgentEvent::MessageDelta {
                text: "b".repeat(120),
                message_id: Some("m1".into()),
            },
            t0 + Duration::from_secs(1),
        );
        assert!(speed.tokens_per_sec.is_some());
        assert!(!speed.exact);

        // Long 30s tool execution should be excluded from active decode time
        speed.observe_live_event(
            &AgentEvent::ToolCall {
                tool_call: ToolCallState {
                    tool_call_id: "tc1".into(),
                    name: "bash".into(),
                    title: None,
                    kind: None,
                    status: "running".into(),
                    raw_input: None,
                    raw_output: None,
                    diff_preview: None,
                    locations: Vec::new(),
                },
            },
            t0 + Duration::from_secs(1),
        );

        // Second streaming burst after tool completes: 1.0s (total active decode = 2.0s)
        let t_resume = t0 + Duration::from_secs(31);
        speed.observe_live_event(
            &AgentEvent::MessageDelta {
                text: "c".repeat(80),
                message_id: Some("m2".into()),
            },
            t_resume,
        );
        speed.observe_live_event(
            &AgentEvent::MessageDelta {
                text: "d".repeat(80),
                message_id: Some("m2".into()),
            },
            t_resume + Duration::from_secs(1),
        );

        // Exact provider usage: 100 output + 40 thought = 140 tokens over 2.0s => 70.0 tok/s
        speed.observe_live_event(
            &AgentEvent::TurnFinished {
                stop_reason: "end_turn".into(),
                usage: Some(TurnUsage {
                    input_tokens: 500,
                    output_tokens: 100,
                    cached_read_tokens: 0,
                    cached_write_tokens: 0,
                    thought_tokens: 40,
                    total_tokens: 640,
                }),
                empty_reply: false,
            },
            t_resume + Duration::from_secs(1),
        );

        assert!(speed.exact);
        let tps = speed.tokens_per_sec.expect("calibrated tok/s");
        assert!((tps - 70.0).abs() < 0.01, "expected ~70 tok/s, got {tps}");
    }

    #[test]
    fn terminal_dock_side_defaults_to_bottom_and_rejects_invalid_values() {
        let prefs: UiPrefs = serde_json::from_str("{}").expect("empty prefs json");
        assert_eq!(prefs.terminal_dock_side, TerminalDockSide::Bottom);

        let right: UiPrefs =
            serde_json::from_str(r#"{"terminal_dock_side":"right"}"#).expect("right dock side");
        assert_eq!(right.terminal_dock_side, TerminalDockSide::Right);

        assert!(
            serde_json::from_str::<UiPrefs>(r#"{"terminal_dock_side":"left"}"#).is_err(),
            "unexpected dock side value must be rejected"
        );
    }

    #[test]
    fn busy_submit_delivery_defaults_to_queue_and_rejects_invalid_values() {
        let prefs: UiPrefs = serde_json::from_str("{}").expect("empty prefs json");
        assert_eq!(prefs.busy_submit_delivery, PromptDelivery::QueueIfBusy);
        assert_eq!(
            PromptDelivery::QueueIfBusy.opposite(),
            PromptDelivery::SteerImmediate
        );
        assert_eq!(
            PromptDelivery::SteerImmediate.opposite(),
            PromptDelivery::QueueIfBusy
        );

        let steer: UiPrefs = serde_json::from_str(r#"{"busy_submit_delivery":"steer_immediate"}"#)
            .expect("steer delivery");
        assert_eq!(steer.busy_submit_delivery, PromptDelivery::SteerImmediate);

        assert!(
            serde_json::from_str::<UiPrefs>(r#"{"busy_submit_delivery":"drop"}"#).is_err(),
            "unexpected busy_submit_delivery value must be rejected"
        );
    }

    #[test]
    fn mid_stream_notice_preserves_streaming_bubble_and_deduplicates() {
        let mut snap = SessionViewSnapshot {
            record: SessionRecord {
                id: "s1".into(),
                project_id: "p1".into(),
                agent_kind: AgentKind::Codex,
                native_session_id: None,
                title: "t".into(),
                cwd: ".".into(),
                worktree_branch: None,
                status: SessionStatus::Running,
                model_id: None,
                thought_level: None,
                mode_id: None,
                role_id: None,
                parent_iteration_session_id: None,
                context_used: 0,
                context_size: 0,
                total_input_tokens: 0,
                total_output_tokens: 0,
                total_thought_tokens: 0,
                total_cached_tokens: 0,
                last_error: None,
                pinned: false,
                archived: false,
                title_locked: false,
                created_at: String::new(),
                updated_at: String::new(),
            },
            config: SessionConfigState::default(),
            commands: Vec::new(),
            timeline: Arc::new(Vec::new()),
            timeline_revision: 0,
            pending_permissions: Vec::new(),
            queued_prompts: Vec::new(),
            connected: true,
            generation_speed: GenerationSpeed::default(),
        };

        apply_agent_event(
            &mut snap,
            &AgentEvent::MessageDelta {
                text: "Hello ".into(),
                message_id: Some("m1".into()),
            },
        );
        apply_agent_event(
            &mut snap,
            &AgentEvent::Notice {
                message: "MCP warning".into(),
            },
        );
        // Duplicate notice must be ignored.
        apply_agent_event(
            &mut snap,
            &AgentEvent::Notice {
                message: "MCP warning".into(),
            },
        );
        apply_agent_event(
            &mut snap,
            &AgentEvent::MessageDelta {
                text: "world".into(),
                message_id: Some("m1".into()),
            },
        );

        assert_eq!(snap.timeline.len(), 2);
        assert!(matches!(
            snap.timeline[0].as_ref(),
            TimelineItem::SystemNotice { message, .. } if message == "MCP warning"
        ));
        assert!(matches!(
            snap.timeline[1].as_ref(),
            TimelineItem::AssistantMessage { text, .. } if text == "Hello world"
        ));
    }
}
