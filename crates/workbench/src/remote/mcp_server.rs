//! In-process, Bot-exclusive Streamable HTTP MCP Server (`aio-orchestrator`).
//!
//! Security & isolation invariants:
//! - Never written to global CLI configs (`mcp_config.json`, `config.toml`) or project `.mcp.json`.
//! - Injected exclusively into `BOT_PROJECT_ID` sessions via per-session (`agy`) or per-process
//!   (`codex`) overrides with a random 32-byte per-launch `Bearer` token.
//! - For `ExecutionEnv::Local`, serves directly on `127.0.0.1:<ephemeral_port>/mcp`.
//! - For `ExecutionEnv::Wsl`, runs a lightweight WSL-local loopback HTTP relay over `wsl.exe`
//!   stdin/stdout so WSL2 NAT & Windows Firewall never block Bot MCP calls.
//! - Credential lookups strictly block production-tagged/named targets (`VaultEnv::Prod`,
//!   `prod`, `production`, `生产`, `线上`).

mod policy;
mod protocol;
mod tools;
mod transport;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use aio_agent::McpServerInjection;
use aio_platform::ExecutionEnv;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::service::WorkbenchService;

pub const BOT_MCP_SERVER_NAME: &str = "aio_orchestrator";

struct LocalHttpServer {
    port: u16,
    task: JoinHandle<()>,
}

struct WslRelayHandle {
    port: u16,
    task: JoinHandle<()>,
    child: Arc<tokio::sync::Mutex<Option<Child>>>,
}

/// Manages the lifecycle of the Bot-only in-process MCP server and any WSL loopback relays.
pub(crate) struct BotMcpHub {
    token: String,
    local: tokio::sync::Mutex<Option<LocalHttpServer>>,
    wsl_relays: tokio::sync::Mutex<HashMap<String, WslRelayHandle>>,
}

impl BotMcpHub {
    pub fn new() -> Self {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        Self {
            token,
            local: tokio::sync::Mutex::new(None),
            wsl_relays: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub async fn injection_for_env(
        &self,
        env: &ExecutionEnv,
        service: &Arc<WorkbenchService>,
    ) -> Result<McpServerInjection> {
        match env {
            ExecutionEnv::Local => {
                let port = self.ensure_local_server(service).await?;
                Ok(McpServerInjection {
                    name: BOT_MCP_SERVER_NAME.to_owned(),
                    url: format!("http://127.0.0.1:{port}/mcp"),
                    bearer_token: self.token.clone(),
                })
            }
            ExecutionEnv::Wsl { distro } => {
                let port = self.ensure_wsl_relay(distro, service).await?;
                Ok(McpServerInjection {
                    name: BOT_MCP_SERVER_NAME.to_owned(),
                    url: format!("http://127.0.0.1:{port}/mcp"),
                    bearer_token: self.token.clone(),
                })
            }
        }
    }

    async fn ensure_local_server(&self, service: &Arc<WorkbenchService>) -> Result<u16> {
        let mut guard = self.local.lock().await;
        if let Some(existing) = guard.as_ref()
            && !existing.task.is_finished()
        {
            return Ok(existing.port);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .context("绑定 Bot 本地 MCP 端口失败")?;
        let port = listener.local_addr()?.port();
        let token = self.token.clone();
        let weak_svc = Arc::downgrade(service);

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let tok = token.clone();
                let svc = weak_svc.clone();
                tokio::spawn(async move {
                    let _ = transport::handle_http_connection(stream, &tok, svc).await;
                });
            }
        });
        *guard = Some(LocalHttpServer { port, task });
        Ok(port)
    }

