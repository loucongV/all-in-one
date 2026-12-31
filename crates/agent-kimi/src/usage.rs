//! Kimi Code session wrapper that bridges `kimi acp`'s local `wire.jsonl` token telemetry
//! into AIO's `AgentEvent::UsageUpdated` and `AgentEvent::TurnFinished { usage }` stream.
//!
//! `kimi acp` 2.x does not emit ACP `usage_update` notifications or `session/prompt` `usage`
//! fields, but writes exact per-step `{"type":"usage.record", ...}` entries to
//! `~/.kimi-code/sessions/<wd_dir>/<session_id>/agents/main/wire.jsonl` before resolving each turn.

use std::collections::HashMap;
use std::io::SeekFrom;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use aio_agent::*;
use aio_agent_acp::AcpClient;
use aio_platform::ExecutionEnv;
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio::sync::{Mutex as AsyncMutex, OnceCell, mpsc};

use crate::discovery::{default_context_size_for_model, load_model_context_sizes};

/// Maximum incremental bytes read from `wire.jsonl` in one poll (guards against runaway files).
const MAX_WIRE_DELTA_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Default, Clone)]
struct WireCursor {
    wire_path: Option<String>,
    byte_offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WireUsageDelta {
    pub context: ContextUsage,
    pub turn_usage: TurnUsage,
}

/// Shared state between `KimiSessionClient` methods and its background event-enrichment task.
struct WireTracker {
    env: ExecutionEnv,
    home: OnceCell<Option<String>>,
    context_sizes: OnceCell<HashMap<String, u64>>,
    active_session_id: StdMutex<Option<String>>,
    cursors: AsyncMutex<HashMap<String, WireCursor>>,
}

impl WireTracker {
    fn new(env: ExecutionEnv) -> Self {
        Self {
            env,
            home: OnceCell::new(),
            context_sizes: OnceCell::new(),
            active_session_id: StdMutex::new(None),
            cursors: AsyncMutex::new(HashMap::new()),
        }
    }

    fn set_active_session(&self, session_id: &str) {
        if let Ok(mut guard) = self.active_session_id.lock() {
            *guard = Some(session_id.to_owned());
        }
    }

