//! In-process, scoped Streamable HTTP MCP Server (`aio_orchestrator` & `aio_workbench`).
//!
//! Security & isolation invariants:
//! - Never written to global CLI configs (`mcp_config.json`, `config.toml`) or project `.mcp.json`.
//! - `BOT_PROJECT_ID` sessions receive the `BotOrchestrator` token (workspace orchestration,
//!   wiki, todo, and zero-plaintext credential broker tools; plaintext `aio_get_secret` has been
//!   retired).
//! - Regular coding & wiki sessions always mount the per-session `aio_workbench` MCP server
//!   carrying zero-plaintext credential broker tools (`aio_ssh_exec`, `aio_db_query`,
//!   `aio_exec_with_secrets`) and `aio_wiki_save_raw`; `aio_todo_*` tools are gated by
//!   `AgentSettings::todo_mcp_enabled`.
//! - Regular sessions can ONLY invoke credential broker tools on credentials explicitly
//!   `@`-authorized by the user in that session (granted on actual prompt dispatch, never while
//!   queued, and revoked on session removal, archival, or project deletion).
//! - `BotOrchestrator` can invoke credential broker tools on non-production targets, or on
//!   production targets explicitly `@`-authorized in the active Bot session (revoked on
//!   `reset_bot_session` or Bot session deletion).
//! - For `ExecutionEnv::Local`, serves directly on `127.0.0.1:<ephemeral_port>/mcp`.
//! - For `ExecutionEnv::Wsl`, runs a multiplexed WSL-local loopback HTTP relay over `wsl.exe`
//!   stdin/stdout so WSL2 NAT & Windows Firewall never block MCP calls and concurrent long tool
//!   invocations never head-of-line block other WSL sessions.

mod broker;
mod policy;
mod protocol;
mod tools;
mod transport;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use aio_agent::McpServerInjection;
use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::service::WorkbenchService;

pub const BOT_MCP_SERVER_NAME: &str = "aio_orchestrator";
pub const SESSION_MCP_SERVER_NAME: &str = "aio_workbench";

pub const TOOL_SSH_EXEC: &str = "aio_ssh_exec";
pub const TOOL_DB_QUERY: &str = "aio_db_query";
pub const TOOL_EXEC_WITH_SECRETS: &str = "aio_exec_with_secrets";

/// Logical capability groups controlled by [`McpTokenScope::allows`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum McpToolGroup {
    BotOrchestration,
    Todo,
    WikiCapture,
    CredentialBroker,
    RoleMemory,
    IterationOrchestration,
}

/// Authorization scope attached to a Bearer token accepted by the in-process MCP server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum McpTokenScope {
    /// Exclusive to `BOT_PROJECT_ID`: workspace orchestration, wiki, todo, and credential broker.
    BotOrchestrator,
    /// Attached to a regular coding/wiki session: wiki capture, session-authorized credential
    /// broker tools, and (when `AgentSettings::todo_mcp_enabled` is true) `aio_todo_*`.
    Session {
        session_id: String,
        project_id: String,
    },
}

impl McpTokenScope {
    pub fn server_name(&self) -> &'static str {
        match self {
            Self::BotOrchestrator => BOT_MCP_SERVER_NAME,
            Self::Session { .. } => SESSION_MCP_SERVER_NAME,
        }
    }

    pub fn allows(&self, group: McpToolGroup, todo_mcp_enabled: bool) -> bool {
        match (self, group) {
            (
                Self::BotOrchestrator,
                McpToolGroup::RoleMemory | McpToolGroup::IterationOrchestration,
            ) => false,
            (Self::BotOrchestrator, _) => true,
            (Self::Session { .. }, McpToolGroup::BotOrchestration) => false,
            (Self::Session { .. }, McpToolGroup::Todo) => todo_mcp_enabled,
            (
                Self::Session { .. },
                McpToolGroup::WikiCapture
                | McpToolGroup::CredentialBroker
                | McpToolGroup::RoleMemory
                | McpToolGroup::IterationOrchestration,
            ) => true,
        }
    }
}

/// Explicitly user-authorized credential target granted to a session when the user attaches
/// `@主机`, `@数据库`, or `@密钥库` in the composer and the prompt is actually dispatched.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum AuthorizedCredentialRef {
    Host(Uuid),
    Database(String),
    Vault(String),
}

/// Strongly typed credential binding reference accepted by `aio_exec_with_secrets.env_bindings`
/// and emitted into zero-plaintext `@` wire prompts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CredentialBindingRef {
    Host(Uuid),
    Database(String),
    VaultPrimary(String),
    VaultField { id: String, field: String },
}