    async fn ensure_wsl_relay(
        &self,
        distro: &str,
        service: &Arc<WorkbenchService>,
    ) -> Result<u16> {
        let mut guard = self.wsl_relays.lock().await;
        if let Some(existing) = guard.get(distro)
            && !existing.task.is_finished()
        {
            return Ok(existing.port);
        }

        let env = ExecutionEnv::Wsl {
            distro: distro.to_owned(),
        };
        let mut child = env
            .spawn_stdio("python3", &["-u", "-c", transport::WSL_MCP_RELAY_PY], "/tmp")
            .with_context(|| format!("在 WSL ({distro}) 中启动 Bot MCP 本地桥接失败（需要 python3）"))?
            .child;
        let mut stdin = child.stdin.take().context("WSL MCP relay missing stdin")?;
        let stdout = child.stdout.take().context("WSL MCP relay missing stdout")?;
        let mut lines = BufReader::new(stdout).lines();

        let first_line = tokio::time::timeout(Duration::from_secs(8), lines.next_line())
            .await
            .context("等待 WSL Bot MCP 桥接端口超时")?
            .context("读取 WSL Bot MCP 桥接端口失败")?
            .context("WSL Bot MCP 桥接进程提前退出")?;
        let port: u16 = first_line
            .trim()
            .strip_prefix("PORT=")
            .and_then(|s| s.parse().ok())
            .with_context(|| format!("WSL Bot MCP 桥接返回了无效端口：{first_line}"))?;

        let token = self.token.clone();
        let weak_svc = Arc::downgrade(service);
        let child_arc = Arc::new(tokio::sync::Mutex::new(Some(child)));
        let task = tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let auth = frame["auth"].as_str().unwrap_or_default();
                let body = frame["body"].as_str().unwrap_or_default();
                let (status, resp_body) =
                    protocol::dispatch_mcp_http_payload(auth, body, &token, &weak_svc).await;
                let out = json!({
                    "id": frame["id"],
                    "status": status,
                    "body": resp_body,
                });
                if let Ok(serialized) = serde_json::to_string(&out)
                    && (stdin.write_all(serialized.as_bytes()).await.is_err()
                        || stdin.write_all(b"\n").await.is_err()
                        || stdin.flush().await.is_err())
                {
                    break;
                }
            }
        });

        guard.insert(
            distro.to_owned(),
            WslRelayHandle {
                port,
                task,
                child: child_arc,
            },
        );
        Ok(port)
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.local.try_lock()
            && let Some(srv) = guard.take()
        {
            srv.task.abort();
        }
        if let Ok(mut guard) = self.wsl_relays.try_lock() {
            for (_, relay) in guard.drain() {
                relay.task.abort();
                if let Ok(mut ch) = relay.child.try_lock()
                    && let Some(mut child) = ch.take()
                {
                    let _ = child.start_kill();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Weak;

    use serde_json::Value;

    use super::BOT_MCP_SERVER_NAME;
    use super::policy::is_production_label;
    use super::protocol::dispatch_mcp_http_payload;
    use crate::service::WorkbenchService;

    #[test]
    fn production_label_detector_catches_chinese_and_english_tokens() {
        assert!(is_production_label("生产订单库", "", &[]));
        assert!(is_production_label("payment-prod-01", "", &[]));
        assert!(is_production_label("redis-main", "线上环境", &[]));
        assert!(is_production_label("db-a", "", &["PRD".to_owned()]));
        assert!(!is_production_label("dev-mysql", "测试组", &["staging".to_owned()]));
        assert!(!is_production_label("product-catalog-dev", "研发", &[]));
    }

    #[tokio::test]
    async fn mcp_http_dispatcher_enforces_bearer_token_and_lists_all_tools() {
        let weak: Weak<WorkbenchService> = Weak::new();
        let (status, _) = dispatch_mcp_http_payload(
            "Bearer wrong-token",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            "secret-token",
            &weak,
        )
        .await;
        assert_eq!(status, 401);

        let (status, body) = dispatch_mcp_http_payload(
            "Bearer secret-token",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            "secret-token",
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["serverInfo"]["name"], BOT_MCP_SERVER_NAME);

        let (status, body) = dispatch_mcp_http_payload(
            "Bearer secret-token",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "secret-token",
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let tools = v["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 15);
        assert!(tools.iter().any(|t| t["name"] == "aio_list_workspaces"));
        assert!(tools.iter().any(|t| t["name"] == "aio_wiki_search"));
        assert!(tools.iter().any(|t| t["name"] == "aio_get_secret"));
    }
}
