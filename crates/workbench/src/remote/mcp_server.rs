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

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use aio_agent::{AgentKind, McpServerInjection};
use aio_db::{DbKernel, DbPreset, RedisDeployMode, SqlWorkbenchStoreState};
use aio_platform::ExecutionEnv;
use aio_platform::ssh::Host;
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Child;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::models::{SessionStatus, SessionViewSnapshot};
use crate::remote::orchestrator::{
    InspectDetailLevel, build_l0_workspace_index, extract_session_content_for_bot,
};
use crate::service::{SwitchAgentOutcome, WorkbenchService};
use crate::vault::{VaultEntryKind, VaultEnv};
use crate::wiki::{
    create_raw_capture, ensure_wiki_layout, list_wiki_documents, read_wiki_document, search_wiki,
};

pub const BOT_MCP_SERVER_NAME: &str = "aio_orchestrator";
const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Tiny WSL-local HTTP/1.1 → stdin/stdout JSON-RPC relay so WSL CLIs talk to WSL `127.0.0.1`
/// while AIO handles every MCP call in-process on Windows (immune to NAT/Firewall).
const WSL_MCP_RELAY_PY: &str = r#"
import http.server, json, sys, threading

lock = threading.Lock()
req_id = 0

class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def log_message(self, fmt, *args):
        pass
    def do_GET(self):
        self.send_response(405)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def do_DELETE(self):
        self.send_response(204)
        self.send_header("Content-Length", "0")
        self.end_headers()
    def do_POST(self):
        global req_id
        if self.path.split("?")[0] != "/mcp":
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        auth = self.headers.get("Authorization", "")
        te = self.headers.get("Transfer-Encoding", "")
        if "chunked" in te.lower():
            chunks = []
            while True:
                size_line = self.rfile.readline().strip()
                if not size_line:
                    break
                size = int(size_line.split(b";")[0], 16)
                if size == 0:
                    self.rfile.readline()
                    break
                chunks.append(self.rfile.read(size))
                self.rfile.readline()
            body = b"".join(chunks).decode("utf-8", "replace")
        else:
            length = int(self.headers.get("Content-Length", "0") or "0")
            body = self.rfile.read(length).decode("utf-8", "replace") if length > 0 else ""
        with lock:
            req_id += 1
            frame = json.dumps({"id": req_id, "auth": auth, "body": body}, ensure_ascii=False)
            sys.stdout.write(frame + "\n")
            sys.stdout.flush()
            resp_line = sys.stdin.readline()
        if not resp_line:
            self.send_response(503)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        resp = json.loads(resp_line)
        status = int(resp.get("status", 200))
        payload = resp.get("body", "").encode("utf-8")
        self.send_response(status)
        if payload:
            self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        if payload:
            self.wfile.write(payload)

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
port = srv.server_address[1]
sys.stdout.write(f"PORT={port}\n")
sys.stdout.flush()
srv.serve_forever()
"#;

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
                    let _ = handle_http_connection(stream, &tok, svc).await;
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
            .spawn_stdio("python3", &["-u", "-c", WSL_MCP_RELAY_PY], "/tmp")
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
                    dispatch_mcp_http_payload(auth, body, &token, &weak_svc).await;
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

async fn handle_http_connection(
    mut stream: TcpStream,
    expected_token: &str,
    weak_svc: Weak<WorkbenchService>,
) -> Result<()> {
    let mut header_buf = Vec::with_capacity(4096);
    let mut byte = [0u8; 1];
    let header_end = loop {
        if header_buf.len() >= 16 * 1024 {
            write_http_response(&mut stream, 431, "").await?;
            return Ok(());
        }
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Ok(());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break header_buf.len();
        }
    };

    let header_str = String::from_utf8_lossy(&header_buf[..header_end]);
    let mut lines = header_str.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let raw_path = parts.next().unwrap_or_default();
    let path = raw_path.split('?').next().unwrap_or_default();

    let mut content_length: usize = 0;
    let mut is_chunked = false;
    let mut auth_header = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            match key.as_str() {
                "content-length" => content_length = val.parse().unwrap_or(0),
                "transfer-encoding" if val.to_ascii_lowercase().contains("chunked") => {
                    is_chunked = true;
                }
                "authorization" => auth_header = val.to_owned(),
                _ => {}
            }
        }
    }

    if path != "/mcp" {
        write_http_response(&mut stream, 404, "").await?;
        return Ok(());
    }
    if method == "GET" {
        write_http_response(&mut stream, 405, "").await?;
        return Ok(());
    }
    if method == "DELETE" {
        write_http_response(&mut stream, 204, "").await?;
        return Ok(());
    }
    if method != "POST" {
        write_http_response(&mut stream, 405, "").await?;
        return Ok(());
    }

    let body_bytes = if is_chunked {
        read_chunked_body(&mut stream).await?
    } else {
        if content_length > MAX_HTTP_BODY_BYTES {
            write_http_response(&mut stream, 413, "").await?;
            return Ok(());
        }
        let mut buf = vec![0u8; content_length];
        if content_length > 0 {
            stream.read_exact(&mut buf).await?;
        }
        buf
    };
    let body = String::from_utf8_lossy(&body_bytes);
    let (status, resp_body) =
        dispatch_mcp_http_payload(&auth_header, &body, expected_token, &weak_svc).await;
    write_http_response(&mut stream, status, &resp_body).await?;
    Ok(())
}