impl CredentialBindingRef {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix("host:") {
            let uuid = Uuid::parse_str(rest.trim())
                .with_context(|| format!("无效的 SSH 主机凭据引用：{raw}"))?;
            return Ok(Self::Host(uuid));
        }
        if let Some(rest) = trimmed.strip_prefix("db:") {
            let id = rest.trim();
            ensure!(!id.is_empty(), "无效的数据库凭据引用：{raw}");
            return Ok(Self::Database(id.to_owned()));
        }
        if let Some(rest) = trimmed.strip_prefix("vault:") {
            if let Some((id_part, field_part)) = rest.split_once(':') {
                let id = id_part.trim();
                let field = field_part.trim();
                ensure!(!id.is_empty(), "无效的密钥库凭据引用：{raw}");
                ensure!(
                    !field.is_empty(),
                    "无效的密钥库附加字段引用（冒号后字段名不能为空）：{raw}"
                );
                return Ok(Self::VaultField {
                    id: id.to_owned(),
                    field: field.to_owned(),
                });
            }
            let id = rest.trim();
            ensure!(!id.is_empty(), "无效的密钥库凭据引用：{raw}");
            return Ok(Self::VaultPrimary(id.to_owned()));
        }
        bail!(
            "不支持的凭据引用格式：{raw}（仅支持 host:<id>、db:<id>、vault:<id> 或 vault:<id>:<字段名>）"
        )
    }

    pub fn to_wire_ref(&self) -> String {
        match self {
            Self::Host(id) => format!("host:{id}"),
            Self::Database(id) => format!("db:{id}"),
            Self::VaultPrimary(id) => format!("vault:{id}"),
            Self::VaultField { id, field } => format!("vault:{id}:{field}"),
        }
    }

    pub fn to_authorized_ref(&self) -> AuthorizedCredentialRef {
        match self {
            Self::Host(id) => AuthorizedCredentialRef::Host(*id),
            Self::Database(id) => AuthorizedCredentialRef::Database(id.clone()),
            Self::VaultPrimary(id) | Self::VaultField { id, .. } => {
                AuthorizedCredentialRef::Vault(id.clone())
            }
        }
    }
}

/// Typed owner key for [`CredentialGrantStore`], preventing untyped `String` key conflation
/// between regular session IDs and the persistent Bot workspace.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CredentialGrantOwner {
    Session(String),
    BotWorkspace,
}

/// Separate lifecycle store for session/Bot credential authorization grants.
pub(crate) struct CredentialGrantStore {
    grants: RwLock<HashMap<CredentialGrantOwner, HashSet<AuthorizedCredentialRef>>>,
}

impl CredentialGrantStore {
    pub fn new() -> Self {
        Self {
            grants: RwLock::new(HashMap::new()),
        }
    }

    pub fn grant(&self, owner: CredentialGrantOwner, creds: &[AuthorizedCredentialRef]) {
        if creds.is_empty() {
            return;
        }
        let mut guard = self.grants.write().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(owner).or_default();
        for cred in creds {
            entry.insert(cred.clone());
        }
    }

    pub fn is_granted(&self, owner: &CredentialGrantOwner, cred: &AuthorizedCredentialRef) -> bool {
        self.grants
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(owner)
            .is_some_and(|set| set.contains(cred))
    }

    pub fn clear(&self, owner: &CredentialGrantOwner) {
        self.grants
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(owner);
    }
}

/// Thread-safe registry combining connection-scoped Bearer tokens and session-scoped credential
/// authorization grants with distinct lifecycles.
pub(crate) struct McpTokenRegistry {
    bot_token: String,
    session_tokens: RwLock<HashMap<String, McpTokenScope>>,
    credential_grants: CredentialGrantStore,
}

impl McpTokenRegistry {
    pub fn new(bot_token: String) -> Self {
        Self {
            bot_token,
            session_tokens: RwLock::new(HashMap::new()),
            credential_grants: CredentialGrantStore::new(),
        }
    }

    pub fn bot_token(&self) -> &str {
        &self.bot_token
    }

    pub fn resolve(&self, token: &str) -> Option<McpTokenScope> {
        if token.is_empty() {
            return None;
        }
        if token == self.bot_token {
            return Some(McpTokenScope::BotOrchestrator);
        }
        self.session_tokens
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(token)
            .cloned()
    }

