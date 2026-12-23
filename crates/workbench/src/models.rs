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

/// Application color theme preference persisted in `UiPrefs`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub theme_mode: UiThemeMode,
    #[serde(default)]
    pub terminal: aio_terminal::TerminalSettings,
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
    pub ui_font_size: Option<u8>,
    pub selected_project_id: Option<String>,
    pub selected_session_id: Option<String>,
    #[serde(default)]
    pub onboarding_completed: bool,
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
    pub image_paths: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SessionViewSnapshot {
    pub record: SessionRecord,
    pub config: SessionConfigState,
    pub commands: Vec<SlashCommandInfo>,
    pub timeline: Arc<Vec<TimelineItem>>,
    pub timeline_revision: u64,
    pub pending_permissions: Vec<PermissionRequest>,
    pub queued_prompts: Vec<QueuedPrompt>,
    pub connected: bool,
}

impl SessionViewSnapshot {
    /// Returns a mutable reference to the timeline via copy-on-write and advances
    /// `timeline_revision` so UI/persistence layers can skip work when unchanged.
    pub fn timeline_mut(&mut self) -> &mut Vec<TimelineItem> {
        self.timeline_revision = self.timeline_revision.wrapping_add(1);
        Arc::make_mut(&mut self.timeline)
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
    VaultChanged,
    RemoteStatusChanged,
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
                snapshot.timeline_mut().push(TimelineItem::UserMessage {
                    id: uuid::Uuid::new_v4().to_string(),
                    text: text.clone(),
                    image_paths: Vec::new(),
                    vault_refs: Vec::new(),
                });
            }
        }
        AgentEvent::ThoughtDelta { text, message_id } => {
            let key = message_id.clone().unwrap_or_else(|| "thought".to_string());
            let timeline = snapshot.timeline_mut();
            if let Some(TimelineItem::Thought { id, text: buf }) = timeline.last_mut()
                && *id == key
            {
                buf.push_str(text);
                return;
            }
            timeline.push(TimelineItem::Thought {
                id: key,
                text: text.clone(),
            });
        }
        AgentEvent::MessageDelta { text, message_id } => {
            let key = message_id.clone().unwrap_or_else(|| "msg".to_string());
            let active_agent = snapshot.record.agent_kind;
            let timeline = snapshot.timeline_mut();
            if let Some(TimelineItem::AssistantMessage { id, text: buf, .. }) =
                timeline.last_mut()
                && *id == key
            {
                buf.push_str(text);
                return;
            }
            timeline.push(TimelineItem::AssistantMessage {
                id: key,
                text: text.clone(),
                agent_kind: Some(active_agent),
            });
        }
        AgentEvent::ToolCall { tool_call } => {
            let timeline = snapshot.timeline_mut();
            if let Some(existing) = timeline.iter_mut().rev().find_map(|item| {
                if let TimelineItem::ToolCall(tc) = item
                    && tc.tool_call_id == tool_call.tool_call_id
                {
                    return Some(tc);
                }
                None
            }) {
                *existing = tool_call.clone();
            } else {
                timeline.push(TimelineItem::ToolCall(tool_call.clone()));
            }
        }
        AgentEvent::PermissionRequested { request } => {
            snapshot.record.status = SessionStatus::WaitingPermission;
            snapshot.pending_permissions.push(request.clone());
            snapshot.timeline_mut().push(TimelineItem::Permission {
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
                snapshot.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Info,
                    message: "上下文已压缩，历史消息保留在会话中。".into(),
                });
            } else if stop_reason == "cancelled" {
                snapshot.record.status = SessionStatus::Interrupted;
                snapshot.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: "当前轮次已手动中断，保留已有进度，可继续发送消息。".to_string(),
                });
            } else if *empty_reply {
                snapshot.record.status = SessionStatus::Interrupted;
                snapshot.timeline_mut().push(TimelineItem::SystemNotice {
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
                snapshot.timeline_mut().push(TimelineItem::SystemNotice {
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
            snapshot.timeline_mut().push(TimelineItem::SystemNotice {
                level: NoticeLevel::Error,
                message: message.clone(),
            });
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
    for item in snapshot.timeline_mut().iter_mut().rev() {
        if let TimelineItem::Permission {
            request,
            resolved_option,
        } = item
            && &request.request_id == request_id
        {
            *resolved_option = Some(option_id.to_string());
            break;
        }
    }
    if snapshot.pending_permissions.is_empty()
        && snapshot.record.status == SessionStatus::WaitingPermission
    {
        snapshot.record.status = SessionStatus::Running;
    }
}
