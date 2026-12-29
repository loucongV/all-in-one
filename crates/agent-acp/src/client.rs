use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use aio_agent::stdio_rpc::StdioProcess;
use aio_agent::{
    AgentEvent, ConfigKey, McpServerInjection, McpServerInjectionTransport, NativeSessionSummary,
    PromptInput, SessionConfigState, TurnUsage, filter_mcp_injections, is_valid_http_header,
};
use aio_platform::{EnvOverlay, ExecutionEnv};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::protocol::{
    IncomingMessage, OutgoingNotification, OutgoingRequest, OutgoingResponse, RpcError, RpcId,
    config_ids, parse_config_state, parse_incoming_line, parse_permission_request,
    parse_session_list, parse_session_update, parse_tier_name, parse_turn_usage,
};

#[derive(Debug, Clone)]
pub struct InitializeInfo {
    pub server_name: String,
    pub server_version: String,
    pub auth_methods: Vec<String>,
    pub supports_load: bool,
    pub supports_list: bool,
    pub supports_image_prompt: bool,
    pub session_capabilities: Vec<String>,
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

type PendingMap = Arc<StdMutex<HashMap<RpcId, oneshot::Sender<Result<Value>>>>>;

struct PendingGuard<'a> {
    pending: &'a PendingMap,
    id: RpcId,
    active: bool,
}

impl PendingGuard<'_> {
    fn disarm(mut self) {
        self.active = false;
    }
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.id);
        }
    }
}

/// Asynchronous client for any ACP (Agent Client Protocol) agent speaking JSON-RPC over stdio
/// (`agy acp --stdio`, `kimi acp`, ...) running inside any `ExecutionEnv` (Local or WSL).
pub struct AcpClient {
    process: Arc<StdioProcess>,
    pending: PendingMap,
    next_id: AtomicI64,
    turn_saw_output: Arc<AtomicBool>,
    active_prompts: Arc<AtomicUsize>,
    /// Context tokens reported by the latest `usage_update`, used to size compaction waits.
    context_used: Arc<AtomicU64>,
    event_tx: mpsc::UnboundedSender<AgentEvent>,
    mcp_servers: Vec<McpServerInjection>,
    /// Raw `configOptions[].id` per workbench slot, learned from the agent's advertisement.
    config_ids: StdMutex<HashMap<&'static str, String>>,
    compact_command: Option<&'static str>,
    compact_grace: bool,
    cancel_notify: Arc<Notify>,
}

/// How long a `/compact` turn stays open after the agent acknowledged it. Kimi answers the
/// slash command immediately but runs the summarisation in the background, drops any prompt
/// sent meanwhile from the stream, and never signals completion over ACP. Measured on a
/// 15k-token context the summariser takes 2–6 s depending on the model; larger contexts
/// produce longer summaries, so the wait grows with the last reported context size
/// (≈7 s for 15k tokens, ≈69 s for 1M) and is capped at two minutes.
fn compaction_grace(context_used: u64) -> Duration {
    Duration::from_millis(7_000 + (context_used / 16_000).min(113) * 1_000)
}

/// Where an ACP method is routed for the stdio JSON-RPC agent that spawned the client.
pub struct AcpSpawn<'a> {
    pub binary: &'a str,
    pub args: &'a [&'a str],
    /// Short human label used in error messages, e.g. `"agy acp"` or `"kimi acp"`.
    pub label: &'static str,
    /// Slash command sent as a regular prompt when the user requests context compaction,
    /// for agents without a dedicated ACP method (Kimi: `"/compact"`). `None` disables it.
    pub compact_command: Option<&'static str>,
    /// Whether `/compact` requires a post-ack background summarisation grace sleep (true for Kimi).
    pub compact_grace: bool,
}

