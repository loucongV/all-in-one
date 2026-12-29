//! One `claude -p` child per session speaking bidirectional `stream-json` over stdio.
//!
//! Unlike JSON-RPC adapters there is no request id on user turns: the client sends
//! `{"type":"user",...}` lines and consumes `system` / `stream_event` / `assistant` / `user` /
//! `result` lines. Only `control_request` ↔ `control_response` pairs are correlated by id.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aio_agent::stdio_rpc::StdioProcess;
use aio_agent::{AgentEvent, McpServerInjection, McpServerInjectionTransport, Target};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::events::{ControlOutcome, Stream};

type Reply = oneshot::Sender<Result<Value>>;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(45);

pub struct ClaudeProcess {
    process: Arc<StdioProcess>,
    pending: Mutex<HashMap<String, Reply>>,
    pub stream: Mutex<Stream>,
    pub events: mpsc::UnboundedSender<AgentEvent>,
    /// Host-side temp file holding injected MCP servers; removed on shutdown.
    mcp_config: Option<PathBuf>,
}

/// Command-line arguments every session process needs for bidirectional streaming with
/// in-band permission prompts and token-level deltas.
pub fn base_args() -> Vec<String> {
    [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--permission-prompt-tool",
        "stdio",
        // Required so `set_permission_mode bypassPermissions` is accepted later on.
        "--allow-dangerously-skip-permissions",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl ClaudeProcess {
    pub async fn spawn(
        target: &Target<'_>,
        resume: Option<&str>,
        awaiting_session_id: bool,
        events: mpsc::UnboundedSender<AgentEvent>,
    ) -> Result<Arc<Self>> {
        let mut owned_args = base_args();
        let mcp_config = if target.mcp_servers.is_empty() {
            None
        } else {
            let path = write_mcp_config(target.mcp_servers).await?;
            owned_args.push("--mcp-config".into());
            owned_args.push(target.env.to_env_path(&path));
            Some(path)
        };
        if let Some(id) = resume.filter(|id| !id.is_empty()) {
            owned_args.push("--resume".into());
            owned_args.push(id.to_owned());
        }
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let (process, mut lines) = StdioProcess::spawn_with_overlay(
            target.env,
            target.binary,
            &arg_refs,
            target.cwd,
            &target.env_overlay,
        )?;
        let rpc = Arc::new(Self {
            process,
            pending: Mutex::default(),
            stream: Mutex::new(Stream::new(awaiting_session_id)),
            events,
            mcp_config,
        });
        let weak = Arc::downgrade(&rpc);
        let stderr_process = Arc::clone(&rpc.process);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(rpc) = weak.upgrade() else {
                    return;
                };
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match message["type"].as_str() {
                    Some("control_response") => rpc.resolve_control(&message["response"]),
                    Some("control_request") => {
                        let request_id = message["request_id"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_default();
                        let outcome = rpc.stream.lock().unwrap().on_control_request(&message);
                        match outcome {
                            ControlOutcome::Events(events) => {
                                for event in events {
                                    let _ = rpc.events.send(event);
                                }
                            }
                            ControlOutcome::Unsupported => {
                                if !request_id.is_empty() {
                                    let _ = rpc.control_error(&request_id, "unsupported control request");
                                }
                            }
                        }
                    }
                    _ => {
                        let events = rpc.stream.lock().unwrap().handle(&message);
                        for event in events {
                            let _ = rpc.events.send(event);
                        }
                    }
                }
            }
            let Some(rpc) = weak.upgrade() else {
                return;
            };
            rpc.pending.lock().unwrap().clear();
            let stderr_tail = stderr_process.stderr_tail().await;
            let unexpected = !stderr_process.was_shutdown_requested();
            let _ = rpc.events.send(AgentEvent::ProcessExited {
                code: None,
                stderr_tail,
                unexpected,
            });
        });
        Ok(rpc)
    }

    pub fn send(&self, message: Value) -> Result<()> {
        self.process
            .send_line(message.to_string())
            .map_err(|_| anyhow!("Claude Code stdin 已关闭"))
    }

    /// Sends a `control_request` and awaits the matching `control_response`.
    pub async fn control(&self, request: Value) -> Result<Value> {
        self.control_with_timeout(request, CONTROL_TIMEOUT).await
    }

    pub async fn control_with_timeout(&self, request: Value, timeout: Duration) -> Result<Value> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let (reply, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id.clone(), reply);
        let label = request["subtype"].as_str().unwrap_or("control").to_owned();
        if let Err(err) = self.send(json!({
            "type": "control_request",
            "request_id": request_id,
            "request": request,
        })) {
            self.pending.lock().unwrap().remove(&request_id);
            return Err(err);
        }
        match tokio::time::timeout(timeout, receiver).await {
            Ok(response) => response.context("Claude Code 进程已关闭")?,
            Err(_) => {
                self.pending.lock().unwrap().remove(&request_id);
                bail!("Claude Code control_request `{label}` 超时")
            }
        }
    }

    /// Answers a client-bound `control_request` with an error so the agent keeps going.
    pub fn control_error(&self, request_id: &str, message: &str) -> Result<()> {
        self.send(json!({
            "type": "control_response",
            "response": {
                "subtype": "error",
                "request_id": request_id,
                "error": message,
            }
        }))
    }

    fn resolve_control(&self, response: &Value) {
        let Some(request_id) = response["request_id"].as_str() else {
            return;
        };
        let Some(reply) = self.pending.lock().unwrap().remove(request_id) else {
            return;
        };
        let answer = if response["subtype"] == "success" {
            Ok(response["response"].clone())
        } else {
            Err(anyhow!(
                "Claude Code: {}",
                response["error"].as_str().unwrap_or("control_request 失败")
            ))
        };
        let _ = reply.send(answer);
    }

    pub async fn shutdown(&self) {
        self.process.shutdown().await;
        if let Some(path) = &self.mcp_config {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
}

fn is_valid_http_header(name: &str, value: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && !value.contains(['\r', '\n', '\0'])
}

fn build_mcp_config_value(servers: &[McpServerInjection]) -> Value {
    let mut seen_norm_names = std::collections::HashSet::with_capacity(servers.len());
    let mut mcp_servers = serde_json::Map::new();
    for srv in servers {
        let norm_name = aio_agent::normalize_mcp_server_name(&srv.name);
        if norm_name.is_empty() {
            continue;
        }
        if !srv.is_builtin && aio_agent::is_reserved_builtin_mcp_name(&srv.name) {
            continue;
        }
        if !seen_norm_names.insert(norm_name) {
            continue;
        }
        let safe_name: String = srv
            .name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let entry = match &srv.transport {
            McpServerInjectionTransport::Http { url, headers, .. } => {
                let mut hdrs = serde_json::Map::new();
                for (k, v) in headers {
                    if is_valid_http_header(k, v) {
                        hdrs.insert(k.clone(), Value::String(v.clone()));
                    }
                }
                let mut obj = serde_json::Map::new();
                obj.insert("type".into(), json!("http"));
                obj.insert("url".into(), json!(url));
                if !hdrs.is_empty() {
                    obj.insert("headers".into(), Value::Object(hdrs));
                }
                Value::Object(obj)
            }
            McpServerInjectionTransport::Sse { url, headers } => {
                let mut hdrs = serde_json::Map::new();
                for (k, v) in headers {
                    if is_valid_http_header(k, v) {
                        hdrs.insert(k.clone(), Value::String(v.clone()));
                    }
                }
                let mut obj = serde_json::Map::new();
                obj.insert("type".into(), json!("sse"));
                obj.insert("url".into(), json!(url));
                if !hdrs.is_empty() {
                    obj.insert("headers".into(), Value::Object(hdrs));
                }
                Value::Object(obj)
            }
            McpServerInjectionTransport::Stdio {
                command, args, env, ..
            } => {
                let mut env_map = serde_json::Map::new();
                for (k, v) in env {
                    if aio_agent::validate_safe_env_var_name(k).is_ok() {
                        env_map.insert(k.clone(), Value::String(v.clone()));
                    }
                }
                let mut obj = serde_json::Map::new();
                obj.insert("type".into(), json!("stdio"));
                obj.insert("command".into(), json!(command));
                if !args.is_empty() {
                    obj.insert("args".into(), json!(args));
                }
                if !env_map.is_empty() {
                    obj.insert("env".into(), Value::Object(env_map));
                }
                Value::Object(obj)
            }
        };
        mcp_servers.insert(safe_name, entry);
    }
    let mut root = serde_json::Map::new();
    root.insert("mcpServers".into(), Value::Object(mcp_servers));
    Value::Object(root)
}

/// Writes injected MCP servers (HTTP / SSE / Stdio) to a host temp file for `--mcp-config`.
/// User-configured servers keep loading because `--strict-mcp-config` is deliberately not passed.
async fn write_mcp_config(servers: &[McpServerInjection]) -> Result<PathBuf> {
    let payload = serde_json::to_vec(&build_mcp_config_value(servers))?;
    let path = std::env::temp_dir().join(format!("aio-claude-mcp-{}.json", uuid::Uuid::new_v4()));
    let path_for_write = path.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path_for_write)?;
            file.write_all(&payload)?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&path_for_write, &payload)?;
        }
        Ok(())
    })
    .await
    .map_err(anyhow::Error::from)?
    .with_context(|| format!("写入 MCP 临时配置失败: {}", path.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::FULL_ACCESS;

    #[test]
    fn base_args_enable_bidirectional_streaming_with_stdio_permission_prompts() {
        let args = base_args();
        for required in [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--allow-dangerously-skip-permissions",
        ] {
            assert!(args.iter().any(|a| a == required), "missing {required}");
        }
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));
        assert!(!args.iter().any(|a| a == FULL_ACCESS));
    }

    #[test]
    fn build_mcp_config_serializes_http_sse_stdio_and_blocks_builtin_spoofing() {
        let servers = vec![
            McpServerInjection::bearer_http("aio_workbench", "http://127.0.0.1:9999/mcp", "tok-1"),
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
                    ],
                    env_vars: Vec::new(),
                },
                is_builtin: false,
            },
        ];
        let root = build_mcp_config_value(&servers);
        let map = root["mcpServers"].as_object().unwrap();
        assert_eq!(map.len(), 3);
        assert_eq!(map["aio_workbench"]["type"], "http");
        assert_eq!(
            map["aio_workbench"]["headers"]["Authorization"],
            "Bearer tok-1"
        );
        assert_eq!(map["legacy-sse"]["type"], "sse");
        assert_eq!(map["legacy-sse"]["headers"]["X-Key"], "k1");
        assert_eq!(map["legacy-sse"]["headers"].as_object().unwrap().len(), 1);
        assert_eq!(map["my-stdio"]["type"], "stdio");
        assert_eq!(map["my-stdio"]["command"], "npx");
        assert_eq!(map["my-stdio"]["env"].as_object().unwrap().len(), 1);
        assert_eq!(map["my-stdio"]["env"]["API_KEY"], "secret-k");
    }
}