async fn read_chunked_body(stream: &mut TcpStream) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut size_line = Vec::new();
        let mut b = [0u8; 1];
        loop {
            if stream.read(&mut b).await? == 0 {
                bail!("unexpected EOF in chunked body");
            }
            size_line.push(b[0]);
            if size_line.ends_with(b"\r\n") {
                break;
            }
            if size_line.len() > 64 {
                bail!("invalid chunk size header");
            }
        }
        let size_str = String::from_utf8_lossy(&size_line)
            .trim()
            .split(';')
            .next()
            .unwrap_or_default()
            .to_owned();
        let chunk_len = usize::from_str_radix(&size_str, 16).context("invalid hex chunk size")?;
        if chunk_len == 0 {
            let mut crlf = [0u8; 2];
            let _ = stream.read_exact(&mut crlf).await;
            break;
        }
        if out.len() + chunk_len > MAX_HTTP_BODY_BYTES {
            bail!("chunked body too large");
        }
        let start = out.len();
        out.resize(start + chunk_len, 0);
        stream.read_exact(&mut out[start..]).await?;
        let mut crlf = [0u8; 2];
        stream.read_exact(&mut crlf).await?;
    }
    Ok(out)
}

async fn write_http_response(stream: &mut TcpStream, status: u16, body: &str) -> Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Internal Server Error",
    };
    let bytes = body.as_bytes();
    let header = if bytes.is_empty() {
        format!("HTTP/1.1 {status} {reason}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    } else {
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            bytes.len()
        )
    };
    stream.write_all(header.as_bytes()).await?;
    if !bytes.is_empty() {
        stream.write_all(bytes).await?;
    }
    stream.flush().await?;
    Ok(())
}

/// Validates Bearer auth and handles a single MCP JSON-RPC 2.0 request payload.
pub(crate) async fn dispatch_mcp_http_payload(
    auth_header: &str,
    body: &str,
    expected_token: &str,
    weak_svc: &Weak<WorkbenchService>,
) -> (u16, String) {
    let provided = auth_header
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.trim().strip_prefix("bearer "))
        .unwrap_or_default()
        .trim();
    if provided.is_empty() || provided != expected_token {
        return (
            401,
            json!({"error": "unauthorized: Bot-exclusive MCP token required"}).to_string(),
        );
    }

    let req: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(err) => {
            return (
                400,
                json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {"code": -32700, "message": format!("Parse error: {err}")}
                })
                .to_string(),
            );
        }
    };

    let method = req["method"].as_str().unwrap_or_default();
    let id = req.get("id").cloned();

    // JSON-RPC notifications have no `id` and expect HTTP 202 Accepted with empty body.
    if id.is_none() || method.starts_with("notifications/") {
        return (202, String::new());
    }
    let id = id.unwrap();

    let response = match method {
        "initialize" => {
            let client_ver = req
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("2025-03-26");
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": client_ver,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": BOT_MCP_SERVER_NAME,
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            })
        }
        "ping" => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": tool_definitions() }
        }),
        "tools/call" => {
            let tool_name = req
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = req
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match weak_svc.upgrade() {
                Some(svc) => match execute_mcp_tool(&svc, tool_name, &args).await {
                    Ok(text) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": format!("错误：{err}") }],
                            "isError": true
                        }
                    }),
                },
                None => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {"code": -32603, "message": "WorkbenchService 已关闭"}
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": -32601, "message": format!("Method not found: {other}")}
        }),
    };

    (200, response.to_string())
}

