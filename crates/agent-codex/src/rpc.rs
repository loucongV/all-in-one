use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};
use std::time::Duration;

use aio_agent::stdio_rpc::StdioProcess;
use aio_agent::{AgentEvent, Target};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::events::Stream;

type Reply = oneshot::Sender<Result<Value>>;

pub struct Rpc {
    process: Arc<StdioProcess>,
    pending: Mutex<HashMap<i64, Reply>>,
    next_id: AtomicI64,
    pub stream: Mutex<Stream>,
    pub events: mpsc::UnboundedSender<AgentEvent>,
}

impl Rpc {
    pub async fn open(
        target: &Target<'_>,
    ) -> Result<(Arc<Self>, mpsc::UnboundedReceiver<AgentEvent>)> {
        let mut owned_args: Vec<String> = Vec::new();
        let mut extra_env: Vec<(String, String)> = Vec::new();
        for (idx, srv) in target.mcp_servers.iter().enumerate() {
            let safe_name: String = srv
                .name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            let env_var = format!("AIO_MCP_TOKEN_{idx}");
            owned_args.push("-c".to_owned());
            owned_args.push(format!(
                "mcp_servers.{safe_name}.url={}",
                serde_json::to_string(&srv.url).unwrap_or_else(|_| format!("\"{}\"", srv.url))
            ));
            owned_args.push("-c".to_owned());
            owned_args.push(format!(
                "mcp_servers.{safe_name}.bearer_token_env_var=\"{env_var}\""
            ));
            extra_env.push((env_var, srv.bearer_token.clone()));
        }
        owned_args.push("app-server".to_owned());
        owned_args.push("--stdio".to_owned());

        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let env_refs: Vec<(&str, &str)> = extra_env
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let (process, mut lines) = StdioProcess::spawn_with_env(
            target.env,
            target.binary,
            &arg_refs,
            target.cwd,
            &env_refs,
        )?;
        let (events, receiver) = mpsc::unbounded_channel();
        let rpc = Arc::new(Self {
            process,
            pending: Mutex::default(),
            next_id: AtomicI64::new(1),
            stream: Mutex::default(),
            events,
        });

        let weak = Arc::downgrade(&rpc);
        tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(rpc) = weak.upgrade() else {
                    return;
                };
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(method) = message["method"].as_str() {
                    rpc.stream.lock().unwrap().dispatch(
                        &rpc,
                        method,
                        &message["params"],
                        &message["id"],
                    );
                } else if let Some(id) = message["id"].as_i64()
                    && let Some(reply) = rpc.pending.lock().unwrap().remove(&id)
                {
                    let answer = match message.get("error") {
                        Some(err) if !err.is_null() => Err(anyhow!(
                            "Codex: {}",
                            err["message"].as_str().unwrap_or("RPC 失败")
                        )),
                        _ => message
                            .get("result")
                            .cloned()
                            .context("Codex 响应缺少 result"),
                    };
                    let _ = reply.send(answer);
                }
            }
            if let Some(rpc) = weak.upgrade() {
                rpc.pending.lock().unwrap().clear();
                let unexpected = !rpc.process.was_shutdown_requested();
                let stderr_tail = rpc.process.stderr_tail().await;
                let _ = rpc.events.send(AgentEvent::ProcessExited {
                    code: None,
                    stderr_tail,
                    unexpected,
                });
            }
        });
        rpc.call("initialize", json!({"clientInfo":{"name":"all-in-one","title":"All-in-One","version":env!("CARGO_PKG_VERSION")}})).await?;
        rpc.send(json!({"method":"initialized"}))?;
        Ok((rpc, receiver))
    }

    pub fn send(&self, message: Value) -> Result<()> {
        self.process
            .send_line(message.to_string())
            .map_err(|_| anyhow!("Codex stdin 已关闭"))
    }

    pub fn interrupt(&self, thread_id: &str, turn_id: &str) -> Result<()> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.send(json!({"id":id,"method":"turn/interrupt","params":{"threadId":thread_id,"turnId":turn_id}}))
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply, receiver) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, reply);
        if let Err(err) = self.send(json!({"method":method, "params":params, "id":id})) {
            self.pending.lock().unwrap().remove(&id);
            return Err(err);
        }
        match tokio::time::timeout(Duration::from_secs(45), receiver).await {
            Ok(response) => response.context("Codex 进程已关闭")?,
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                bail!("Codex {method} 超时")
            }
        }
    }

    pub async fn pages(&self, method: &str, mut params: Value) -> Result<Vec<Value>> {
        let mut entries = Vec::new();
        loop {
            let page = self.call(method, params.clone()).await?;
            entries.extend(
                page["data"]
                    .as_array()
                    .context("Codex 列表无效")?
                    .iter()
                    .cloned(),
            );
            let Some(next) = page["nextCursor"].as_str() else {
                break;
            };
            anyhow::ensure!(params["cursor"] != next, "Codex 分页游标重复");
            params["cursor"] = json!(next);
        }
        Ok(entries)
    }

    pub async fn shutdown(&self) {
        self.process.shutdown().await;
    }
}
