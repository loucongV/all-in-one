use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    String(String),
}

impl std::fmt::Display for RpcId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Number(n) => write!(f, "{n}"),
            Self::String(s) => write!(f, "{s}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CliHealth {
    pub installed: bool,
    pub signed_in: Option<bool>,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub tier_name: Option<String>,
    pub auth_methods: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaBucket {
    pub id: String,
    pub name: String,
    pub window: String,
    pub remaining_fraction: f64,
    pub reset_time: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaGroup {
    pub name: String,
    pub description: Option<String>,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaSnapshot {
    pub fetched_at: String,
    pub groups: Vec<QuotaGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SelectOption {
    pub value: String,
    pub name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct SessionConfigState {
    #[serde(default)]
    pub fast_mode: Option<bool>,
    pub model: Option<String>,
    pub available_models: Vec<SelectOption>,
    pub thought_level: Option<String>,
    pub available_thought_levels: Vec<SelectOption>,
    pub mode: Option<String>,
    pub available_modes: Vec<SelectOption>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlashCommandInfo {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeSessionSummary {
    pub session_id: String,
    pub cwd: String,
    pub title: String,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolLocation {
    pub path: String,
    pub line: Option<u64>,
}

/// Closed-domain lifecycle classification of a [`ToolCallState`].
/// Preserves the raw wire `status` string on `ToolCallState` for backwards-compatible
/// SQLite deserialization while giving UI and orchestrator layers a single typed source of truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCallOutcome {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCallState {
    pub tool_call_id: String,
    pub name: String,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub status: String,
    pub locations: Vec<ToolLocation>,
    pub raw_input: Option<Value>,
    pub raw_output: Option<String>,
    pub diff_preview: Option<String>,
}

impl ToolCallState {
    pub fn outcome(&self) -> ToolCallOutcome {
        if self.status.eq_ignore_ascii_case("completed") {
            ToolCallOutcome::Completed
        } else if self.status.eq_ignore_ascii_case("failed")
            || self.status.eq_ignore_ascii_case("error")
        {
            ToolCallOutcome::Failed
        } else {
            ToolCallOutcome::Running
        }
    }

    pub fn is_running(&self) -> bool {
        self.outcome() == ToolCallOutcome::Running
    }

    pub fn is_failed(&self) -> bool {
        self.outcome() == ToolCallOutcome::Failed
    }
}

/// Canonical approval decision parsed from remote chat replies or Bot MCP tool calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    Allow,
    Deny,
    /// 1-based option index into `PermissionRequest::options`.
    OptionIndex(usize),
}

impl PermissionDecision {
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "y" | "yes" | "ok" | "allow" | "approve" | "允许" | "同意" | "放行" => {
                Some(Self::Allow)
            }
            "n" | "no" | "deny" | "reject" | "拒绝" | "取消" | "不许" => Some(Self::Deny),
            s if s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) => {
                let idx: usize = s.parse().ok()?;
                (idx >= 1).then_some(Self::OptionIndex(idx))
            }
            _ => None,
        }
    }

    pub fn resolve_option_id(self, perm: &PermissionRequest) -> Option<String> {
        match self {
            Self::Allow => perm.select_allow_option_id(),
            Self::Deny => perm.select_reject_option_id(),
            Self::OptionIndex(idx) => perm
                .options
                .get(idx.checked_sub(1)?)
                .map(|opt| opt.option_id.clone()),
        }
    }

    pub fn display_label(self) -> String {
        match self {
            Self::Allow => "allow".to_owned(),
            Self::Deny => "deny".to_owned(),
            Self::OptionIndex(idx) => idx.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    #[default]
    Unknown,
}

impl PermissionOptionKind {
    pub fn is_allow(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }

    pub fn is_reject(self) -> bool {
        matches!(self, Self::RejectOnce | Self::RejectAlways)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: Option<String>,
}

impl PermissionOption {
    /// Classifies an adapter-provided permission option into a strongly-typed decision kind
    /// so workbench auto-approval/rejection logic never relies on ad-hoc string matching.
    pub fn decision_kind(&self) -> PermissionOptionKind {
        let kind_l = self
            .kind
            .as_deref()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let id_l = self.option_id.to_ascii_lowercase();
        if kind_l.contains("reject")
            || id_l.contains("deny")
            || id_l.contains("reject")
            || id_l.contains("decline")
        {
            if kind_l.contains("always") || id_l.contains("always") {
                PermissionOptionKind::RejectAlways
            } else {
                PermissionOptionKind::RejectOnce
            }
        } else if kind_l.contains("allow") || id_l.contains("allow") || id_l.contains("accept") {
            if kind_l.contains("always") || id_l.contains("always") {
                PermissionOptionKind::AllowAlways
            } else {
                PermissionOptionKind::AllowOnce
            }
        } else {
            PermissionOptionKind::Unknown
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermissionRequest {
    pub request_id: RpcId,
    pub session_id: String,
    pub tool_call: ToolCallState,
    pub options: Vec<PermissionOption>,
}

impl PermissionRequest {
    pub fn select_allow_option_id(&self) -> Option<String> {
        self.options
            .iter()
            .find(|opt| opt.kind.is_some() && opt.decision_kind().is_allow())
            .or_else(|| {
                self.options
                    .iter()
                    .find(|opt| opt.decision_kind().is_allow())
            })
            .map(|opt| opt.option_id.clone())
    }

    pub fn select_reject_option_id(&self) -> Option<String> {
        self.options
            .iter()
            .find(|opt| opt.decision_kind().is_reject())
            .map(|opt| opt.option_id.clone())
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_read_tokens: u64,
    pub cached_write_tokens: u64,
    pub thought_tokens: u64,
    pub total_tokens: u64,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextUsage {
    pub used: u64,
    pub size: u64,
}

impl ContextUsage {
    pub fn ratio(&self) -> f32 {
        if self.size == 0 {
            0.0
        } else {
            (self.used as f64 / self.size as f64).clamp(0.0, 1.0) as f32
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub mime_type: String,
    pub base64_data: String,
    pub display_path: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PromptInput {
    pub text: String,
    pub images: Vec<ImageAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionPersisted {
        session_id: String,
    },
    SessionInitialized {
        resumable: bool,
        session_id: String,
        config: SessionConfigState,
        tier_name: Option<String>,
    },
    TitleUpdated {
        title: String,
    },
    AvailableCommands {
        commands: Vec<SlashCommandInfo>,
    },
    ConfigUpdated {
        config: SessionConfigState,
    },
    UserMessageReplayed {
        text: String,
    },
    ThoughtDelta {
        text: String,
        message_id: Option<String>,
    },
    MessageDelta {
        text: String,
        message_id: Option<String>,
    },
    ToolCall {
        tool_call: ToolCallState,
    },
    PermissionRequested {
        request: PermissionRequest,
    },
    PermissionResolved {
        request_id: RpcId,
        option_id: String,
    },
    UsageUpdated {
        context: ContextUsage,
        turn_usage: Option<TurnUsage>,
    },
    TurnFinished {
        stop_reason: String,
        usage: Option<TurnUsage>,
        empty_reply: bool,
    },
    ProcessExited {
        code: Option<i32>,
        stderr_tail: String,
        unexpected: bool,
    },
    Error {
        message: String,
    },
    /// Non-fatal diagnostic warning surfaced to the session timeline (e.g. an optional MCP
    /// server failing its startup handshake or requiring OAuth).
    Notice {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpServerSummary {
    pub name: String,
    pub transport: String,
    pub target: String,
    pub source: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_option_decision_kind_classifies_allow_and_reject_deterministically() {
        let req = PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: "s1".into(),
            tool_call: ToolCallState {
                tool_call_id: "t1".into(),
                name: "bash".into(),
                kind: None,
                title: None,
                status: "pending".into(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                diff_preview: None,
            },
            options: vec![
                PermissionOption {
                    option_id: "deny-once".into(),
                    name: "拒绝".into(),
                    kind: Some("reject_once".into()),
                },
                PermissionOption {
                    option_id: "accept-always".into(),
                    name: "始终允许".into(),
                    kind: Some("allow_always".into()),
                },
            ],
        };
        assert_eq!(req.options[0].decision_kind(), PermissionOptionKind::RejectOnce);
        assert_eq!(req.options[1].decision_kind(), PermissionOptionKind::AllowAlways);
        assert_eq!(req.select_allow_option_id().as_deref(), Some("accept-always"));
        assert_eq!(req.select_reject_option_id().as_deref(), Some("deny-once"));
    }
}
