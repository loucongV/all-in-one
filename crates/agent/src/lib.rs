//! Protocol-independent contract shared by the workbench and CLI adapters.
mod commands;
pub use commands::{AgentCommand, FastModeChange};
pub mod stdio_rpc;
pub mod types;
pub use types::*;

use aio_platform::ExecutionEnv;
use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Agy,
    Codex,
}

impl AgentKind {
    pub const ALL: [Self; 2] = [Self::Agy, Self::Codex];

    pub fn name(self) -> &'static str {
        match self {
            Self::Agy => "Agy",
            Self::Codex => "Codex",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Codex => "codex",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "agy" => Some(Self::Agy),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConfigKey {
    Mode,
    Model,
    ThoughtLevel,
}

#[derive(Debug, Clone, Default)]
pub struct AgentReport {
    pub health: CliHealth,
    pub quota: Option<QuotaSnapshot>,
    pub servers: Vec<McpServerSummary>,
    pub commands: Vec<SlashCommandInfo>,
    pub available_models: Vec<SelectOption>,
    pub config_dir: Option<String>,
    pub warnings: Vec<String>,
    pub probing: bool,
}

impl AgentReport {
    pub fn ready(&self) -> bool {
        self.health.signed_in == Some(true) && self.health.error.is_none()
    }

    pub fn state(&self) -> &'static str {
        if self.probing {
            return "探测中";
        }
        let health = &self.health;
        match (health.installed, health.signed_in, &health.error) {
            (false, _, None) => "未探测",
            (false, _, Some(_)) => "未安装或路径无效",
            (_, Some(false), _) => "未登录",
            (_, _, Some(_)) => "连接异常",
            (_, Some(true), _) => "已就绪",
            _ => "登录状态未知",
        }
    }
}

/// Per-session HTTP MCP server descriptor injected exclusively into privileged internal sessions
/// (such as AIO's global Bot) without touching any user-global or project MCP config files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerInjection {
    pub name: String,
    pub url: String,
    pub bearer_token: String,
}

pub struct Target<'a> {
    pub env: &'a ExecutionEnv,
    pub binary: &'a str,
    pub cwd: &'a str,
    pub mcp_servers: &'a [McpServerInjection],
}

impl<'a> Target<'a> {
    pub fn new(env: &'a ExecutionEnv, binary: &'a str, cwd: &'a str) -> Self {
        Self {
            env,
            binary,
            cwd,
            mcp_servers: &[],
        }
    }

    pub fn with_mcp_servers(mut self, mcp_servers: &'a [McpServerInjection]) -> Self {
        self.mcp_servers = mcp_servers;
        self
    }

    pub async fn home(&self) -> Result<String> {
        self.env.home_directory().await
    }
}

pub struct Connection {
    pub client: Arc<dyn AgentClient>,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
}

#[async_trait]
pub trait AgentProvider: Send + Sync {
    fn kind(&self) -> AgentKind;
    /// Default CLI binary name resolved from `PATH` when no explicit override is configured.
    fn default_binary(&self) -> &'static str {
        self.kind().id()
    }
    fn protocol(&self) -> &'static str;
    fn options(&self) -> SessionConfigState;
    fn commands(&self) -> &'static [AgentCommand] {
        &[]
    }
    fn full_access_mode(&self) -> Option<&'static str> {
        None
    }
    /// Whether this agent natively supports steering an active turn by sending
    /// another prompt RPC without cancelling the in-flight turn (e.g. `agy acp`).
    fn supports_live_steer(&self) -> bool {
        false
    }
    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()>;
    /// Lightweight quota-only fetch used by the unified periodic poller and manual refresh
    /// buttons so refreshing quota does not re-probe MCP servers, skills, or CLI health.
    async fn fetch_quota(&self, _target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        Ok(None)
    }
    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>>;
    async fn connect(&self, target: Target<'_>) -> Result<Connection>;
}

#[async_trait]
pub trait AgentClient: Send + Sync {
    /// Queue replay events and SessionInitialized before returning the initial configuration.
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState>;
    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()>;
    async fn prompt(&self, session_id: &str, input: PromptInput) -> Result<()>;
    async fn set_archived(&self, _session_id: &str, _archived: bool) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持原生归档")
    }
    async fn fork(&self, _session_id: &str, _cwd: &str) -> Result<NativeSessionSummary> {
        anyhow::bail!("当前 Agent 不支持会话分支")
    }
    async fn compact(&self, _session_id: &str) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持上下文压缩")
    }
    fn change_fast_mode(&self, _change: FastModeChange) -> Result<bool> {
        anyhow::bail!("当前 Agent 不支持快速模式")
    }
    async fn feedback(&self, _session_id: &str, _reason: &str) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持反馈")
    }
    fn cancel(&self, session_id: &str) -> Result<()>;
    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()>;
    async fn shutdown(&self);
}

pub fn choices(options: &[(&str, &str, &str)]) -> Vec<SelectOption> {
    options
        .iter()
        .map(|&(value, name, description)| SelectOption {
            value: value.into(),
            name: name.into(),
            description: Some(description.into()),
        })
        .collect()
}

pub fn effort_options() -> Vec<SelectOption> {
    choices(&[
        ("none", "关闭", "不使用额外推理"),
        ("low", "低", "快速响应，轻量推理"),
        ("medium", "中", "均衡速度与分析深度"),
        ("high", "高", "深度推理，适合复杂编码"),
        ("xhigh", "极高", "适合疑难架构"),
        ("max", "最大", "使用模型的最高推理强度"),
    ])
}