pub(crate) fn tool_definitions() -> Value {
    json!([
        {
            "name": "aio_list_workspaces",
            "description": "查看 AIO 中所有开发项目、活跃会话、运行状态与待审批列表（L0 全局总览）。",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "aio_inspect_session",
            "description": "读取指定开发会话的对话摘要（summary）、近期原文与工具报错（raw_recent）或最新完整回复（full_last_reply）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话完整 ID" },
                    "detail_level": {
                        "type": "string",
                        "enum": ["summary", "raw_recent", "full_last_reply"],
                        "default": "summary"
                    }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "aio_dispatch_task",
            "description": "向已有开发项目会话派发或追问任务，并自动监听其回报与审批。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话完整 ID" },
                    "prompt": { "type": "string", "description": "发送给该会话执行的清晰指令" }
                },
                "required": ["session_id", "prompt"]
            }
        },
        {
            "name": "aio_create_session",
            "description": "在指定开发项目中新建一个 AI 会话，可选指定 CLI（agy/codex）、标题及首条任务指令。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "目标项目完整 ID" },
                    "agent": { "type": "string", "enum": ["agy", "codex"], "description": "可选，指定使用的 CLI" },
                    "title": { "type": "string", "description": "可选，会话标题" },
                    "prompt": { "type": "string", "description": "可选，创建后立即派发的首条任务" }
                },
                "required": ["project_id"]
            }
        },
        {
            "name": "aio_check_diff",
            "description": "查看指定项目或会话 Worktree 的未提交 Git 变更文件列表。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "project_id": { "type": "string", "description": "可选，项目 ID" },
                    "session_id": { "type": "string", "description": "可选，会话 ID（优先使用其 Worktree 路径）" }
                }
            }
        },
        {
            "name": "aio_resolve_permission",
            "description": "放行或拒绝指定开发会话正在等待审批的工具权限请求。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "等待审批的会话 ID" },
                    "decision": { "type": "string", "description": "allow / deny 或 1 基选项序号" }
                },
                "required": ["session_id", "decision"]
            }
        },
        {
            "name": "aio_stop_session",
            "description": "中断指定开发会话当前正在执行的轮次。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话 ID" }
                },
                "required": ["session_id"]
            }
        },
        {
            "name": "aio_switch_agent",
            "description": "原地切换指定开发会话的底层 CLI（agy / codex），自动保留历史与工作区上下文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_id": { "type": "string", "description": "目标会话 ID" },
                    "agent": { "type": "string", "enum": ["agy", "codex"] }
                },
                "required": ["session_id", "agent"]
            }
        },
        {
            "name": "aio_wiki_list",
            "description": "列出 AIO 知识库（LLM Wiki）中的所有文档（wiki/、raw/、index.md），含标题、标签与摘要。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "enum": ["all", "wiki", "raw", "meta"], "default": "all" }
                }
            }
        },
        {
            "name": "aio_wiki_search",
            "description": "使用 AIO 知识库内置全文索引（FTS5/BM25 + 中文回退）检索相关文档片段。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "搜索关键词" },
                    "limit": { "type": "integer", "default": 10 }
                },
                "required": ["query"]
            }
        },
        {
            "name": "aio_wiki_read",
            "description": "读取指定知识库文档的完整 Markdown 原文与双向链接。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rel_path": { "type": "string", "description": "文档相对路径，例如 wiki/architecture/auth.md 或 index.md" }
                },
                "required": ["rel_path"]
            }
        },
        {
            "name": "aio_wiki_save_raw",
            "description": "向知识库收件箱 raw/ 投递一篇新的原始 Markdown 素材（自动过明文密钥检测，不直接改 wiki/ 编译层）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "素材标题" },
                    "body": { "type": "string", "description": "Markdown 正文（严禁包含明文密码或密钥）" }
                },
                "required": ["title", "body"]
            }
        },
        {
            "name": "aio_vault_search",
            "description": "搜索 AIO 常用片段与凭据库：常用命令、笔记、链接返回完整内容；加密凭据默认仅返回脱敏元数据（不含密码）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，按标题/标签/内容过滤" },
                    "kind": { "type": "string", "enum": ["all", "secret", "command", "note", "link"], "default": "all" }
                }
            }
        },
        {
            "name": "aio_list_hosts_and_databases",
            "description": "列出已配置的 SSH 主机与数据库（SQL/Redis）连接元数据（名称、分组/标签、地址、端口、用户名、库名，不含明文密码）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，按名称/地址/标签过滤" }
                }
            }
        },
        {
            "name": "aio_get_secret",
            "description": "按需读取单个非生产环境的加密凭据、SSH 主机密码或数据库密码。生产环境（prod/生产/线上）会被安全策略硬拦截；严禁将返回的明文回发微信或写入磁盘文件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["vault", "host", "database"] },
                    "id": { "type": "string", "description": "条目 ID（可先通过 aio_vault_search 或 aio_list_hosts_and_databases 获取）" }
                },
                "required": ["kind", "id"]
            }
        }
    ])
}

