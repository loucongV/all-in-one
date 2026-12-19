//! Codex App Server v2, over a dedicated stdio connection per session.
mod discovery;
mod events;
mod rpc;

use std::sync::{Arc, Mutex};

use aio_agent::*;
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};

use rpc::Rpc;

pub struct Codex;

#[async_trait]
impl AgentProvider for Codex {
    fn kind(&self) -> AgentKind {
        AgentKind::Codex
    }
    fn protocol(&self) -> &'static str {
        "App Server"
    }
    fn options(&self) -> SessionConfigState {
        let mut efforts = effort_options();
        efforts.insert(
            1,
            SelectOption {
                value: "minimal".into(),
                name: "最低".into(),
                description: Some("使用最少推理".into()),
            },
        );
        SessionConfigState {
            available_modes: choices(&[
                ("untrusted", "仅信任安全命令", "执行未受信任的命令前询问"),
                ("on-request", "按需审批", "需要额外权限时请求审批"),
                ("never", "禁止提权申请", "保留沙箱限制，不发起额外权限请求"),
            ]),
            available_thought_levels: efforts,
            ..Default::default()
        }
    }

    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()> {
        discovery::probe(target, report).await
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        let (rpc, _) = Rpc::open(&target).await?;
        let threads = rpc
            .pages("thread/list", json!({"cwd":target.cwd,"archived":false}))
            .await?;
        rpc.shutdown().await;
        threads
            .into_iter()
            .map(|thread| {
                let session_id = thread["id"]
                    .as_str()
                    .context("Codex 历史缺少 ID")?
                    .to_owned();
                let title = thread["name"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .or_else(|| thread["preview"].as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&session_id)
                    .chars()
                    .take(120)
                    .collect();
                Ok(NativeSessionSummary {
                    session_id,
                    title,
                    cwd: thread["cwd"]
                        .as_str()
                        .context("Codex 历史缺少工作目录")?
                        .into(),
                    updated_at: discovery::timestamp(&thread["updatedAt"]),
                })
            })
            .collect()
    }

    async fn connect(&self, target: Target<'_>) -> Result<Connection> {
        let (rpc, events) = Rpc::open(&target).await?;
        let client = Arc::new(Client {
            rpc,
            config: Mutex::default(),
        });
        Ok(Connection { client, events })
    }
}

struct Client {
    rpc: Arc<Rpc>,
    config: Mutex<SessionConfigState>,
}

impl Client {
    async fn replay(&self, id: &str, response: &Value) -> Result<()> {
        // Recent versions can truncate mid-turn. Request all items in chronological order.
        if response["itemsBackwardsCursor"].is_string()
            || response["turnsBackwardsCursor"].is_string()
        {
            let entries = self
                .rpc
                .pages(
                    "thread/items/list",
                    json!({"threadId":id,"sortDirection":"asc"}),
                )
                .await?;
            for entry in entries {
                if let Some(event) = events::replay_item(&entry["item"]) {
                    let _ = self.rpc.events.send(event);
                }
            }
        } else {
            for turn in response["thread"]["turns"]
                .as_array()
                .context("Codex 未返回历史轮次")?
            {
                for item in turn["items"].as_array().context("Codex 未返回轮次详情")? {
                    if let Some(event) = events::replay_item(item) {
                        let _ = self.rpc.events.send(event);
                    }
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl AgentClient for Client {
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState> {
        let request = match native_id {
            Some(id) => {
                self.rpc
                    .call("thread/resume", json!({"threadId":id,"cwd":cwd}))
                    .await?
            }
            None => self.rpc.call("thread/start", json!({"cwd":cwd})).await?,
        };
        let thread = &request["thread"];
        let id = thread["id"].as_str().context("Codex 未返回线程 ID")?;
        if let Some(expected) = native_id {
            ensure!(id == expected, "Codex 返回了不同的线程");
            self.replay(id, &request).await?;
        }
        self.rpc.stream.lock().unwrap().thread = Some(id.to_owned());
        let mut config = Codex.options();
        config.mode = request["approvalPolicy"].as_str().map(str::to_owned);
        config.model = request["model"].as_str().map(str::to_owned);
        config.thought_level = request["reasoningEffort"].as_str().map(str::to_owned);
        if let Ok(models) = self.rpc.pages("model/list", json!({})).await {
            config.available_models = models
                .iter()
                .filter_map(|m| {
                    let value = m["model"].as_str()?;
                    Some(SelectOption {
                        value: value.into(),
                        name: m["displayName"].as_str().unwrap_or(value).into(),
                        description: m["description"].as_str().map(str::to_owned),
                    })
                })
                .collect();
        }
        *self.config.lock().unwrap() = config.clone();
        let _ = self.rpc.events.send(AgentEvent::SessionInitialized {
            resumable: native_id.is_some(),
            session_id: id.into(),
            config: config.clone(),
            tier_name: None,
        });
        if let Some(title) = thread["name"]
            .as_str()
            .or_else(|| thread["preview"].as_str())
        {
            let _ = self.rpc.events.send(AgentEvent::TitleUpdated {
                title: title.chars().take(120).collect(),
            });
        }
        Ok(config)
    }

    async fn configure(&self, _: &str, key: ConfigKey, value: &str) -> Result<()> {
        let mut config = self.config.lock().unwrap();
        ensure!(!value.trim().is_empty(), "配置不能为空");
        match key {
            ConfigKey::Mode => {
                ensure!(
                    config.available_modes.iter().any(|m| m.value == value),
                    "Codex 审批策略无效"
                );
                config.mode = Some(value.into());
            }
            ConfigKey::Model => config.model = Some(value.into()),
            ConfigKey::ThoughtLevel => {
                ensure!(
                    config
                        .available_thought_levels
                        .iter()
                        .any(|o| o.value == value),
                    "Codex 推理强度无效"
                );
                config.thought_level = Some(value.into());
            }
        }
        let _ = self.rpc.events.send(AgentEvent::ConfigUpdated {
            config: config.clone(),
        });
        Ok(())
    }

    async fn prompt(&self, id: &str, input: PromptInput) -> Result<()> {
        let mut blocks = Vec::new();
        if !input.text.is_empty() {
            blocks.push(json!({"type":"text","text":input.text}));
        }
        for image in input.images {
            blocks.push(json!({"type":"image","url":format!("data:{};base64,{}",image.mime_type,image.base64_data)}));
        }
        ensure!(!blocks.is_empty(), "消息不能为空");
        let mut params = json!({"threadId":id, "input":blocks});
        let config = self.config.lock().unwrap().clone();
        for (key, value) in [
            ("model", config.model),
            ("approvalPolicy", config.mode),
            ("effort", config.thought_level),
        ] {
            if let Some(value) = value {
                params[key] = json!(value);
            }
        }
        self.rpc.stream.lock().unwrap().starting = true;
        self.rpc.call("turn/start", params).await?;
        Ok(())
    }
    fn cancel(&self, id: &str) -> Result<()> {
        self.rpc.stream.lock().unwrap().cancel(&self.rpc, id)
    }
    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()> {
        self.rpc
            .stream
            .lock()
            .unwrap()
            .approve(&self.rpc, id, option)
    }
    async fn shutdown(&self) {
        self.rpc.shutdown().await;
    }
}
