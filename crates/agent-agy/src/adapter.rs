use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use aio_agent::*;
use aio_agent_acp::AcpSpawn;
use anyhow::{Result, ensure};
use async_trait::async_trait;
use serde_json::Value;

use crate::{AgyAcpClient, parse_usage_json};

pub struct Agy;

const ACP_ARGS: [&str; 2] = ["acp", "--stdio"];

/// Polls two futures concurrently without adding a crate dependency to `aio-agent-agy`.
async fn join2<A: Future, B: Future>(a: A, b: B) -> (A::Output, B::Output) {
    let mut a = Box::pin(a);
    let mut b = Box::pin(b);
    let mut out_a: Option<A::Output> = None;
    let mut out_b: Option<B::Output> = None;
    std::future::poll_fn(|cx: &mut Context<'_>| {
        if out_a.is_none()
            && let Poll::Ready(v) = Pin::as_mut(&mut a).poll(cx)
        {
            out_a = Some(v);
        }
        if out_b.is_none()
            && let Poll::Ready(v) = Pin::as_mut(&mut b).poll(cx)
        {
            out_b = Some(v);
        }
        if out_a.is_some() && out_b.is_some() {
            Poll::Ready((out_a.take().unwrap(), out_b.take().unwrap()))
        } else {
            Poll::Pending
        }
    })
    .await
}

fn spawn(binary: &str) -> AcpSpawn<'_> {
    AcpSpawn {
        binary,
        args: &ACP_ARGS,
        label: "agy acp",
        compact_command: None,
        compact_grace: false,
    }
}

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
        let (acp_res, usage_res) = join2(
            AgyAcpClient::connect_with_options(
                target.env,
                spawn(target.binary),
                root,
                &[],
                &target.env_overlay,
            ),
            target.env.exec_with_env(
                target.binary,
                &["usage", "--json"],
                None,
                &target.env_overlay,
            ),
        )
        .await;
        let (client, init, _) = acp_res?;
        report.health.auth_methods = init.auth_methods;
        client.shutdown().await;
        let usage = usage_res?;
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
        let (client, _, events) = AgyAcpClient::connect_with_options(
            target.env,
            spawn(target.binary),
            target.cwd,
            target.mcp_servers,
            &target.env_overlay,
        )
        .await?;
        Ok(Connection { client, events })
    }

    async fn fetch_quota(&self, target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        crate::discovery::fetch_quota_with_env(target.env, target.binary, &target.env_overlay)
            .await
            .map(Some)
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        let (client, _, _) = AgyAcpClient::connect_with_options(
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
        ensure!(
            !id.is_empty() && !id.starts_with('-'),
            "Agy 原生会话 ID 无效"
        );
        let out = target
            .env
            .exec_with_env(
                target.binary,
                &["conversations", "clean", "--yes", id],
                None,
                &target.env_overlay,
            )
            .await?;
        if out.success() {
            return Ok(());
        }
        let combined = format!("{} {}", out.stdout, out.stderr);
        let lower = combined.to_ascii_lowercase();
        if lower.contains("not found")
            || lower.contains("no such")
            || lower.contains("does not exist")
        {
            return Ok(());
        }
        anyhow::bail!(
            "agy conversations clean 失败 (code {:?}): {}",
            out.status_code,
            combined.trim()
        )
    }
}

// Launch arguments, URLs and environment values can all contain credentials.
// Later config layers override earlier ones.
fn append_servers(config: &Value, source: &str, report: &mut AgentReport) {
    let Some(servers) = config["mcpServers"].as_object() else {
        return;
    };
    for (name, server) in servers {
        if server["disabled"].as_bool() == Some(true) || server["enabled"].as_bool() == Some(false)
        {
            report.servers.retain(|s| s.name != *name);
            continue;
        }
        let transport = if server["command"].is_string() {
            "stdio"
        } else if server["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("sse"))
        {
            "SSE"
        } else if server["url"].is_string() || server["serverUrl"].is_string() {
            "HTTP"
        } else {
            "未知"
        };
        report.servers.retain(|s| s.name != *name);
        report.servers.push(McpServerSummary {
            name: name.clone(),
            transport: transport.into(),
            target: "已隐藏连接参数".into(),
            source: source.into(),
        });
    }
}