    /// Issues a fresh per-session Bearer token, replacing any prior token issued for the same
    /// `session_id` so reconnects never accumulate stale tokens.
    pub fn issue_session_token(&self, session_id: &str, project_id: &str) -> String {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let mut guard = self
            .session_tokens
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, scope| match scope {
            McpTokenScope::Session {
                session_id: sid, ..
            } => sid != session_id,
            McpTokenScope::BotOrchestrator => true,
        });
        guard.insert(
            token.clone(),
            McpTokenScope::Session {
                session_id: session_id.to_owned(),
                project_id: project_id.to_owned(),
            },
        );
        token
    }

    pub fn revoke_session_token(&self, session_id: &str) {
        self.session_tokens
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, scope| match scope {
                McpTokenScope::Session {
                    session_id: sid, ..
                } => sid != session_id,
                McpTokenScope::BotOrchestrator => true,
            });
    }

    pub fn grant_credentials(
        &self,
        owner: CredentialGrantOwner,
        creds: &[AuthorizedCredentialRef],
    ) {
        self.credential_grants.grant(owner, creds);
    }

    pub fn is_credential_granted(
        &self,
        owner: &CredentialGrantOwner,
        cred: &AuthorizedCredentialRef,
    ) -> bool {
        self.credential_grants.is_granted(owner, cred)
    }

    pub fn clear_credentials(&self, owner: &CredentialGrantOwner) {
        self.credential_grants.clear(owner);
    }
}

struct LocalHttpServer {
    port: u16,
    task: JoinHandle<()>,
}

struct WslRelayHandle {
    port: u16,
    reader_task: JoinHandle<()>,
    writer_task: JoinHandle<()>,
    child: Arc<std::sync::Mutex<Option<Child>>>,
}

/// Manages the lifecycle of the in-process MCP server and any WSL loopback relays,
/// serving both Bot orchestration (`aio_orchestrator`) and per-session `aio_workbench` tools.
pub(crate) struct WorkbenchMcpHub {
    registry: Arc<McpTokenRegistry>,
    local: tokio::sync::Mutex<Option<LocalHttpServer>>,
    wsl_relays: tokio::sync::Mutex<HashMap<String, WslRelayHandle>>,
}

