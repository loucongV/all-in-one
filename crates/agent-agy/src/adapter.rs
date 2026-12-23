use aio_agent::*;
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::Value;

use crate::{AgyAcpClient, parse_usage_json};

pub struct Agy;

#[test]
fn mcp_summaries_omit_credentials_in_arguments_urls_and_environment() {
    let config = serde_json::json!({"mcpServers":{
        "local":{"command":"tool","args":["secret"],"env":{"TOKEN":"secret"}},
        "remote":{"url":"https://server/?token=secret"}
    }});
    let mut report = AgentReport::default();
    append_servers(&config, "test", &mut report);
    assert_eq!(report.servers.len(), 2);
    assert!(!format!("{report:?}").contains("secret"));
}

#[async_trait]
impl AgentProvider for Agy {
    fn kind(&self) -> AgentKind {
        AgentKind::Agy
    }
    fn protocol(&self) -> &'static str {
        "ACP"
    }

    fn full_access_mode(&self) -> Option<&'static str> {
        Some("auto")
    }

    fn supports_live_steer(&self) -> bool {
        true
    }

    fn options(&self) -> SessionConfigState {
        SessionConfigState {
            available_modes: choices(&[
                ("default", "请求批准", "编辑文件与执行命令前询问"),
                (
                    "accept-edits",
                    "自动编辑",
                    "自动批准文件修改，终端命令仍需确认",
                ),
                (
                    "auto",
                    "完全访问权限",
                    "自动执行文件修改与命令，不再逐项确认",
                ),
                ("plan", "规划模式", "仅分析与制定计划，不直接改动文件"),
            ]),
            available_thought_levels: effort_options(),
            ..Default::default()
        }
    }

    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()> {
        let home = target.home().await?;
        let config_dir = format!("{home}/.gemini/antigravity-cli");
        report.config_dir = Some(config_dir.clone());
        let root = target.cwd;
        for (path, source) in [
            (format!("{home}/.gemini/config/mcp_config.json"), "全局 MCP"),
            (format!("{config_dir}/settings.json"), "Agy 设置"),
            (format!("{root}/.mcp.json"), "项目 .mcp.json"),
            (format!("{root}/.gemini/mcp_config.json"), "项目 MCP"),
        ] {
            let raw = match target.env.read_file_bytes(&path, 2 * 1024 * 1024).await {
                Ok(bytes) => bytes,
                Err(err)
                    if err
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    continue;
                }
                Err(_) => {
                    report.warnings.push(format!("{source} 无法读取"));
                    continue;
                }
            };
            match serde_json::from_slice::<Value>(&raw) {
                Ok(config) => append_servers(&config, source, report),
                Err(_) => report.warnings.push(format!("{source} 无法解析")),
            }
        }
        let (client, init, _) = AgyAcpClient::connect(target.env, target.binary, root).await?;
        report.health.auth_methods = init.auth_methods;
        client.shutdown().await;
        let usage = target
            .env
            .exec(target.binary, &["usage", "--json"], None)
            .await?;
        let raw = usage.stdout.trim();
        let account = serde_json::from_str::<Value>(&raw[raw.find('{').unwrap_or(0)..]).ok();
        if !usage.success() || account.as_ref().is_some_and(|v| v["status"] == "ERROR") {
            let reason = format!("{} {}", raw, usage.stderr).to_ascii_lowercase();
            if [
                "not logged in",
                "unauthenticated",
                "agy login",
                "sign in",
                "not authenticated",
            ]
            .iter()
            .any(|s| reason.contains(s))
            {
                report.health.signed_in = Some(false);
                return Ok(());
            }
            anyhow::bail!("ACP 已连接，无法通过 agy usage 验证登录和配额");
        }
        report.quota = Some(parse_usage_json(raw)?);
        report.health.signed_in = Some(true);
        report.health.tier_name = account
            .as_ref()
            .and_then(|v| v.pointer("/command/data/tier/name"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(())
    }

    async fn connect(&self, target: Target<'_>) -> Result<Connection> {
        let (client, _, events) = AgyAcpClient::connect_with_mcp(
            target.env,
            target.binary,
            target.cwd,
            target.mcp_servers,
        )
        .await?;
        Ok(Connection { client, events })
    }

    async fn fetch_quota(&self, target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        crate::discovery::fetch_quota(target.env, target.binary)
            .await
            .map(Some)
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        let (client, _, _) = AgyAcpClient::connect(target.env, target.binary, target.cwd).await?;
        let sessions = client.list_sessions(target.cwd).await;
        client.shutdown().await;
        sessions
    }
}

// Launch arguments, URLs and environment values can all contain credentials.
fn append_servers(config: &Value, source: &str, report: &mut AgentReport) {
    let Some(servers) = config["mcpServers"].as_object() else {
        return;
    };
    for (name, server) in servers {
        if report.servers.iter().any(|s| s.name == *name) {
            continue;
        }
        let transport = if server["command"].is_string() {
            "stdio"
        } else if server["url"].is_string() || server["serverUrl"].is_string() {
            "HTTP"
        } else {
            "未知"
        };
        report.servers.push(McpServerSummary {
            name: name.clone(),
            transport: transport.into(),
            target: "已隐藏连接参数".into(),
            source: source.into(),
        });
    }
}

#[async_trait]
impl AgentClient for AgyAcpClient {
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState> {
        let started = match native_id {
            Some(id) => self.load_session(id, cwd).await?,
            None => self.new_session(cwd).await?,
        };
        Ok(started.config)
    }

    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()> {
        let id = match key {
            ConfigKey::Mode => "mode",
            ConfigKey::Model => "model",
            ConfigKey::ThoughtLevel => "thought_level",
        };
        if let Some(config) = self.set_config_option(session_id, id, value).await? {
            let applied = match key {
                ConfigKey::Mode => config.mode,
                ConfigKey::Model => config.model,
                ConfigKey::ThoughtLevel => config.thought_level,
            };
            ensure!(applied.as_deref() == Some(value), "Agy 未接受配置 {id}");
        }
        Ok(())
    }

    async fn prompt(&self, id: &str, input: PromptInput) -> Result<()> {
        AgyAcpClient::prompt(self, id, input).await.map(|_| ())
    }
    fn cancel(&self, id: &str) -> Result<()> {
        AgyAcpClient::cancel(self, id)
    }
    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()> {
        AgyAcpClient::respond_permission(self, id, option)
    }
    async fn shutdown(&self) {
        AgyAcpClient::shutdown(self).await;
    }
}
