use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::protocol::{
    IncomingMessage, OutgoingNotification, OutgoingRequest, OutgoingResponse, RpcError, RpcId,
    parse_config_state, parse_incoming_line, parse_permission_request, parse_session_list,
    parse_session_update, parse_tier_name, parse_turn_usage,
};
use crate::types::{
    AgentEvent, NativeSessionSummary, PromptInput, SessionConfigState, TurnUsage,
};

#[derive(Debug, Clone)]
pub struct InitializeInfo {
    pub server_name: String,
    pub server_version: String,
    pub auth_methods: Vec<String>,
    pub supports_load: bool,
    pub supports_list: bool,
    pub supports_image_prompt: bool,
}

#[derive(Debug, Clone)]
pub struct SessionStartResult {
    pub session_id: String,
    pub config: SessionConfigState,
    pub tier_name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PromptOutcome {
    pub stop_reason: String,
    pub usage: Option<TurnUsage>,
    pub empty_reply: bool,
}

type PendingMap = Arc<Mutex<HashMap<RpcId, oneshot::Sender<Result<Value>>>>>;

/// Asynchronous client for `agy acp --stdio` running inside any `ExecutionEnv` (Local or WSL).
pub struct AgyAcpClient {
    stdin_tx: mpsc::UnboundedSender<String>,
    close_stdin: Arc<tokio::sync::Notify>,
    pending: PendingMap,
    next_id: AtomicI64,
    shutdown_requested: Arc<AtomicBool>,
    turn_saw_output: Arc<AtomicBool>,
    active_prompts: Arc<AtomicUsize>,
    child_handle: Mutex<Option<tokio::process::Child>>,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
}

impl AgyAcpClient {
    pub async fn connect(
        env: &ExecutionEnv,
        agy_bin: &str,
        cwd: &str,
    ) -> Result<(Arc<Self>, InitializeInfo, mpsc::UnboundedReceiver<AgentEvent>)> {
        let mut handle = env.spawn_stdio(agy_bin, &["acp", "--stdio"], cwd)?;
        let stdin = handle
            .child
            .stdin
            .take()
            .context("acp child missing stdin")?;
        let stdout = handle
            .child
            .stdout
            .take()
            .context("acp child missing stdout")?;
        let stderr = handle
            .child
            .stderr
            .take()
            .context("acp child missing stderr")?;

        let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<String>();
        let (event_tx, event_rx) = mpsc::unbounded_channel::<AgentEvent>();
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let shutdown_requested = Arc::new(AtomicBool::new(false));
        let turn_saw_output = Arc::new(AtomicBool::new(false));

        let close_stdin = Arc::new(tokio::sync::Notify::new());
        let close_writer = close_stdin.clone();
        // Writer loop
        tokio::spawn(async move {
            let mut stdin = stdin;
            loop {
                let line = tokio::select! {
                    line = stdin_rx.recv() => match line { Some(line) => line, None => break },
                    _ = close_writer.notified() => break,
                };
                if stdin.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if stdin.write_all(b"\n").await.is_err() {
                    break;
                }
                if stdin.flush().await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });

        // Stderr collector (keeps last ~4KB for diagnostics on unexpected exit)
        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let stderr_buf_writer = Arc::clone(&stderr_buf);
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut chunk = [0u8; 2048];
            while let Ok(n) = stderr.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&chunk[..n]);
                let mut guard = stderr_buf_writer.lock().await;
                guard.push_str(&text);
                if guard.len() > 4096 {
                    let keep_from = guard.len() - 4096;
                    let safe_from = guard.ceil_char_boundary(keep_from);
                    guard.drain(..safe_from);
                }
            }
        });

        // Reader & dispatcher loop
        let reader_pending = Arc::clone(&pending);
        let reader_events = event_tx.clone();
        let reader_stdin = stdin_tx.clone();
        let reader_env = env.clone();
        let reader_shutdown = Arc::clone(&shutdown_requested);
        let reader_saw_output = Arc::clone(&turn_saw_output);
        let reader_stderr = Arc::clone(&stderr_buf);

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let msg = match parse_incoming_line(trimmed) {
                    Ok(m) => m,
                    Err(err) => {
                        tracing::warn!(%err, "failed to parse ACP line");
                        continue;
                    }
                };
                match msg {
                    IncomingMessage::Response { id, result, error } => {
                        let tx = reader_pending.lock().await.remove(&id);
                        if let Some(tx) = tx {
                            if let Some(err) = error {
                                let _ = tx.send(Err(anyhow!(
                                    "ACP error ({}): {}",
                                    err.code,
                                    err.message
                                )));
                            } else {
                                let _ = tx.send(Ok(result.unwrap_or(Value::Null)));
                            }
                        }
                    }
                    IncomingMessage::Notification { method, params } => {
                        if method == "session/update"
                            && let Some(ev) = parse_session_update(&params)
                        {
                            if matches!(
                                ev,
                                AgentEvent::MessageDelta { .. }
                                    | AgentEvent::ThoughtDelta { .. }
                                    | AgentEvent::ToolCall { .. }
                            ) {
                                reader_saw_output.store(true, Ordering::SeqCst);
                            }
                            let _ = reader_events.send(ev);
                        }
                    }
                    IncomingMessage::Request { id, method, params } => {
                        let req_env = reader_env.clone();
                        let req_stdin = reader_stdin.clone();
                        let req_events = reader_events.clone();
                        // 磁盘/WSL 文件 I/O 可能较慢，必须独立 spawn，避免阻塞 stdout 协议读循环。
                        tokio::spawn(async move {
                            handle_agent_request(
                                id,
                                &method,
                                &params,
                                &req_env,
                                &req_stdin,
                                &req_events,
                            )
                            .await;
                        });
                    }
                }
            }

            // Stream ended: fail any awaiting callers and emit ProcessExited.
            let stderr_tail = reader_stderr.lock().await.clone();
            let unexpected = !reader_shutdown.load(Ordering::SeqCst);
            let mut waiters = reader_pending.lock().await;
            for (_, tx) in waiters.drain() {
                let _ = tx.send(Err(anyhow!("agy acp process closed unexpectedly")));
            }
            let _ = reader_events.send(AgentEvent::ProcessExited {
                code: None,
                stderr_tail,
                unexpected,
            });
        });

        let client = Arc::new(Self {
            stdin_tx,
            close_stdin,
            pending,
            next_id: AtomicI64::new(1),
            shutdown_requested,
            turn_saw_output,
            active_prompts: Arc::new(AtomicUsize::new(0)),
            child_handle: Mutex::new(Some(handle.child)),
            event_tx,
        });

        let init = client.initialize().await?;
        Ok((client, init, event_rx))
    }

    async fn initialize(&self) -> Result<InitializeInfo> {
        let res = self
            .call(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientInfo": {
                        "name": "all-in-one",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "clientCapabilities": {
                        "fs": {
                            "readTextFile": true,
                            "writeTextFile": true,
                        },
                        "terminal": false,
                    }
                }),
            )
            .await?;

        let server_name = res
            .pointer("/agentInfo/name")
            .and_then(Value::as_str)
            .unwrap_or("Antigravity ACP")
            .to_string();
        let server_version = res
            .pointer("/agentInfo/version")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let auth_methods = res
            .get("authMethods")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let supports_load = res
            .pointer("/agentCapabilities/loadSession")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let supports_list = res
            .pointer("/agentCapabilities/sessionCapabilities/list")
            .is_some();
        let supports_image_prompt = res
            .pointer("/agentCapabilities/promptCapabilities/image")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        Ok(InitializeInfo {
            server_name,
            server_version,
            auth_methods,
            supports_load,
            supports_list,
            supports_image_prompt,
        })
    }

    pub async fn new_session(&self, cwd: &str) -> Result<SessionStartResult> {
        let res = self
            .call(
                "session/new",
                json!({
                    "cwd": cwd,
                    "mcpServers": [],
                }),
            )
            .await?;
        let session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .context("session/new missing sessionId")?
            .to_string();
        let config = parse_config_state(&res);
        let tier_name = parse_tier_name(&res);
        let _ = self.event_tx.send(AgentEvent::SessionInitialized {
            resumable: true,
            session_id: session_id.clone(),
            config: config.clone(),
            tier_name: tier_name.clone(),
        });
        Ok(SessionStartResult {
            session_id,
            config,
            tier_name,
        })
    }

    pub async fn load_session(&self, session_id: &str, cwd: &str) -> Result<SessionStartResult> {
        let res = self
            .call(
                "session/load",
                json!({
                    "sessionId": session_id,
                    "cwd": cwd,
                    "mcpServers": [],
                }),
            )
            .await?;
        let resolved_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or(session_id)
            .to_string();
        let config = parse_config_state(&res);
        let tier_name = parse_tier_name(&res);
        let _ = self.event_tx.send(AgentEvent::SessionInitialized {
            resumable: true,
            session_id: resolved_id.clone(),
            config: config.clone(),
            tier_name: tier_name.clone(),
        });
        Ok(SessionStartResult {
            session_id: resolved_id,
            config,
            tier_name,
        })
    }

    pub async fn list_sessions(&self, cwd: &str) -> Result<Vec<NativeSessionSummary>> {
        let res = self.call("session/list", json!({ "cwd": cwd })).await?;
        Ok(parse_session_list(&res))
    }

    pub async fn set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &str,
    ) -> Result<Option<SessionConfigState>> {
        let res = self
            .call(
                "session/set_config_option",
                json!({
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": value,
                }),
            )
            .await?;
        if res.get("configOptions").is_some() {
            let cfg = parse_config_state(&res);
            let _ = self.event_tx.send(AgentEvent::ConfigUpdated {
                config: cfg.clone(),
            });
            Ok(Some(cfg))
        } else {
            Ok(None)
        }
    }

    pub async fn prompt(&self, session_id: &str, input: PromptInput) -> Result<PromptOutcome> {
        let mut blocks = Vec::new();
        if !input.text.is_empty() {
            blocks.push(json!({
                "type": "text",
                "text": input.text,
            }));
        }
        for img in &input.images {
            blocks.push(json!({
                "type": "image",
                "mimeType": img.mime_type,
                "data": img.base64_data,
            }));
        }
        if blocks.is_empty() {
            bail!("cannot send an empty prompt");
        }

        // Only reset `turn_saw_output` when starting a fresh turn; a concurrent steering
        // prompt must preserve output seen earlier in the active turn and only emit
        // `TurnFinished` once the last overlapping `session/prompt` RPC settles.
        let prev_active = self.active_prompts.fetch_add(1, Ordering::SeqCst);
        if prev_active == 0 {
            self.turn_saw_output.store(false, Ordering::SeqCst);
        }
        let guard = ActivePromptGuard {
            counter: Arc::clone(&self.active_prompts),
            released: false,
        };

        let res = self
            .call_unbounded(
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": blocks,
                }),
            )
            .await?;

        let remaining = guard.release();
        let stop_reason = res
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_string();
        let usage = res.get("usage").and_then(parse_turn_usage);
        let empty_reply = stop_reason == "end_turn" && !self.turn_saw_output.load(Ordering::SeqCst);

        if remaining == 0 {
            let _ = self.event_tx.send(AgentEvent::TurnFinished {
                stop_reason: stop_reason.clone(),
                usage,
                empty_reply,
            });
        }

        Ok(PromptOutcome {
            stop_reason,
            usage,
            empty_reply,
        })
    }

    pub fn cancel(&self, session_id: &str) -> Result<()> {
        self.notify("session/cancel", json!({ "sessionId": session_id }))
    }

    pub fn respond_permission(&self, request_id: RpcId, option_id: &str) -> Result<()> {
        let resp = OutgoingResponse {
            jsonrpc: "2.0",
            id: request_id.clone(),
            result: Some(json!({
                "outcome": {
                    "outcome": "selected",
                    "optionId": option_id,
                }
            })),
            error: None,
        };
        let line = serde_json::to_string(&resp)?;
        self.stdin_tx
            .send(line)
            .map_err(|_| anyhow!("ACP stdin closed"))?;
        let _ = self.event_tx.send(AgentEvent::PermissionResolved {
            request_id,
            option_id: option_id.to_string(),
        });
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.shutdown_requested.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child_handle.lock().await.take() {
            self.close_stdin.notify_one();
            let wait_res =
                tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await;
            if wait_res.is_err() {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, Some(std::time::Duration::from_secs(45)))
            .await
    }

    /// Used by `session/prompt`, which can legitimately stream for minutes until cancelled.
    async fn call_unbounded(&self, method: &str, params: Value) -> Result<Value> {
        self.call_with_timeout(method, params, None).await
    }

    async fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Option<std::time::Duration>,
    ) -> Result<Value> {
        let id = RpcId::Number(self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id.clone(), tx);

        let req = OutgoingRequest {
            jsonrpc: "2.0",
            id: id.clone(),
            method,
            params,
        };
        let line = serde_json::to_string(&req)?;
        if self.stdin_tx.send(line).is_err() {
            self.pending.lock().await.remove(&id);
            bail!("ACP process stdin is closed");
        }
        match timeout {
            Some(dur) => match tokio::time::timeout(dur, rx).await {
                Ok(received) => received.context("ACP response channel dropped")?,
                Err(_) => {
                    self.pending.lock().await.remove(&id);
                    bail!("ACP `{method}` timed out after {}s", dur.as_secs());
                }
            },
            None => rx.await.context("ACP response channel dropped")?,
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<()> {
        let notif = OutgoingNotification {
            jsonrpc: "2.0",
            method,
            params,
        };
        let line = serde_json::to_string(&notif)?;
        self.stdin_tx
            .send(line)
            .map_err(|_| anyhow!("ACP process stdin is closed"))
    }
}

struct ActivePromptGuard {
    counter: Arc<AtomicUsize>,
    released: bool,
}

impl ActivePromptGuard {
    fn release(mut self) -> usize {
        self.released = true;
        self.counter.fetch_sub(1, Ordering::SeqCst).saturating_sub(1)
    }
}

impl Drop for ActivePromptGuard {
    fn drop(&mut self) {
        if !self.released {
            self.counter.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

async fn handle_agent_request(
    id: RpcId,
    method: &str,
    params: &Value,
    env: &ExecutionEnv,
    stdin_tx: &mpsc::UnboundedSender<String>,
    event_tx: &mpsc::UnboundedSender<AgentEvent>,
) {
    match method {
        "session/request_permission" => {
            if let Some(req) = parse_permission_request(id.clone(), params) {
                let _ = event_tx.send(AgentEvent::PermissionRequested { request: req });
            } else {
                send_rpc_error(stdin_tx, id, -32602, "Invalid permission request payload");
            }
        }
        "fs/read_text_file" => {
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match env.read_file_bytes(path, 8 * 1024 * 1024).await {
                Ok(bytes) => {
                    let content = String::from_utf8_lossy(&bytes).into_owned();
                    send_rpc_result(stdin_tx, id, json!({ "content": content }));
                }
                Err(err) => {
                    send_rpc_error(stdin_tx, id, -32000, &err.to_string());
                }
            }
        }
        "fs/write_text_file" => {
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let content = params
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let host_path = env.to_host_path(path);
            match tokio::fs::write(&host_path, content.as_bytes()).await {
                Ok(()) => send_rpc_result(stdin_tx, id, json!({})),
                Err(err) => send_rpc_error(stdin_tx, id, -32000, &err.to_string()),
            }
        }
        _ => {
            send_rpc_error(
                stdin_tx,
                id,
                -32601,
                &format!("Unsupported client method: {method}"),
            );
        }
    }
}

fn send_rpc_result(stdin_tx: &mpsc::UnboundedSender<String>, id: RpcId, result: Value) {
    let resp = OutgoingResponse {
        jsonrpc: "2.0",
        id,
        result: Some(result),
        error: None,
    };
    if let Ok(line) = serde_json::to_string(&resp) {
        let _ = stdin_tx.send(line);
    }
}

fn send_rpc_error(stdin_tx: &mpsc::UnboundedSender<String>, id: RpcId, code: i64, message: &str) {
    let resp = OutgoingResponse {
        jsonrpc: "2.0",
        id,
        result: None,
        error: Some(RpcError {
            code,
            message: message.to_string(),
            data: None,
        }),
    };
    if let Ok(line) = serde_json::to_string(&resp) {
        let _ = stdin_tx.send(line);
    }
}