impl WorkbenchMcpHub {
    pub fn new() -> Self {
        let bot_token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let registry = Arc::new(McpTokenRegistry::new(bot_token));
        Self {
            registry,
            local: tokio::sync::Mutex::new(None),
            wsl_relays: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    pub async fn injection_for_bot(
        &self,
        env: &ExecutionEnv,
        service: &Arc<WorkbenchService>,
    ) -> Result<McpServerInjection> {
        let port = self.ensure_endpoint_port(env, service).await?;
        Ok(McpServerInjection::bearer_http(
            BOT_MCP_SERVER_NAME,
            format!("http://127.0.0.1:{port}/mcp"),
            self.registry.bot_token().to_owned(),
        ))
    }

    pub async fn injection_for_session(
        &self,
        env: &ExecutionEnv,
        service: &Arc<WorkbenchService>,
        session_id: &str,
        project_id: &str,
    ) -> Result<McpServerInjection> {
        let port = self.ensure_endpoint_port(env, service).await?;
        let token = self.registry.issue_session_token(session_id, project_id);
        Ok(McpServerInjection::bearer_http(
            SESSION_MCP_SERVER_NAME,
            format!("http://127.0.0.1:{port}/mcp"),
            token,
        ))
    }

    pub fn revoke_session_token(&self, session_id: &str) {
        self.registry.revoke_session_token(session_id);
    }

    pub fn grant_credentials(
        &self,
        owner: CredentialGrantOwner,
        creds: &[AuthorizedCredentialRef],
    ) {
        self.registry.grant_credentials(owner, creds);
    }

    pub fn clear_credentials(&self, owner: &CredentialGrantOwner) {
        self.registry.clear_credentials(owner);
    }

    #[cfg(test)]
    pub fn is_credential_granted_for_test(
        &self,
        owner: &CredentialGrantOwner,
        cred: &AuthorizedCredentialRef,
    ) -> bool {
        self.registry.is_credential_granted(owner, cred)
    }

    async fn ensure_endpoint_port(
        &self,
        env: &ExecutionEnv,
        service: &Arc<WorkbenchService>,
    ) -> Result<u16> {
        match env {
            ExecutionEnv::Local => self.ensure_local_server(service).await,
            ExecutionEnv::Wsl { distro } => self.ensure_wsl_relay(distro, service).await,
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
            .context("绑定本地 MCP 端口失败")?;
        let port = listener.local_addr()?.port();
        let registry = Arc::clone(&self.registry);
        let weak_svc = Arc::downgrade(service);

        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let reg = Arc::clone(&registry);
                let svc = weak_svc.clone();
                tokio::spawn(async move {
                    let _ = transport::handle_http_connection(stream, reg, svc).await;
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
            && !existing.reader_task.is_finished()
            && !existing.writer_task.is_finished()
        {
            return Ok(existing.port);
        }

        let env = ExecutionEnv::Wsl {
            distro: distro.to_owned(),
        };
        let mut child = env
            .spawn_stdio("python3", &["-u", "-c", transport::WSL_MCP_RELAY_PY], "/tmp")
            .with_context(|| format!("在 WSL ({distro}) 中启动 MCP 本地桥接失败（需要 python3）"))?
            .child;
        let mut stdin = child.stdin.take().context("WSL MCP relay missing stdin")?;
        let stdout = child.stdout.take().context("WSL MCP relay missing stdout")?;
        let mut lines = BufReader::new(stdout).lines();

        let first_line = tokio::time::timeout(Duration::from_secs(8), lines.next_line())
            .await
            .context("等待 WSL MCP 桥接端口超时")?
            .context("读取 WSL MCP 桥接端口失败")?
            .context("WSL MCP 桥接进程提前退出")?;
        let port: u16 = first_line
            .trim()
            .strip_prefix("PORT=")
            .and_then(|s| s.parse().ok())
            .with_context(|| format!("WSL MCP 桥接返回了无效端口：{first_line}"))?;

        let (resp_tx, mut resp_rx) = mpsc::channel::<String>(128);
        let writer_task = tokio::spawn(async move {
            while let Some(serialized) = resp_rx.recv().await {
                if stdin.write_all(serialized.as_bytes()).await.is_err()
                    || stdin.write_all(b"\n").await.is_err()
                    || stdin.flush().await.is_err()
                {
                    break;
                }
            }
        });

        let registry = Arc::clone(&self.registry);
        let weak_svc = Arc::downgrade(service);
        let child_arc = Arc::new(std::sync::Mutex::new(Some(child)));
        let child_for_cleanup = Arc::clone(&child_arc);
        let distro_name = distro.to_owned();
        let reader_task = tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let frame = match serde_json::from_str::<Value>(&line) {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::warn!(
                            distro = %distro_name,
                            %err,
                            "WSL MCP relay emitted malformed JSON frame; terminating relay to prevent desync"
                        );
                        break;
                    }
                };
                let frame_id = frame["id"].clone();
                let auth = frame["auth"].as_str().unwrap_or_default().to_owned();
                let body = frame["body"].as_str().unwrap_or_default().to_owned();
                let reg = Arc::clone(&registry);
                let svc = weak_svc.clone();
                let tx = resp_tx.clone();
                tokio::spawn(async move {
                    let (status, resp_body) =
                        protocol::dispatch_mcp_http_payload(&auth, &body, &reg, &svc).await;
                    let out = json!({
                        "id": frame_id,
                        "status": status,
                        "body": resp_body,
                    });
                    if let Ok(serialized) = serde_json::to_string(&out) {
                        let _ = tx.send(serialized).await;
                    }
                });
            }
            if let Ok(mut ch) = child_for_cleanup.lock()
                && let Some(mut child) = ch.take()
            {
                let _ = child.start_kill();
            }
        });

        guard.insert(
            distro.to_owned(),
            WslRelayHandle {
                port,
                reader_task,
                writer_task,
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
                relay.reader_task.abort();
                relay.writer_task.abort();
                if let Ok(mut ch) = relay.child.lock()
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

    use super::policy::is_production_label;
    use super::protocol::dispatch_mcp_http_payload;
    use super::{
        BOT_MCP_SERVER_NAME, CredentialBindingRef, McpTokenRegistry, SESSION_MCP_SERVER_NAME,
        TOOL_DB_QUERY, TOOL_EXEC_WITH_SECRETS, TOOL_SSH_EXEC,
    };
    use crate::service::WorkbenchService;

    #[test]
    fn production_label_detector_catches_chinese_english_and_numeric_suffix_tokens() {
        assert!(is_production_label("生产订单库", "", &[]));
        assert!(is_production_label("payment-prod-01", "", &[]));
        assert!(is_production_label("db-prod01", "", &[]));
        assert!(is_production_label("redis-prd2", "", &[]));
        assert!(is_production_label("redis-main", "线上环境", &[]));
        assert!(is_production_label("db-a", "", &["PRD".to_owned()]));
        assert!(!is_production_label("dev-mysql", "测试组", &["staging".to_owned()]));
        assert!(!is_production_label("product-catalog-dev", "研发", &[]));
    }

    #[test]
    fn credential_binding_ref_parses_valid_and_rejects_trailing_empty_field() {
        let host_id = uuid::Uuid::new_v4();
        let parsed = CredentialBindingRef::parse(&format!("host:{host_id}")).unwrap();
        assert_eq!(parsed, CredentialBindingRef::Host(host_id));
        assert_eq!(parsed.to_wire_ref(), format!("host:{host_id}"));

        assert_eq!(
            CredentialBindingRef::parse("db:mysql-1").unwrap(),
            CredentialBindingRef::Database("mysql-1".into())
        );
        assert_eq!(
            CredentialBindingRef::parse("vault:v1").unwrap(),
            CredentialBindingRef::VaultPrimary("v1".into())
        );
        assert_eq!(
            CredentialBindingRef::parse("vault:v1:AK").unwrap(),
            CredentialBindingRef::VaultField {
                id: "v1".into(),
                field: "AK".into(),
            }
        );

        for bad in ["", "host:not-a-uuid", "db:", "vault:", "vault:v1:", "vault::AK", "other:1"] {
            assert!(
                CredentialBindingRef::parse(bad).is_err(),
                "expected `{bad}` to be rejected"
            );
        }
    }

    #[tokio::test]
    async fn mcp_http_dispatcher_enforces_bearer_token_retires_plaintext_get_secret_and_scopes_tools()
    {
        let registry = std::sync::Arc::new(McpTokenRegistry::new("secret-token".to_owned()));
        let session_tok = registry.issue_session_token("sess-1", "proj-1");
        let weak: Weak<WorkbenchService> = Weak::new();

        let (status, _) = dispatch_mcp_http_payload(
            "Bearer wrong-token",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 401);

        // Bot token gets orchestrator tools + todo + wiki capture + 3 zero-plaintext broker tools
        // (and NEVER plaintext `aio_get_secret`).
        let (status, body) = dispatch_mcp_http_payload(
            "Bearer secret-token",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["serverInfo"]["name"], BOT_MCP_SERVER_NAME);

        let (status, body) = dispatch_mcp_http_payload(
            "Bearer secret-token",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let tools = v["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 21);
        assert!(tools.iter().any(|t| t["name"] == "aio_list_workspaces"));
        assert!(tools.iter().any(|t| t["name"] == "aio_send_weixin_image"));
        assert!(tools.iter().any(|t| t["name"] == "aio_wiki_search"));
        assert!(!tools.iter().any(|t| t["name"] == "aio_get_secret"));
        assert!(tools.iter().any(|t| t["name"] == "aio_todo_add"));
        assert!(tools.iter().any(|t| t["name"] == TOOL_SSH_EXEC));
        assert!(tools.iter().any(|t| t["name"] == TOOL_DB_QUERY));
        assert!(tools.iter().any(|t| t["name"] == TOOL_EXEC_WITH_SECRETS));

        // Session token gets todo tools, wiki save raw, and the 3 zero-plaintext broker tools.
        let auth_sess = format!("Bearer {session_tok}");
        let (status, body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["serverInfo"]["name"], SESSION_MCP_SERVER_NAME);

        let (status, body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/list"}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        let sess_tools = v["result"]["tools"].as_array().unwrap();
        assert_eq!(sess_tools.len(), 16);
        assert!(sess_tools.iter().all(|t| {
            let name = t["name"].as_str().unwrap();
            name.starts_with("aio_todo_")
                || name.starts_with("aio_role_memory_")
                || name.starts_with("aio_iter_")
                || matches!(
                    name,
                    "aio_wiki_save_raw" | TOOL_SSH_EXEC | TOOL_DB_QUERY | TOOL_EXEC_WITH_SECRETS
                )
        }));

        // Revoking the session invalidates its Bearer token immediately.
        registry.revoke_session_token("sess-1");
        let (status, _) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list"}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 401);
    }

    #[tokio::test]
    async fn session_mcp_binds_project_gates_todo_and_blocks_bot_only_tools() {
        let db = aio_platform::Database::open_in_memory().unwrap();
        let registry_agents = crate::AgentRegistry::new([
            std::sync::Arc::new(aio_agent_agy::Agy) as std::sync::Arc<dyn aio_agent::AgentProvider>,
            std::sync::Arc::new(aio_agent_codex::Codex),
            std::sync::Arc::new(aio_agent_claude::Claude),
            std::sync::Arc::new(aio_agent_kimi::Kimi),
        ])
        .unwrap();
        let svc = WorkbenchService::new(
            db,
            tokio::runtime::Handle::current(),
            registry_agents,
        )
        .unwrap();
        let proj = svc
            .add_project(
                "demo".into(),
                "/tmp/demo".into(),
                aio_platform::ExecutionEnv::Local,
            )
            .unwrap();
        let registry = std::sync::Arc::new(McpTokenRegistry::new("bot-secret".to_owned()));
        let sess_tok = registry.issue_session_token("sess-nonexistent", &proj.id);
        let auth_sess = format!("Bearer {sess_tok}");
        let weak = std::sync::Arc::downgrade(&svc);

        // Session token cannot call Bot-only tools.
        let (status, body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"aio_list_workspaces","arguments":{}}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);

        // Bot token cannot call retired plaintext `aio_get_secret`.
        let auth_bot = "Bearer bot-secret";
        let (status, body) = dispatch_mcp_http_payload(
            auth_bot,
            r#"{"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"aio_get_secret","arguments":{"kind":"vault","id":"v1"}}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);

        // Session token can add, list, and update todos scoped to its project.
        let (status, body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"aio_todo_add","arguments":{"title":"补齐日志脱敏","detail":"检查 stderr 输出","priority":"high","tags":["security"]}}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], false);

        let todos = svc.list_todos(Some(&proj.id));
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].title, "补齐日志脱敏");
        assert_eq!(todos[0].priority, crate::TodoPriority::High);

        let prefix = &todos[0].id[..8];
        let update_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "aio_todo_update",
                "arguments": { "id": prefix, "status": "done" }
            }
        })
        .to_string();
        let (status, body) =
            dispatch_mcp_http_payload(&auth_sess, &update_req, &registry, &weak).await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], false);
        assert_eq!(svc.open_todo_count(), 0);

        // Strict closed-enum validation rejects unknown scope/detail_level/section/kind/agent.
        for (tool, arguments) in [
            ("aio_todo_list", serde_json::json!({ "scope": "invalid_scope" })),
            ("aio_todo_list", serde_json::json!({ "scope": 123 })),
            (
                "aio_inspect_session",
                serde_json::json!({ "session_id": "s1", "detail_level": "everything" }),
            ),
            (
                "aio_create_session",
                serde_json::json!({ "project_id": proj.id, "agent": "unknown_cli" }),
            ),
            ("aio_wiki_list", serde_json::json!({ "section": "secret_dir" })),
            ("aio_vault_search", serde_json::json!({ "kind": "password" })),
        ] {
            let req = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 99,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments }
            })
            .to_string();
            let (status, body) =
                dispatch_mcp_http_payload(auth_bot, &req, &registry, &weak).await;
            assert_eq!(status, 200, "tool={tool}");
            let v: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                v["result"]["isError"], true,
                "expected strict rejection for tool={tool}, body={body}"
            );
        }

        // Disabling todo_mcp_enabled hides aio_todo_* from Session while keeping broker & wiki tools.
        let mut settings = svc.agent_settings();
        settings.todo_mcp_enabled = false;
        svc.save_agent_settings(settings).unwrap();

        let (status, list_body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":101,"method":"tools/list","params":{}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let listed: Value = serde_json::from_str(&list_body).unwrap();
        let names: Vec<&str> = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!names.contains(&"aio_todo_add"));
        assert!(names.contains(&"aio_wiki_save_raw"));
        assert!(names.contains(&TOOL_SSH_EXEC));
        assert!(names.contains(&TOOL_DB_QUERY));
        assert!(names.contains(&TOOL_EXEC_WITH_SECRETS));

        let (status, call_body) = dispatch_mcp_http_payload(
            &auth_sess,
            r#"{"jsonrpc":"2.0","id":102,"method":"tools/call","params":{"name":"aio_todo_add","arguments":{"title":"should fail"}}}"#,
            &registry,
            &weak,
        )
        .await;
        assert_eq!(status, 200);
        let v: Value = serde_json::from_str(&call_body).unwrap();
        assert_eq!(v["result"]["isError"], true);
    }
}
