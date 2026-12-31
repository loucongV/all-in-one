//! Kimi Code CLI (`kimi acp`) adapter over the shared ACP stdio client.
mod discovery;
mod usage;

use aio_agent::*;
use aio_agent_acp::AcpSpawn;
use anyhow::{Result, ensure};
use async_trait::async_trait;

pub use aio_agent_acp::AcpClient as KimiAcpClient;
pub use discovery::{KNOWN_MODELS, parse_kimi_usages_json};

pub struct Kimi;

const ACP_ARGS: [&str; 1] = ["acp"];

fn spawn(binary: &str) -> AcpSpawn<'_> {
    AcpSpawn {
        binary,
        args: &ACP_ARGS,
        label: "kimi acp",
        compact_command: Some("/compact"),
        compact_grace: true,
    }
}

#[async_trait]
impl AgentProvider for Kimi {
    fn kind(&self) -> AgentKind {
        AgentKind::Kimi
    }

    fn protocol(&self) -> &'static str {
        "ACP"
    }

    fn full_access_mode(&self) -> Option<&'static str> {
        Some("yolo")
    }

    fn commands(&self) -> &'static [AgentCommand] {
        use AgentCommand::*;
        &[Fork, Compact, Reasoning, Model, Permissions]
    }

    fn options(&self) -> SessionConfigState {
        SessionConfigState {
            available_modes: choices(&[
                ("default", "请求批准", "工具执行前逐项手动确认"),
                ("plan", "规划模式", "只读规划，不执行任何工具"),
                ("auto", "自动放行安全操作", "自动批准安全操作，高风险操作仍需确认"),
                ("yolo", "完全访问权限", "自动批准全部操作，不再逐项确认"),
            ]),
            available_thought_levels: choices(&[
                ("low", "低", "快速响应，轻量思考"),
                ("high", "高", "默认深度思考"),
                ("max", "最大", "最长思考时间，适合疑难问题"),
            ]),
            available_models: KNOWN_MODELS
                .iter()
                .map(|(value, name)| SelectOption {
                    value: (*value).into(),
                    name: (*name).into(),
                    description: None,
                })
                .collect(),
            ..Default::default()
        }
    }

    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()> {
        discovery::probe(target, report).await
    }

    async fn fetch_quota(&self, target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        discovery::fetch_quota(target).await
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        let (client, _, _) = KimiAcpClient::connect_with_options(
            target.env,
            spawn(target.binary),
            target.cwd,
            &[],
            &target.env_overlay,
        )
        .await?;
        let sessions = client.list_sessions(target.cwd).await;
        client.shutdown().await;
        sessions
    }

    async fn delete_session(&self, target: Target<'_>, session_id: &str) -> Result<()> {
        let id = session_id.trim();
        ensure!(!id.is_empty(), "Kimi 原生会话 ID 不能为空");
        let (client, _, _) = KimiAcpClient::connect_with_options(
            target.env,
            spawn(target.binary),
            target.cwd,
            &[],
            &target.env_overlay,
        )
        .await?;
        let result = client.delete_session(id).await;
        client.shutdown().await;
        result
    }

    async fn connect(&self, target: Target<'_>) -> Result<Connection> {
        let (client, _, events) = KimiAcpClient::connect_with_options(
            target.env,
            spawn(target.binary),
            target.cwd,
            target.mcp_servers,
            &target.env_overlay,
        )
        .await?;
        Ok(usage::KimiSessionClient::wrap(
            client,
            events,
            target.env.clone(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kimi_declares_acp_protocol_with_yolo_full_access_and_compact_command() {
        assert_eq!(Kimi.protocol(), "ACP");
        assert_eq!(Kimi.full_access_mode(), Some("yolo"));
        assert!(Kimi.commands().contains(&AgentCommand::Compact));
        assert!(!Kimi.supports_live_steer());
        let options = Kimi.options();
        assert!(options.available_modes.iter().any(|m| m.value == "yolo"));
        assert!(options.available_thought_levels.iter().any(|t| t.value == "max"));
        assert!(!KNOWN_MODELS.is_empty());
        assert_eq!(
            spawn("kimi").compact_command,
            Some("/compact"),
            "Kimi compaction must be routed through its /compact slash command"
        );
    }
}
