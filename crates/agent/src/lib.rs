//! Protocol-independent contract shared by the workbench and CLI adapters.
pub mod types;
pub use types::*;

use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, ensure};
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

pub struct Target<'a> {
    pub env: &'a ExecutionEnv,
    pub binary: &'a str,
    pub cwd: &'a str,
}

impl Target<'_> {
    pub async fn home(&self) -> Result<String> {
        if !self.env.is_wsl() {
            return Ok(dirs::home_dir()
                .context("用户目录不可用")?
                .to_string_lossy()
                .into_owned());
        }
        let output = self.env.exec("printenv", &["HOME"], None).await?;
        ensure!(
            output.success() && output.stdout.trim().starts_with('/'),
            "无法读取 WSL 用户目录"
        );
        Ok(output.stdout.trim().to_owned())
    }
}

pub struct Connection {
    pub client: Arc<dyn AgentClient>,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
}

#[async_trait]
pub trait AgentProvider: Send + Sync {
    fn kind(&self) -> AgentKind;
    fn protocol(&self) -> &'static str;
    fn options(&self) -> SessionConfigState;
    fn full_access_mode(&self) -> Option<&'static str> {
        None
    }
    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()>;
    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>>;
    async fn connect(&self, target: Target<'_>) -> Result<Connection>;
}

#[async_trait]
pub trait AgentClient: Send + Sync {
    /// Queue replay events and SessionInitialized before returning the initial configuration.
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState>;
    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()>;
    async fn prompt(&self, session_id: &str, input: PromptInput) -> Result<()>;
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
