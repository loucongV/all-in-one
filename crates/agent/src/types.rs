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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PermissionRequest {
    pub request_id: RpcId,
    pub session_id: String,
    pub tool_call: ToolCallState,
    pub options: Vec<PermissionOption>,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpServerSummary {
    pub name: String,
    pub transport: String,
    pub target: String,
    pub source: String,
}