async fn execute_mcp_tool(
    service: &Arc<WorkbenchService>,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    match tool_name {
        "aio_list_workspaces" => {
            let projects = service.list_projects();
            let sessions: Vec<SessionViewSnapshot> = service
                .sessions
                .read()
                .expect("sessions lock")
                .values()
                .cloned()
                .collect();
            Ok(build_l0_workspace_index(&projects, &sessions, None, None))
        }
        "aio_inspect_session" => {
            let sid = required_str(args, "session_id")?;
            let level = match args["detail_level"].as_str().unwrap_or("summary") {
                "raw_recent" => InspectDetailLevel::RawRecent,
                "full_last_reply" => InspectDetailLevel::FullLastReply,
                _ => InspectDetailLevel::Summary,
            };
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let proj_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_else(|| "项目".to_owned());
            let cached = service
                .repo
                .load_session_ref_summaries()
                .ok()
                .and_then(|map| map.get(sid).cloned());
            Ok(extract_session_content_for_bot(
                &snap,
                &proj_name,
                level,
                cached.as_ref(),
            ))
        }
        "aio_dispatch_task" => {
            let sid = required_str(args, "session_id")?;
            let prompt = required_str(args, "prompt")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let proj_name = service
                .get_project(&snap.record.project_id)
                .map(|p| p.name)
                .unwrap_or_else(|| "项目".to_owned());
            let outcome = service.dispatch_from_bot_to_session(sid.to_owned(), prompt.to_owned());
            Ok(format!(
                "已派发到「{proj_name} / {}」（状态：{outcome:?}）。执行完成或需要审批时将自动回报。",
                snap.record.title
            ))
        }
        "aio_create_session" => {
            let project_id = required_str(args, "project_id")?;
            let project = service
                .get_project(project_id)
                .with_context(|| format!("找不到项目：{project_id}"))?;
            let kind = args["agent"]
                .as_str()
                .and_then(AgentKind::from_id)
                .unwrap_or_else(|| service.agent_settings().default);
            let title = args["title"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            let rec = service
                .create_session(project_id, kind, title, false, None, Vec::new())
                .await?;
            if let Some(prompt) = args["prompt"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let outcome =
                    service.dispatch_from_bot_to_session(rec.id.clone(), prompt.to_owned());
                Ok(format!(
                    "已在「{}」新建 {} 会话「{}」(id={}) 并派发首条任务（状态：{outcome:?}）。",
                    project.name,
                    kind.name(),
                    rec.title,
                    rec.id
                ))
            } else {
                Ok(format!(
                    "已在「{}」新建 {} 会话「{}」(id={})。",
                    project.name,
                    kind.name(),
                    rec.title,
                    rec.id
                ))
            }
        }
        "aio_check_diff" => {
            let sid = args["session_id"].as_str().filter(|s| !s.trim().is_empty());
            let pid = args["project_id"].as_str().filter(|s| !s.trim().is_empty());
            let (env, cwd, label) = if let Some(sid) = sid {
                let snap = service
                    .session_snapshot(sid)
                    .with_context(|| format!("找不到会话：{sid}"))?;
                let proj = service
                    .get_project(&snap.record.project_id)
                    .context("找不到所属项目")?;
                (proj.env, snap.record.cwd, format!("{} / {}", proj.name, snap.record.title))
            } else if let Some(pid) = pid {
                let proj = service
                    .get_project(pid)
                    .with_context(|| format!("找不到项目：{pid}"))?;
                (proj.env, proj.root_path, proj.name)
            } else {
                bail!("请提供 project_id 或 session_id");
            };
            let files = aio_platform::worktree::changed_files(&env, &cwd).await?;
            if files.is_empty() {
                Ok(format!("「{label}」工作区干净，暂无未提交改动。"))
            } else {
                let mut lines = vec![format!("「{label}」未提交改动（共 {} 个文件）：", files.len())];
                for f in files.iter().take(40) {
                    lines.push(format!("- [{}] {}", f.status, f.path));
                }
                if files.len() > 40 {
                    lines.push(format!("… 另有 {} 个文件省略", files.len() - 40));
                }
                Ok(lines.join("\n"))
            }
        }
        "aio_resolve_permission" => {
            let sid = required_str(args, "session_id")?;
            let decision = required_str(args, "decision")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            let perm = snap
                .pending_permissions
                .first()
                .context("该会话当前没有待审批请求")?;
            let opt_id = match decision.trim().to_ascii_lowercase().as_str() {
                "allow" | "approve" | "y" | "yes" | "允许" => perm
                    .select_allow_option_id()
                    .context("找不到可用的允许选项")?,
                "deny" | "reject" | "n" | "no" | "拒绝" => perm
                    .select_reject_option_id()
                    .context("找不到可用的拒绝选项")?,
                raw => {
                    let idx: usize = raw
                        .parse()
                        .with_context(|| format!("无效的审批决策：{decision}"))?;
                    perm.options
                        .get(idx.saturating_sub(1))
                        .map(|o| o.option_id.clone())
                        .context("审批选项序号超出范围")?
                }
            };
            service.respond_permission(sid, perm.request_id.clone(), &opt_id)?;
            Ok(format!(
                "已处理会话「{}」的审批请求（决策：{decision}）。",
                snap.record.title
            ))
        }
        "aio_stop_session" => {
            let sid = required_str(args, "session_id")?;
            let snap = service
                .session_snapshot(sid)
                .with_context(|| format!("找不到会话：{sid}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::WaitingPermission
            ) {
                service.cancel_turn(sid)?;
                Ok(format!("已发送中断指令，正在停止会话「{}」。", snap.record.title))
            } else {
                Ok(format!("会话「{}」当前未在执行。", snap.record.title))
            }
        }
        "aio_switch_agent" => {
            let sid = required_str(args, "session_id")?;
            let agent_str = required_str(args, "agent")?;
            let target = AgentKind::from_id(agent_str)
                .with_context(|| format!("不支持的 CLI：{agent_str}（仅支持 agy / codex）"))?;
            match service.request_switch_session_agent(sid, target)? {
                SwitchAgentOutcome::Switched { inherited_turns } => Ok(format!(
                    "已原地切换至 {}（下条消息自动继承最近 {inherited_turns} 轮上下文）。",
                    target.name()
                )),
                SwitchAgentOutcome::SummarizingBeforeSwitch { from, to, .. } => Ok(format!(
                    "正在由 {} 生成交接摘要，完成后自动切换至 {}。",
                    from.name(),
                    to.name()
                )),
            }
        }
        "aio_wiki_list" => {
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let section_filter = args["section"].as_str().unwrap_or("all");
            let docs = list_wiki_documents(&root)?;
            let filtered: Vec<_> = docs
                .into_iter()
                .filter(|d| match section_filter {
                    "wiki" => d.section == crate::wiki::WikiSection::Wiki,
                    "raw" => d.section == crate::wiki::WikiSection::Raw,
                    "meta" => d.section == crate::wiki::WikiSection::Meta,
                    _ => true,
                })
                .collect();
            if filtered.is_empty() {
                return Ok("知识库中暂无匹配文档。".to_owned());
            }
            let mut out = vec![format!("知识库文档（共 {} 篇）：", filtered.len())];
            for d in filtered.iter().take(60) {
                let tags = if d.tags.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", d.tags.join(", "))
                };
                out.push(format!(
                    "- `{}` | {}{} — {}",
                    d.rel_path, d.title, tags, d.summary
                ));
            }
            Ok(out.join("\n"))
        }
        "aio_wiki_search" => {
            let query = required_str(args, "query")?;
            let limit = args["limit"].as_u64().unwrap_or(10).clamp(1, 30) as usize;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let hits = search_wiki(&root, query, limit)?;
            if hits.is_empty() {
                return Ok(format!("知识库中未检索到与「{query}」相关的内容。"));
            }
            let mut out = vec![format!("知识库检索「{query}」（命中 {} 条）：", hits.len())];
            for h in hits {
                out.push(format!("- `{}` ({}): {}", h.rel_path, h.title, h.snippet));
            }
            Ok(out.join("\n"))
        }
        "aio_wiki_read" => {
            let rel_path = required_str(args, "rel_path")?;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let docs = list_wiki_documents(&root)?;
            let doc = read_wiki_document(&root, rel_path, &docs)?;
            let mut out = format!("# {} (`{}`)\n\n{}", doc.summary.title, doc.summary.rel_path, doc.content);
            if !doc.backlinks.is_empty() {
                let links: Vec<String> = doc
                    .backlinks
                    .iter()
                    .map(|l| format!("`{}` ({})", l.rel_path, l.title))
                    .collect();
                out.push_str(&format!("\n\n---\n反向引用：{}", links.join("、")));
            }
            Ok(out)
        }
        "aio_wiki_save_raw" => {
            let title = required_str(args, "title")?;
            let body = required_str(args, "body")?;
            let root = service.wiki_root();
            ensure_wiki_layout(&root)?;
            let rel_path = create_raw_capture(&root, title, body)?;
            let _ = service
                .events_tx
                .send(crate::models::WorkbenchEvent::VaultChanged);
            Ok(format!("已将原始素材保存到知识库收件箱：`{rel_path}`。"))
        }
        "aio_vault_search" => {
            let query = args["query"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let kind_filter = args["kind"].as_str().unwrap_or("all");
            let entries = service.list_vault_entries();
            let matched: Vec<_> = entries
                .into_iter()
                .filter(|e| {
                    let kind_ok = match kind_filter {
                        "secret" => e.kind == VaultEntryKind::Secret,
                        "command" => e.kind == VaultEntryKind::Command,
                        "note" => e.kind == VaultEntryKind::Note,
                        "link" => e.kind == VaultEntryKind::Link,
                        _ => true,
                    };
                    if !kind_ok {
                        return false;
                    }
                    if query.is_empty() {
                        return true;
                    }
                    e.title.to_ascii_lowercase().contains(&query)
                        || e.content.to_ascii_lowercase().contains(&query)
                        || e.notes.to_ascii_lowercase().contains(&query)
                        || e.target.to_ascii_lowercase().contains(&query)
                        || e.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
                })
                .collect();
            if matched.is_empty() {
                return Ok("片段与凭据库中未找到匹配条目。".to_owned());
            }
            let mut out = vec![format!("片段与凭据库（共 {} 条）：", matched.len())];
            for e in matched.iter().take(40) {
                let env_tag = e.env.map(VaultEnv::badge_text).unwrap_or("UNSET");
                let tags = if e.tags.is_empty() {
                    String::new()
                } else {
                    format!(" tags=[{}]", e.tags.join(","))
                };
                if e.kind == VaultEntryKind::Secret {
                    let user_part = if e.username.trim().is_empty() {
                        String::new()
                    } else {
                        format!(" user={}", e.username)
                    };
                    let host_part = if e.target.trim().is_empty() {
                        String::new()
                    } else {
                        format!(" target={}", e.target)
                    };
                    let prod_note = if e.env == Some(VaultEnv::Prod) {
                        " [PROD·禁MCP取密]"
                    } else {
                        ""
                    };
                    out.push(format!(
                        "- id=`{}` | [加密凭据/{env_tag}{prod_note}] {}{}{}{}",
                        e.id, e.title, user_part, host_part, tags
                    ));
                } else {
                    let body = if e.content.trim().is_empty() {
                        e.target.trim()
                    } else {
                        e.content.trim()
                    };
                    out.push(format!(
                        "- id=`{}` | [{}/{env_tag}] {}{}\n  内容：{}",
                        e.id,
                        e.kind.label_zh(),
                        e.title,
                        tags,
                        body
                    ));
                }
            }
            Ok(out.join("\n"))
        }
        "aio_list_hosts_and_databases" => {
            let query = args["query"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let mut sections = Vec::new();

            // SSH Hosts (masked metadata only)
            let hosts = service.load_hosts().unwrap_or_default();
            let matched_hosts: Vec<&Host> = hosts
                .iter()
                .filter(|h| {
                    query.is_empty()
                        || h.name.to_ascii_lowercase().contains(&query)
                        || h.address.to_ascii_lowercase().contains(&query)
                        || h.group.to_ascii_lowercase().contains(&query)
                        || h.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
                })
                .collect();
            if !matched_hosts.is_empty() {
                let mut lines = vec![format!("## SSH 主机（{} 台，脱敏元数据）", matched_hosts.len())];
                for h in matched_hosts.iter().take(40) {
                    let prod = if is_production_label(&h.name, &h.group, &h.tags) {
                        " [PROD·禁MCP取密]"
                    } else {
                        ""
                    };
                    lines.push(format!(
                        "- id=`{}` | {} ({}@{}:{}, auth={}, group={}, tags=[{}]){prod}",
                        h.id,
                        h.name,
                        h.user,
                        h.address,
                        h.port,
                        h.auth.label(),
                        h.group,
                        h.tags.join(",")
                    ));
                }
                sections.push(lines.join("\n"));
            }

            // SQL & Redis Databases (masked metadata only)
            let db_store = SqlWorkbenchStoreState::load(service.database());
            let kernel = DbKernel::new(DbKernel::default_data_dir());
            let sql_sources = kernel.manager().sources().unwrap_or_default();
            let mut db_lines = Vec::new();
            for s in &sql_sources {
                let tags = db_store
                    .tags_by_source
                    .get(&s.id)
                    .cloned()
                    .unwrap_or_default();
                let matches_q = query.is_empty()
                    || s.name.to_ascii_lowercase().contains(&query)
                    || s.host.to_ascii_lowercase().contains(&query)
                    || s.database.to_ascii_lowercase().contains(&query)
                    || tags.iter().any(|t| t.to_ascii_lowercase().contains(&query));
                if !matches_q {
                    continue;
                }
                let engine = DbPreset::from_source(s)
                    .map(DbPreset::label)
                    .unwrap_or_else(|| s.driver.display_name());
                let prod = if is_production_label(&s.name, "", &tags) {
                    " [PROD·禁MCP取密]"
                } else {
                    ""
                };
                let port = s
                    .port
                    .or_else(|| DbPreset::from_source(s).and_then(DbPreset::default_port))
                    .map(|p| format!(":{p}"))
                    .unwrap_or_default();
                db_lines.push(format!(
                    "- id=`{}` | [{}] {} ({}{}/{}, user={}, read_only={}, tags=[{}]){prod}",
                    s.id,
                    engine,
                    s.name,
                    s.host,
                    port,
                    s.database,
                    s.user,
                    s.read_only,
                    tags.join(",")
                ));
            }
            for r in &db_store.redis_sources {
                let matches_q = query.is_empty()
                    || r.name.to_ascii_lowercase().contains(&query)
                    || r.host.to_ascii_lowercase().contains(&query)
                    || r.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query));
                if !matches_q {
                    continue;
                }
                let engine = if r.mode == RedisDeployMode::Cluster {
                    "Redis Cluster"
                } else {
                    "Redis"
                };
                let prod = if is_production_label(&r.name, "", &r.tags) {
                    " [PROD·禁MCP取密]"
                } else {
                    ""
                };
                db_lines.push(format!(
                    "- id=`{}` | [{}] {} ({}:{}/db{}, user={}, read_only={}, tags=[{}]){prod}",
                    r.id,
                    engine,
                    r.name,
                    r.host,
                    r.port,
                    r.db,
                    r.username,
                    r.read_only,
                    r.tags.join(",")
                ));
            }
            if !db_lines.is_empty() {
                sections.push(format!(
                    "## 数据库连接（{} 个，脱敏元数据）\n{}",
                    db_lines.len(),
                    db_lines.join("\n")
                ));
            }

            if sections.is_empty() {
                Ok("暂无匹配的 SSH 主机或数据库连接。".to_owned())
            } else {
                Ok(sections.join("\n\n"))
            }
        }
        "aio_get_secret" => {
            let kind = required_str(args, "kind")?;
            let id = required_str(args, "id")?;
            resolve_non_prod_secret(service, kind, id)
        }
        other => bail!("未知的 MCP 工具：{other}"),
    }
}

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("缺少必填参数：{key}"))
}