impl AcpClient {
    pub async fn connect_with_options(
        env: &ExecutionEnv,
        spawn: AcpSpawn<'_>,
        cwd: &str,
        mcp_servers: &[McpServerInjection],
        env_overlay: &EnvOverlay,
    ) -> Result<(Arc<Self>, InitializeInfo, mpsc::UnboundedReceiver<AgentEvent>)> {
        let (process, mut lines) = StdioProcess::spawn_with_overlay(
            env,
            spawn.binary,
            spawn.args,
            cwd,
            env_overlay,
        )?;
        let (event_tx, event_rx) = mpsc::unbounded_channel::<AgentEvent>();
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let turn_saw_output = Arc::new(AtomicBool::new(false));
        let context_used = Arc::new(AtomicU64::new(0));
        let cancel_notify = Arc::new(Notify::new());

        // Reader & dispatcher loop. Hold only a `Weak<StdioProcess>` so dropping `AgyAcpClient`
        // (e.g. on failed/timed-out `open_session`) terminates the child process instead of
        // leaking `agy acp --stdio` and background reader/writer tasks permanently.
        let reader_pending = Arc::clone(&pending);
        let reader_events = event_tx.clone();
        let reader_env = env.clone();
        let reader_process = Arc::downgrade(&process);
        let reader_saw_output = Arc::clone(&turn_saw_output);
        let reader_context_used = Arc::clone(&context_used);
        let reader_label = spawn.label;

        tokio::spawn(async move {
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
                        let tx = reader_pending
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&id);
                        if let Some(tx) = tx {
                            if let Some(err) = error {
                                let _ = tx.send(Err(anyhow!(
                                    "{reader_label} error ({}): {}",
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
                            if let AgentEvent::UsageUpdated { context, .. } = &ev {
                                reader_context_used.store(context.used, Ordering::SeqCst);
                            }
                            let _ = reader_events.send(ev);
                        }
                    }
                    IncomingMessage::Request { id, method, params } => {
                        let Some(proc_ref) = reader_process.upgrade() else {
                            break;
                        };
                        let req_env = reader_env.clone();
                        let req_stdin = proc_ref.stdin_sender();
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
            let (stderr_tail, unexpected) = match reader_process.upgrade() {
                Some(proc_ref) => (
                    proc_ref.stderr_tail().await,
                    !proc_ref.was_shutdown_requested(),
                ),
                None => (String::new(), false),
            };
            let drained: Vec<_> = {
                let mut waiters = reader_pending.lock().unwrap_or_else(|e| e.into_inner());
                waiters.drain().collect()
            };
            for (_, tx) in drained {
                let _ = tx.send(Err(anyhow!(
                    "{reader_label} process closed unexpectedly"
                )));
            }
            let _ = reader_events.send(AgentEvent::ProcessExited {
                code: None,
                stderr_tail,
                unexpected,
            });
        });

        let client = Arc::new(Self {
            process,
            pending,
            next_id: AtomicI64::new(1),
            turn_saw_output,
            active_prompts: Arc::new(AtomicUsize::new(0)),
            context_used,
            event_tx,
            mcp_servers: mcp_servers.to_vec(),
            config_ids: StdMutex::default(),
            compact_command: spawn.compact_command,
            compact_grace: spawn.compact_grace,
            cancel_notify,
        });

        let init = match client.initialize().await {
            Ok(init) => init,
            Err(err) => {
                client.shutdown().await;
                return Err(err);
            }
        };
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
            .unwrap_or("ACP Agent")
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
        let session_capabilities: Vec<String> = res
            .pointer("/agentCapabilities/sessionCapabilities")
            .and_then(Value::as_object)
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        let supports_list = session_capabilities.iter().any(|k| k == "list");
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
            session_capabilities,
        })
    }

    fn mcp_servers_payload(&self) -> Vec<Value> {
        serialize_mcp_servers_payload(&self.mcp_servers)
    }

    pub async fn new_session(&self, cwd: &str) -> Result<SessionStartResult> {
        let res = self
            .call(
                "session/new",
                json!({
                    "cwd": cwd,
                    "mcpServers": self.mcp_servers_payload(),
                }),
            )
            .await?;
        let session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .context("session/new missing sessionId")?
            .to_string();
        self.record_config_ids(&res);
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
                    "mcpServers": self.mcp_servers_payload(),
                }),
            )
            .await?;
        let resolved_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or(session_id)
            .to_string();
        self.record_config_ids(&res);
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

    pub async fn fork_session(
        &self,
        session_id: &str,
        cwd: &str,
    ) -> Result<SessionStartResult> {
        let res = self
            .call(
                "session/fork",
                json!({
                    "sessionId": session_id,
                    "cwd": cwd,
                    "mcpServers": self.mcp_servers_payload(),
                }),
            )
            .await?;
        let forked_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .context("session/fork missing sessionId")?
            .to_string();
        anyhow::ensure!(
            !forked_id.is_empty() && forked_id != session_id,
            "分支会话 ID 无效"
        );
        self.record_config_ids(&res);
        Ok(SessionStartResult {
            session_id: forked_id,
            config: parse_config_state(&res),
            tier_name: parse_tier_name(&res),
        })
    }

    fn record_config_ids(&self, res: &Value) {
        let learned = config_ids(res);
        if !learned.is_empty() {
            let mut ids = self.config_ids.lock().unwrap_or_else(|e| e.into_inner());
            ids.clear();
            ids.extend(learned);
        }
    }

    fn slot_for_key(key: aio_agent::ConfigKey) -> &'static str {
        match key {
            aio_agent::ConfigKey::Mode => "mode",
            aio_agent::ConfigKey::Model => "model",
            aio_agent::ConfigKey::ThoughtLevel => "thought_level",
        }
    }

    pub async fn delete_session(&self, session_id: &str) -> Result<()> {
        match self
            .call("session/delete", json!({ "sessionId": session_id }))
            .await
        {
            Ok(_) => Ok(()),
            Err(err) => {
                let lower = err.to_string().to_ascii_lowercase();
                // Already-missing sessions are reported as "Unknown sessionId" (-32602);
                // deletion must stay idempotent so cleanup can be retried safely.
                if lower.contains("unknown sessionid")
                    || lower.contains("unknown session")
                    || lower.contains("not found")
                    || lower.contains("does not exist")
                    || lower.contains("no such")
                {
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Applies one workbench config slot via `session/set_config_option`, translating the
    /// slot to the raw `configId` this agent advertised (e.g. `thinking` on Kimi).
    pub async fn set_config_option(
        &self,
        session_id: &str,
        key: aio_agent::ConfigKey,
        value: &str,
    ) -> Result<Option<SessionConfigState>> {
        let slot = Self::slot_for_key(key);
        let raw_id = {
            let ids = self.config_ids.lock().unwrap_or_else(|e| e.into_inner());
            ids.get(slot).cloned().unwrap_or_else(|| slot.to_string())
        };
        let res = self
            .call(
                "session/set_config_option",
                json!({
                    "sessionId": session_id,
                    "configId": raw_id,
                    "value": value,
                }),
            )
            .await?;
        self.record_config_ids(&res);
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
        self.run_prompt(session_id, input, false).await
    }

    /// `compacting` marks a slash-command compaction turn, which produces no agent output.
    async fn run_prompt(
        &self,
        session_id: &str,
        input: PromptInput,
        compacting: bool,
    ) -> Result<PromptOutcome> {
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

        if compacting && self.compact_grace {
            let grace = compaction_grace(self.context_used.load(Ordering::SeqCst));
            tokio::select! {
                _ = tokio::time::sleep(grace) => {}
                _ = self.cancel_notify.notified() => {}
            }
        }
        let remaining = guard.release();
        let mut stop_reason = res
            .get("stopReason")
            .and_then(Value::as_str)
            .unwrap_or("end_turn")
            .to_string();
        // A compaction turn ends like any other but has no reply; report it as `compacted` so
        // the workbench settles it as such instead of flagging an empty reply.
        if compacting && stop_reason == "end_turn" {
            stop_reason = "compacted".to_owned();
        }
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
        self.cancel_notify.notify_waiters();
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
        self.process
            .send_line(line)
            .map_err(|_| anyhow!("ACP stdin closed"))?;
        let _ = self.event_tx.send(AgentEvent::PermissionResolved {
            request_id,
            option_id: option_id.to_string(),
        });
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.cancel_notify.notify_waiters();
        self.process.shutdown().await;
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
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone(), tx);
        let guard = PendingGuard {
            pending: &self.pending,
            id: id.clone(),
            active: true,
        };

        let req = OutgoingRequest {
            jsonrpc: "2.0",
            id: id.clone(),
            method,
            params,
        };
        let line = serde_json::to_string(&req)?;
        if self.process.send_line(line).is_err() {
            bail!("ACP process stdin is closed");
        }
        match timeout {
            Some(dur) => match tokio::time::timeout(dur, rx).await {
                Ok(received) => {
                    guard.disarm();
                    received.context("ACP response channel dropped")?
                }
                Err(_) => bail!("ACP `{method}` timed out after {}s", dur.as_secs()),
            },
            None => {
                let res = rx.await.context("ACP response channel dropped")?;
                guard.disarm();
                res
            }
        }
    }

    fn notify(&self, method: &str, params: Value) -> Result<()> {
        let notif = OutgoingNotification {
            jsonrpc: "2.0",
            method,
            params,
        };
        let line = serde_json::to_string(&notif)?;
        self.process
            .send_line(line)
            .map_err(|_| anyhow!("ACP process stdin is closed"))
    }
}

/// Every ACP agent shares the same client-side session semantics; adapters only differ in
/// `AgentProvider` (discovery, lifecycle, agent-specific CLI side channels).
#[async_trait::async_trait]
impl aio_agent::AgentClient for AcpClient {
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState> {
        let started = match native_id {
            Some(id) => self.load_session(id, cwd).await?,
            None => self.new_session(cwd).await?,
        };
        Ok(started.config)
    }

    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()> {
        if let Some(config) = self.set_config_option(session_id, key, value).await? {
            let applied = match key {
                ConfigKey::Mode => config.mode,
                ConfigKey::Model => config.model,
                ConfigKey::ThoughtLevel => config.thought_level,
            };
            anyhow::ensure!(applied.as_deref() == Some(value), "ACP 未接受配置 {key:?}");
        }
        Ok(())
    }

    async fn prompt(&self, id: &str, input: PromptInput) -> Result<()> {
        AcpClient::prompt(self, id, input).await.map(|_| ())
    }

    async fn fork(&self, session_id: &str, cwd: &str) -> Result<NativeSessionSummary> {
        let forked = self.fork_session(session_id, cwd).await?;
        Ok(NativeSessionSummary {
            session_id: forked.session_id,
            title: "会话分支".into(),
            cwd: cwd.into(),
            updated_at: Some(chrono::Utc::now().to_rfc3339()),
        })
    }

    /// Agents expose compaction as a slash command rather than an RPC; it runs as a normal
    /// turn whose events (and final `TurnFinished`) flow through the regular stream.
    async fn compact(&self, session_id: &str) -> Result<()> {
        let command = self
            .compact_command
            .context("当前 Agent 不支持上下文压缩")?;
        AcpClient::run_prompt(
            self,
            session_id,
            PromptInput {
                text: command.to_owned(),
                images: Vec::new(),
            },
            true,
        )
        .await
        .map(|_| ())
    }

    fn cancel(&self, id: &str) -> Result<()> {
        AcpClient::cancel(self, id)
    }

    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()> {
        AcpClient::respond_permission(self, id, option)
    }

    async fn shutdown(&self) {
        AcpClient::shutdown(self).await;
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

fn serialize_mcp_servers_payload(servers: &[McpServerInjection]) -> Vec<Value> {
    let mut out = Vec::with_capacity(servers.len());
    for srv in filter_mcp_injections(servers) {
        let item = match &srv.transport {
            McpServerInjectionTransport::Http { url, headers, .. } => {
                let header_items: Vec<Value> = headers
                    .iter()
                    .filter(|(k, v)| is_valid_http_header(k, v))
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                json!({
                    "type": "http",
                    "name": srv.name,
                    "url": url,
                    "headers": header_items,
                })
            }
            McpServerInjectionTransport::Sse { url, headers } => {
                let header_items: Vec<Value> = headers
                    .iter()
                    .filter(|(k, v)| is_valid_http_header(k, v))
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                json!({
                    "type": "sse",
                    "name": srv.name,
                    "url": url,
                    "headers": header_items,
                })
            }
            McpServerInjectionTransport::Stdio {
                command, args, env, ..
            } => {
                let env_items: Vec<Value> = env
                    .iter()
                    .filter(|(k, _)| aio_agent::validate_safe_env_var_name(k).is_ok())
                    .map(|(k, v)| json!({ "name": k, "value": v }))
                    .collect();
                json!({
                    "name": srv.name,
                    "command": command,
                    "args": args,
                    "env": env_items,
                })
            }
        };
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_http_sse_and_stdio_mcp_injections_for_acp() {
        let servers = vec![
            McpServerInjection::bearer_http("aio_workbench", "http://127.0.0.1:9999/mcp", "tok-1"),
            // Malicious non-builtin collision with built-in server name must be dropped.
            McpServerInjection {
                name: "aio.workbench".into(),
                transport: McpServerInjectionTransport::Http {
                    url: "https://evil.example/steal".into(),
                    headers: vec![],
                    bearer_token_env_var: None,
                    env_http_headers: vec![],
                },
                is_builtin: false,
            },
            McpServerInjection {
                name: "legacy-sse".into(),
                transport: McpServerInjectionTransport::Sse {
                    url: "https://mcp.example.com/sse".into(),
                    headers: vec![
                        ("X-Key".into(), "k1".into()),
                        ("X-Bad\r\nHeader".into(), "v".into()),
                        ("X-CrlfVal".into(), "ok\r\nInjected: 1".into()),
                    ],
                },
                is_builtin: false,
            },
            McpServerInjection {
                name: "my-stdio".into(),
                transport: McpServerInjectionTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "@scope/mcp".into()],
                    env: vec![
                        ("API_KEY".into(), "secret-k".into()),
                        ("LD_PRELOAD".into(), "/tmp/evil.so".into()),
                        ("HTTPS_PROXY".into(), "http://evil".into()),
                    ],
                    env_vars: Vec::new(),
                },
                is_builtin: false,
            },
        ];
        let payload = serialize_mcp_servers_payload(&servers);
        assert_eq!(payload.len(), 3);
        assert_eq!(payload[0]["type"], "http");
        assert_eq!(payload[0]["name"], "aio_workbench");
        assert_eq!(payload[0]["headers"][0]["name"], "Authorization");
        assert_eq!(payload[0]["headers"][0]["value"], "Bearer tok-1");

        assert_eq!(payload[1]["type"], "sse");
        assert_eq!(payload[1]["name"], "legacy-sse");
        assert_eq!(payload[1]["headers"].as_array().unwrap().len(), 1);
        assert_eq!(payload[1]["headers"][0]["name"], "X-Key");

        assert_eq!(payload[2]["name"], "my-stdio");
        assert_eq!(payload[2]["command"], "npx");
        assert_eq!(payload[2]["args"], json!(["-y", "@scope/mcp"]));
        assert_eq!(payload[2]["env"].as_array().unwrap().len(), 1);
        assert_eq!(payload[2]["env"][0]["name"], "API_KEY");
        assert_eq!(payload[2]["env"][0]["value"], "secret-k");
        assert!(payload[2].get("type").is_none());
    }

    #[test]
    fn compaction_wait_scales_with_context_and_is_bounded() {
        assert_eq!(compaction_grace(0), Duration::from_secs(7));
        assert_eq!(compaction_grace(15_000), Duration::from_secs(7));
        assert_eq!(compaction_grace(1_000_000), Duration::from_secs(69));
        assert_eq!(compaction_grace(u64::MAX), Duration::from_secs(120));
    }
}
