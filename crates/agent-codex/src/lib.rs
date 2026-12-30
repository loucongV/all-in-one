//! Codex App Server v2, over a dedicated stdio connection per session.
mod commands;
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
    fn full_access_mode(&self) -> Option<&'static str> {
        Some(commands::FULL_ACCESS)
    }
    fn supports_live_steer(&self) -> bool {
        true
    }
    fn commands(&self) -> &'static [AgentCommand] {
        use AgentCommand::*;
        &[
            Side,
            Share,
            Fork,
            Init,
            Compact,
            Feedback,
            Archive,
            Fast,
            Reasoning,
            Model,
            Permissions,
        ]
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
                (
                    commands::FULL_ACCESS,
                    "完全访问权限",
                    "关闭沙箱和审批，可读写工作区外文件并联网",
                ),
            ]),
            available_thought_levels: efforts,
            ..Default::default()
        }
    }

    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()> {
        discovery::probe(target, report).await
    }

    async fn fetch_quota(&self, target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        discovery::fetch_quota(target).await
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        let (rpc, _) = Rpc::open(&target).await?;
        let threads_res = rpc
            .pages("thread/list", json!({"cwd":target.cwd,"archived":false}))
            .await;
        rpc.shutdown().await;
        let threads = threads_res?;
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

    async fn delete_session(&self, target: Target<'_>, session_id: &str) -> Result<()> {
        let id = session_id.trim();
        ensure!(!id.is_empty(), "Codex 原生线程 ID 不能为空");
        let (rpc, _) = Rpc::open(&target).await?;
        let res = rpc.call("thread/delete", json!({ "threadId": id })).await;
        rpc.shutdown().await;
        match res {
            Ok(_) => Ok(()),
            Err(err) => {
                let lower = err.to_string().to_ascii_lowercase();
                if lower.contains("not found")
                    || lower.contains("does not exist")
                    || lower.contains("no such")
                    || lower.contains("no rollout")
                {
                    Ok(())
                } else {
                    Err(err)
                }
            }
        }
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
    config: Mutex<commands::SessionOptions>,
}

/// Redacts bearer tokens and URL credentials/query parameters before emitting MCP startup errors
/// into the persisted session timeline.
fn sanitize_mcp_notice_error(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(200));
    let mut tokens = raw.split_whitespace().peekable();
    while let Some(tok) = tokens.next() {
        if !out.is_empty() {
            out.push(' ');
        }
        if tok.eq_ignore_ascii_case("bearer") && tokens.peek().is_some() {
            let _ = tokens.next();
            out.push_str("Bearer ***");
            continue;
        }
        if (tok.starts_with("http://") || tok.starts_with("https://"))
            && let Some((scheme, rest)) = tok.split_once("://")
        {
            let without_query = rest.split_once(['?', '#']).map(|(h, _)| h).unwrap_or(rest);
            let without_userinfo = without_query
                .split_once('@')
                .map(|(_, host_and_path)| host_and_path)
                .unwrap_or(without_query);
            out.push_str(scheme);
            out.push_str("://");
            out.push_str(without_userinfo);
            continue;
        }
        out.push_str(tok);
        if out.len() >= 180 {
            break;
        }
    }
    out.chars().take(180).collect()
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
        self.rpc.stream.lock().unwrap().set_thread(id.to_owned());
        let mut options = commands::SessionOptions::from_start(&request);
        if let Ok(models) = self.rpc.pages("model/list", json!({})).await {
            options.read_models(&models);
            options.config.available_models = discovery::parse_model_options(&models);
        }
        let config = options.config.clone();
        *self.config.lock().unwrap() = options;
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
        // Non-blocking background check of MCP startup health so auth/network failures (e.g.
        // 401 OAuth required or 502 proxy mismatch) are surfaced cleanly instead of silently
        // leaving tools absent from the session.
        let rpc_weak = Arc::downgrade(&self.rpc);
        tokio::spawn(async move {
            let Some(rpc) = rpc_weak.upgrade() else {
                return;
            };
            let Ok(Ok(res)) = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                rpc.call("mcpServerStatus/list", json!({})),
            )
            .await
            else {
                return;
            };
            if rpc.was_shutdown_requested() {
                return;
            }
            let Some(servers) = res.get("data").and_then(Value::as_array) else {
                return;
            };
            for srv in servers {
                let Some(name) = srv.get("name").and_then(Value::as_str) else {
                    continue;
                };
                if is_reserved_builtin_mcp_name(name) {
                    continue;
                }
                let Some(err) = srv
                    .get("toolsError")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let lower = err.to_ascii_lowercase();
                let hint = if lower.contains("auth required") || lower.contains("401") {
                    format!(
                        "MCP「{name}」需要 OAuth 认证，当前未加载其工具。请前往「设置 → MCP 与 Skills」点击「OAuth 登录」完成授权。"
                    )
                } else if lower.contains("http 502") || lower.contains("http 503") {
                    format!(
                        "MCP「{name}」连接失败（代理返回 502/503，可能是内网域名未命中免代理规则）。请检查「设置 → 智能体代理」或「MCP 与 Skills」连通性检测。"
                    )
                } else {
                    let sanitized = sanitize_mcp_notice_error(err);
                    format!("MCP「{name}」启动失败，工具未加载：{sanitized}")
                };
                let _ = rpc.events.send(AgentEvent::Notice { message: hint });
            }
        });
        Ok(config)
    }

    async fn configure(&self, _: &str, key: ConfigKey, value: &str) -> Result<()> {
        let mut options = self.config.lock().unwrap();
        ensure!(!value.trim().is_empty(), "配置不能为空");
        match key {
            ConfigKey::Mode => {
                ensure!(
                    options
                        .config
                        .available_modes
                        .iter()
                        .any(|m| m.value == value),
                    "Codex 审批策略无效"
                );
                options.config.mode = Some(value.into());
            }
            ConfigKey::Model => {
                if options.config.fast_mode == Some(true) {
                    ensure!(
                        options.supports_fast(value),
                        "目标模型不支持快速模式，请先关闭快速模式"
                    );
                }
                options.config.model = Some(value.into());
            }
            ConfigKey::ThoughtLevel => {
                ensure!(
                    options
                        .config
                        .available_thought_levels
                        .iter()
                        .any(|o| o.value == value),
                    "Codex 推理强度无效"
                );
                options.config.thought_level = Some(value.into());
            }
        }
        let _ = self.rpc.events.send(AgentEvent::ConfigUpdated {
            config: options.config.clone(),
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

        // If a turn is in the brief startup window before `turn/start` returns its turn ID,
        // wait momentarily so an immediate steer targets `turn/steer` instead of racing a
        // duplicate `turn/start`.
        let mut active_turn = {
            let stream = self.rpc.stream.lock().unwrap();
            stream.active_turn()
        };
        if active_turn.is_none() && self.rpc.stream.lock().unwrap().is_starting() {
            for _ in 0..25 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                let stream = self.rpc.stream.lock().unwrap();
                active_turn = stream.active_turn();
                if active_turn.is_some() || !stream.is_starting() {
                    break;
                }
            }
        }

        // Codex App Server v2 natively supports mid-turn steering via `turn/steer` with an
        // `expectedTurnId` precondition. If the active turn finishes while the steer RPC is in
        // flight, fall back cleanly to `turn/start`.
        if let Some(expected_turn_id) = active_turn {
            let steer_params = json!({
                "threadId": id,
                "expectedTurnId": expected_turn_id,
                "input": blocks.clone(),
            });
            match self.rpc.call("turn/steer", steer_params).await {
                Ok(_) => return Ok(()),
                Err(err) => {
                    if self.rpc.stream.lock().unwrap().active_turn().is_some() {
                        return Err(err);
                    }
                }
            }
        }

        let mut params = json!({"threadId":id, "input":blocks});
        self.config.lock().unwrap().apply_turn(&mut params);
        self.rpc.stream.lock().unwrap().begin_turn();
        let res = match self.rpc.call("turn/start", params).await {
            Ok(res) => res,
            Err(err) => {
                self.rpc.stream.lock().unwrap().abort_turn_start();
                return Err(err);
            }
        };
        if let Some(turn_id) = res["turn"]["id"].as_str() {
            self.rpc
                .stream
                .lock()
                .unwrap()
                .record_started_turn_if_missing(turn_id);
        }
        Ok(())
    }
    async fn set_archived(&self, session_id: &str, archived: bool) -> Result<()> {
        let method = if archived {
            "thread/archive"
        } else {
            "thread/unarchive"
        };
        self.rpc
            .call(method, json!({"threadId":session_id}))
            .await
            .map(|_| ())
    }

    async fn fork(&self, id: &str, cwd: &str) -> Result<NativeSessionSummary> {
        let response = self
            .rpc
            .call("thread/fork", json!({"threadId":id, "cwd":cwd}))
            .await?;
        let thread = &response["thread"];
        let child = thread["id"].as_str().context("分支缺少会话 ID")?;
        ensure!(!child.is_empty() && child != id, "分支会话 ID 无效");
        Ok(NativeSessionSummary {
            session_id: child.to_owned(),
            title: thread["name"].as_str().unwrap_or("会话分支").to_owned(),
            cwd: thread["cwd"]
                .as_str()
                .context("分支缺少工作目录")?
                .to_owned(),
            updated_at: discovery::timestamp(&thread["updatedAt"]),
        })
    }

    async fn compact(&self, id: &str) -> Result<()> {
        self.rpc.stream.lock().unwrap().start_compaction();
        if let Err(err) = self
            .rpc
            .call("thread/compact/start", json!({"threadId":id}))
            .await
        {
            self.rpc.stream.lock().unwrap().clear_compaction();
            return Err(err);
        }
        Ok(())
    }

    fn change_fast_mode(&self, change: FastModeChange) -> Result<bool> {
        let mut options = self.config.lock().unwrap();
        // Read and change the live tier together, even if the UI still shows the previous one.
        let enabled = match change {
            FastModeChange::Toggle => options.config.fast_mode != Some(true),
            FastModeChange::Set(enabled) => enabled,
        };
        if enabled {
            let model = options.config.model.as_deref().context("当前模型未知")?;
            ensure!(options.supports_fast(model), "当前模型未提供快速模式");
        }
        options.config.fast_mode = Some(enabled);
        let _ = self.rpc.events.send(AgentEvent::ConfigUpdated {
            config: options.config.clone(),
        });
        Ok(enabled)
    }

    async fn feedback(&self, id: &str, reason: &str) -> Result<()> {
        ensure!(!reason.trim().is_empty(), "请输入反馈内容");
        self.rpc
            .call(
                "feedback/upload",
                json!({
                    "classification":"other","includeLogs":false,"reason":reason,"threadId":id
                }),
            )
            .await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Stream;

    #[test]
    fn codex_reports_live_steer_support_and_tracks_active_turn_id() {
        assert!(Codex.supports_live_steer());

        let mut stream = Stream::default();
        assert_eq!(stream.active_turn(), None);
        assert!(!stream.is_starting());

        stream.begin_turn();
        stream.record_started_turn_if_missing("turn_001");
        assert_eq!(stream.active_turn().as_deref(), Some("turn_001"));

        // Subsequent calls do not overwrite an already-recorded turn id.
        stream.record_started_turn_if_missing("turn_002");
        assert_eq!(stream.active_turn().as_deref(), Some("turn_001"));
    }
}