/// Returns true if the target's name, group, or tags indicate a production environment.
pub(crate) fn is_production_label(name: &str, group: &str, tags: &[String]) -> bool {
    let check_text = |raw: &str| -> bool {
        let lower = raw.to_ascii_lowercase();
        if raw.contains("生产") || raw.contains("线上") || raw.contains("正式") {
            return true;
        }
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| matches!(tok, "prod" | "production" | "prd" | "live"))
    };
    check_text(name) || check_text(group) || tags.iter().any(|t| check_text(t))
}

const SECRET_HYGIENE_WARNING: &str =
    "\n\n⚠ 安全约束：严禁将此明文凭据发送到微信，严禁写入 MEMORY.md / NOTES.md / 知识库或任何源码文件。";

fn resolve_non_prod_secret(
    service: &Arc<WorkbenchService>,
    kind: &str,
    id: &str,
) -> Result<String> {
    match kind {
        "vault" => {
            let entry = service
                .get_vault_entry(id)
                .with_context(|| format!("找不到凭据条目：{id}"))?;
            if entry.env == Some(VaultEnv::Prod)
                || is_production_label(&entry.title, "", &entry.tags)
            {
                bail!(
                    "安全策略拦截：凭据「{}」属于生产环境，禁止通过 Bot MCP 读取明文。请在桌面端使用 @凭据 手动确认授权。",
                    entry.title
                );
            }
            if entry.kind != VaultEntryKind::Secret {
                let body = if entry.content.trim().is_empty() {
                    entry.target.trim()
                } else {
                    entry.content.trim()
                };
                return Ok(format!(
                    "条目「{}」（{}）非加密凭据：\n{}",
                    entry.title,
                    entry.kind.label_zh(),
                    body
                ));
            }
            let payload = service
                .load_vault_secret(&entry.id)?
                .context("未在系统加密库中找到该凭据的密文")?;
            let mut lines = vec![format!(
                "凭据「{}」（环境：{}）：",
                entry.title,
                entry.env.map(VaultEnv::badge_text).unwrap_or("UNSET")
            )];
            if !entry.target.trim().is_empty() {
                lines.push(format!("- 目标：{}", entry.target));
            }
            if !entry.username.trim().is_empty() {
                lines.push(format!("- 账号：{}", entry.username));
            }
            lines.push(format!("- 密文：{}", payload.primary));
            for field in &payload.extras {
                lines.push(format!("- {}：{}", field.label, field.value));
            }
            Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")))
        }
        "host" => {
            let target_uuid = Uuid::parse_str(id).with_context(|| format!("无效的主机 ID：{id}"))?;
            let hosts = service.load_hosts()?;
            let host = hosts
                .iter()
                .find(|h| h.id == target_uuid)
                .with_context(|| format!("找不到 SSH 主机：{id}"))?;
            if is_production_label(&host.name, &host.group, &host.tags) {
                bail!(
                    "安全策略拦截：SSH 主机「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @主机 手动授权。",
                    host.name
                );
            }
            let secret = aio_platform::ssh::read_secret(host)?
                .map(|z| z.as_str().to_owned())
                .unwrap_or_default();
            let mut lines = vec![
                format!("SSH 主机「{}」：", host.name),
                format!("- 地址：{}:{}", host.address, host.port),
                format!("- 用户：{}", host.user),
                format!("- 认证方式：{}", host.auth.label()),
            ];
            if !host.identity.trim().is_empty() {
                lines.push(format!("- 私钥路径：{}", host.identity));
            }
            if !secret.is_empty() {
                lines.push(format!("- 密码/口令：{secret}"));
            } else {
                lines.push("- 密码/口令：（未保存或使用 Agent/免密私钥）".to_owned());
            }
            Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")))
        }
        "database" => {
            let db_store = SqlWorkbenchStoreState::load(service.database());
            let kernel = DbKernel::new(DbKernel::default_data_dir());
            let sql_sources = kernel.manager().sources().unwrap_or_default();

            if let Some(src) = sql_sources.iter().find(|s| s.id == id) {
                let tags = db_store
                    .tags_by_source
                    .get(&src.id)
                    .cloned()
                    .unwrap_or_default();
                if is_production_label(&src.name, "", &tags) {
                    bail!(
                        "安全策略拦截：数据库「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @数据库 手动授权。",
                        src.name
                    );
                }
                let pw = kernel
                    .secrets()
                    .load(&src.id)?
                    .map(|z| z.as_str().to_owned())
                    .unwrap_or_default();
                let engine = DbPreset::from_source(src)
                    .map(DbPreset::label)
                    .unwrap_or_else(|| src.driver.display_name());
                let port = src
                    .port
                    .or_else(|| DbPreset::from_source(src).and_then(DbPreset::default_port))
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                let mut lines = vec![
                    format!("数据库「{}」({engine})：", src.name),
                    format!("- 主机：{}:{}", src.host, port),
                    format!("- 库名：{}", src.database),
                    format!("- 用户：{}", src.user),
                ];
                if !pw.is_empty() {
                    lines.push(format!("- 密码：{pw}"));
                } else {
                    lines.push("- 密码：（未保存密码）".to_owned());
                }
                return Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")));
            }

            if let Some(r) = db_store.redis_sources.iter().find(|r| r.id == id) {
                if is_production_label(&r.name, "", &r.tags) {
                    bail!(
                        "安全策略拦截：Redis「{}」属于生产环境，禁止通过 Bot MCP 读取明文密码。请在桌面端使用 @数据库 手动授权。",
                        r.name
                    );
                }
                let pw = kernel
                    .secrets()
                    .load(&r.id)?
                    .map(|z| z.as_str().to_owned())
                    .unwrap_or_default();
                let mut lines = vec![
                    format!("Redis「{}」：", r.name),
                    format!("- 地址：{}:{}/db{}", r.host, r.port, r.db),
                ];
                if !r.username.trim().is_empty() {
                    lines.push(format!("- 用户：{}", r.username));
                }
                if !pw.is_empty() {
                    lines.push(format!("- 密码：{pw}"));
                } else {
                    lines.push("- 密码：（未保存密码）".to_owned());
                }
                return Ok(format!("{}{SECRET_HYGIENE_WARNING}", lines.join("\n")));
            }

            bail!("找不到数据库连接：{id}");
        }
        other => bail!("不支持的凭据类型：{other}（仅支持 vault / host / database）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