    fn active_session(&self) -> Option<String> {
        self.active_session_id
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    async fn resolve_home(&self) -> Option<String> {
        self.home
            .get_or_init(|| async { self.env.home_directory().await.ok() })
            .await
            .clone()
    }

    async fn resolve_context_sizes(&self) -> &HashMap<String, u64> {
        self.context_sizes
            .get_or_init(|| async {
                let Some(home) = self.resolve_home().await else {
                    return HashMap::new();
                };
                load_model_context_sizes(&self.env, &home).await
            })
            .await
    }

    /// Reads newly appended `usage.record` entries for `session_id` since the last cursor.
    /// When `retry_if_empty` is true, retries once after a short delay to tolerate OS file flush jitter.
    async fn poll_usage_delta(
        &self,
        session_id: &str,
        retry_if_empty: bool,
    ) -> Option<WireUsageDelta> {
        if let Some(delta) = self.poll_usage_delta_once(session_id).await {
            return Some(delta);
        }
        if retry_if_empty {
            tokio::time::sleep(Duration::from_millis(45)).await;
            return self.poll_usage_delta_once(session_id).await;
        }
        None
    }

    async fn poll_usage_delta_once(&self, session_id: &str) -> Option<WireUsageDelta> {
        if !is_safe_session_id(session_id) {
            return None;
        }
        let home = self.resolve_home().await?;
        let context_sizes = self.resolve_context_sizes().await;

        let mut cursors = self.cursors.lock().await;
        let cursor = cursors.entry(session_id.to_owned()).or_default();

        if cursor.wire_path.is_none() {
            cursor.wire_path = find_wire_jsonl_path(&self.env, &home, session_id).await;
        }
        let wire_path = cursor.wire_path.as_deref()?;

        let (chunk, consumed) = read_wire_delta(&self.env, wire_path, cursor.byte_offset).await?;
        if consumed == 0 {
            return None;
        }
        cursor.byte_offset = cursor.byte_offset.saturating_add(consumed);

        let text = String::from_utf8_lossy(&chunk);
        parse_wire_usage_records(&text, context_sizes)
    }
}

pub(crate) struct KimiSessionClient {
    inner: Arc<AcpClient>,
    tracker: Arc<WireTracker>,
    outer_tx: mpsc::UnboundedSender<AgentEvent>,
    /// Held until `start()` synchronously drains replay + `SessionInitialized` into `outer_tx`,
    /// preserving `AgentClient::start`'s contract that callers can `try_recv()` immediately.
    pending_inner_rx: AsyncMutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
}

fn spawn_kimi_event_forwarder(
    mut inner_events: mpsc::UnboundedReceiver<AgentEvent>,
    outer_tx: mpsc::UnboundedSender<AgentEvent>,
    bg_tracker: Arc<WireTracker>,
) {
    tokio::spawn(async move {
        while let Some(ev) = inner_events.recv().await {
            match ev {
                AgentEvent::SessionInitialized { ref session_id, .. } => {
                    let sid = session_id.clone();
                    bg_tracker.set_active_session(&sid);
                    if outer_tx.send(ev).is_err() {
                        break;
                    }
                    if let Some(delta) = bg_tracker.poll_usage_delta(&sid, false).await {
                        let _ = outer_tx.send(AgentEvent::UsageUpdated {
                            context: delta.context,
                            turn_usage: None,
                        });
                    }
                }
                AgentEvent::SessionPersisted { ref session_id } => {
                    bg_tracker.set_active_session(session_id);
                    if outer_tx.send(ev).is_err() {
                        break;
                    }
                }
                AgentEvent::TurnFinished {
                    stop_reason,
                    usage,
                    empty_reply,
                } => {
                    let enriched_usage = if usage.is_some() {
                        usage
                    } else if let Some(sid) = bg_tracker.active_session() {
                        if let Some(delta) = bg_tracker.poll_usage_delta(&sid, true).await {
                            let _ = outer_tx.send(AgentEvent::UsageUpdated {
                                context: delta.context,
                                turn_usage: Some(delta.turn_usage),
                            });
                            Some(delta.turn_usage)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if outer_tx
                        .send(AgentEvent::TurnFinished {
                            stop_reason,
                            usage: enriched_usage,
                            empty_reply,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                other => {
                    if outer_tx.send(other).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

impl KimiSessionClient {
    pub(crate) fn wrap(
        inner: Arc<AcpClient>,
        inner_events: mpsc::UnboundedReceiver<AgentEvent>,
        env: ExecutionEnv,
    ) -> Connection {
        let tracker = Arc::new(WireTracker::new(env));
        let (outer_tx, outer_rx) = mpsc::unbounded_channel();

        Connection {
            client: Arc::new(Self {
                inner,
                tracker,
                outer_tx,
                pending_inner_rx: AsyncMutex::new(Some(inner_events)),
            }),
            events: outer_rx,
        }
    }
}

#[async_trait]
impl AgentClient for KimiSessionClient {
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState> {
        if let Some(id) = native_id {
            self.tracker.set_active_session(id);
        }
        let cfg = self.inner.start(cwd, native_id).await?;

        if let Some(mut inner_rx) = self.pending_inner_rx.lock().await.take() {
            let mut initialized_sid: Option<String> = None;
            while let Ok(ev) = inner_rx.try_recv() {
                match &ev {
                    AgentEvent::SessionInitialized { session_id, .. } => {
                        self.tracker.set_active_session(session_id);
                        initialized_sid = Some(session_id.clone());
                    }
                    AgentEvent::SessionPersisted { session_id } => {
                        self.tracker.set_active_session(session_id);
                    }
                    _ => {}
                }
                let _ = self.outer_tx.send(ev);
            }
            if let Some(sid) = initialized_sid
                && let Some(delta) = self.tracker.poll_usage_delta(&sid, false).await
            {
                let _ = self.outer_tx.send(AgentEvent::UsageUpdated {
                    context: delta.context,
                    turn_usage: None,
                });
            }
            spawn_kimi_event_forwarder(inner_rx, self.outer_tx.clone(), Arc::clone(&self.tracker));
        }

        Ok(cfg)
    }

    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()> {
        self.inner.configure(session_id, key, value).await
    }

    async fn prompt(&self, session_id: &str, input: PromptInput) -> Result<()> {
        self.tracker.set_active_session(session_id);
        self.inner.prompt(session_id, input).await.map(|_| ())
    }

    async fn set_archived(&self, session_id: &str, archived: bool) -> Result<()> {
        self.inner.set_archived(session_id, archived).await
    }

    async fn fork(&self, session_id: &str, cwd: &str) -> Result<NativeSessionSummary> {
        self.inner.fork(session_id, cwd).await
    }

    async fn compact(&self, session_id: &str) -> Result<()> {
        self.tracker.set_active_session(session_id);
        self.inner.compact(session_id).await
    }

    fn change_fast_mode(&self, change: FastModeChange) -> Result<bool> {
        self.inner.change_fast_mode(change)
    }

    async fn feedback(&self, session_id: &str, reason: &str) -> Result<()> {
        self.inner.feedback(session_id, reason).await
    }

    fn cancel(&self, session_id: &str) -> Result<()> {
        self.inner.cancel(session_id)
    }

    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()> {
        self.inner.respond_permission(id, option)
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
}

fn is_safe_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && !session_id.contains('/')
        && !session_id.contains('\\')
        && !session_id.contains("..")
}

async fn find_wire_jsonl_path(
    env: &ExecutionEnv,
    home: &str,
    session_id: &str,
) -> Option<String> {
    let sessions_dir = format!("{}/.kimi-code/sessions", home.trim_end_matches(['/', '\\']));

    if env.is_wsl() && !cfg!(windows) {
        let out = env
            .exec(
                "find",
                &[
                    &sessions_dir,
                    "-mindepth",
                    "2",
                    "-maxdepth",
                    "2",
                    "-type",
                    "d",
                    "-name",
                    session_id,
                ],
                None,
            )
            .await
            .ok()?;
        let dir = out
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())?;
        return Some(format!("{dir}/agents/main/wire.jsonl"));
    }

    let host_sessions = env.to_host_path(&sessions_dir);
    let sid = session_id.to_owned();
    let sessions_dir_owned = sessions_dir.clone();
    tokio::task::spawn_blocking(move || {
        let entries = std::fs::read_dir(&host_sessions).ok()?;
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let Some(wd_name) = entry.file_name().into_string().ok() else {
                continue;
            };
            let candidate = entry
                .path()
                .join(&sid)
                .join("agents")
                .join("main")
                .join("wire.jsonl");
            if candidate.is_file() {
                return Some(format!("{sessions_dir_owned}/{wd_name}/{sid}/agents/main/wire.jsonl"));
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

/// Reads complete newline-terminated bytes appended after `byte_offset`.
/// Never consumes an incomplete trailing line so concurrent appends never corrupt JSON parsing.
async fn read_wire_delta(
    env: &ExecutionEnv,
    wire_path: &str,
    byte_offset: u64,
) -> Option<(Vec<u8>, u64)> {
    let raw = if env.is_wsl() && !cfg!(windows) {
        let start_arg = format!("+{}", byte_offset.saturating_add(1));
        let out = env
            .exec("tail", &["-c", &start_arg, "--", wire_path], None)
            .await
            .ok()?;
        if !out.success() {
            return None;
        }
        out.stdout.into_bytes()
    } else {
        let host_path = env.to_host_path(wire_path);
        let mut file = tokio::fs::File::open(&host_path).await.ok()?;
        let len = file.metadata().await.ok()?.len();
        if len <= byte_offset {
            return None;
        }
        file.seek(SeekFrom::Start(byte_offset)).await.ok()?;
        let to_read = ((len - byte_offset) as usize).min(MAX_WIRE_DELTA_BYTES);
        let mut buf = vec![0u8; to_read];
        let n = file.read(&mut buf).await.ok()?;
        buf.truncate(n);
        buf
    };

    let last_nl = raw.iter().rposition(|&b| b == b'\n')?;
    let consumed = (last_nl + 1) as u64;
    Some((raw[..=last_nl].to_vec(), consumed))
}

/// Parses all `usage.record` JSONL lines in `chunk`:
/// - `turn_usage` sums every LLM step across the turn (so multi-tool turns report total spend).
/// - `context` takes the **last** step's prompt+output footprint, which matches the live context window.
pub(crate) fn parse_wire_usage_records(
    chunk: &str,
    context_sizes: &HashMap<String, u64>,
) -> Option<WireUsageDelta> {
    let mut saw_any = false;
    let mut turn_usage = TurnUsage::default();
    let mut last_context = ContextUsage { used: 0, size: 0 };

    for line in chunk.lines() {
        if !line.contains("\"usage.record\"") {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if val.get("type").and_then(Value::as_str) != Some("usage.record") {
            continue;
        }
        let Some(usage) = val.get("usage").and_then(Value::as_object) else {
            continue;
        };
        let input_other = usage.get("inputOther").and_then(Value::as_u64).unwrap_or(0);
        let cache_read = usage
            .get("inputCacheRead")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cache_write = usage
            .get("inputCacheCreation")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = usage.get("output").and_then(Value::as_u64).unwrap_or(0);
        let prompt_tokens = input_other
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        let step_total = prompt_tokens.saturating_add(output);
        if step_total == 0 {
            continue;
        }

        saw_any = true;
        turn_usage.input_tokens = turn_usage.input_tokens.saturating_add(prompt_tokens);
        turn_usage.output_tokens = turn_usage.output_tokens.saturating_add(output);
        turn_usage.cached_read_tokens = turn_usage.cached_read_tokens.saturating_add(cache_read);
        turn_usage.cached_write_tokens = turn_usage.cached_write_tokens.saturating_add(cache_write);
        turn_usage.total_tokens = turn_usage.total_tokens.saturating_add(step_total);

        let model = val.get("model").and_then(Value::as_str).unwrap_or_default();
        let max_ctx = context_sizes
            .get(model)
            .copied()
            .unwrap_or_else(|| default_context_size_for_model(model));
        last_context = ContextUsage {
            used: step_total,
            size: max_ctx,
        };
    }

    saw_any.then_some(WireUsageDelta {
        context: last_context,
        turn_usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_step_kimi_wire_usage_records_and_uses_last_step_for_context() {
        let jsonl = concat!(
            "{\"type\":\"turn.prompt\",\"turnId\":0}\n",
            "{\"type\":\"usage.record\",\"agentId\":\"main\",\"model\":\"kimi-code/kimi-for-coding\",\"usage\":{\"inputOther\":1877,\"output\":35,\"inputCacheRead\":11776,\"inputCacheCreation\":0},\"usageScope\":\"turn\"}\n",
            "{\"type\":\"usage.record\",\"agentId\":\"main\",\"model\":\"kimi-code/k3-256k\",\"usage\":{\"inputOther\":2400,\"output\":120,\"inputCacheRead\":14000,\"inputCacheCreation\":50},\"usageScope\":\"turn\"}\n",
        );
        let mut sizes = HashMap::new();
        sizes.insert("kimi-code/kimi-for-coding".into(), 1_048_576);
        sizes.insert("kimi-code/k3-256k".into(), 262_144);

        let delta = parse_wire_usage_records(jsonl, &sizes).expect("wire usage delta");
        // Total across both steps
        assert_eq!(delta.turn_usage.input_tokens, (1877 + 11776) + (2400 + 14000 + 50));
        assert_eq!(delta.turn_usage.output_tokens, 35 + 120);
        assert_eq!(delta.turn_usage.cached_read_tokens, 11776 + 14000);
        assert_eq!(delta.turn_usage.cached_write_tokens, 50);
        assert_eq!(
            delta.turn_usage.total_tokens,
            delta.turn_usage.input_tokens + delta.turn_usage.output_tokens
        );
        // Live context window reflects the latest LLM step
        assert_eq!(delta.context.used, 2400 + 14000 + 50 + 120);
        assert_eq!(delta.context.size, 262_144);
    }

    #[test]
    fn ignores_non_usage_lines_and_rejects_traversal_session_ids() {
        assert!(parse_wire_usage_records("{\"type\":\"metadata\"}\n", &HashMap::new()).is_none());
        assert!(!is_safe_session_id("../secret"));
        assert!(!is_safe_session_id("a/b"));
        assert!(is_safe_session_id("session_6cb74947-6352-4d12-987e-ad8b63af38e2"));
    }
}
