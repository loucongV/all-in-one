//! Claude Code CLI adapter: one `claude -p` process per session speaking bidirectional
//! `stream-json` (the same transport the Claude Agent SDK uses), with in-band permission
//! prompts (`--permission-prompt-tool stdio`) and runtime `set_model` / `set_permission_mode`.
mod commands;
mod discovery;
mod events;
mod process;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use aio_agent::*;
use aio_platform::{EnvOverlay, ExecutionEnv};
use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use process::ClaudeProcess;

pub struct Claude;

#[async_trait]
impl AgentProvider for Claude {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn protocol(&self) -> &'static str {
        "Stream JSON"
    }

    fn full_access_mode(&self) -> Option<&'static str> {
        Some(commands::FULL_ACCESS)
    }

    fn commands(&self) -> &'static [AgentCommand] {
        commands::commands()
    }

    fn options(&self) -> SessionConfigState {
        commands::options()
    }

    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()> {
        discovery::probe(target, report).await
    }

    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
        discovery::list_sessions(target).await
    }

    async fn delete_session(&self, target: Target<'_>, session_id: &str) -> Result<()> {
        discovery::delete_session(target, session_id).await
    }

    async fn connect(&self, target: Target<'_>) -> Result<Connection> {
        let (events_tx, events) = mpsc::unbounded_channel();
        let client = Arc::new(Client {
            env: target.env.clone(),
            binary: target.binary.to_owned(),
            cwd: target.cwd.to_owned(),
            mcp_servers: target.mcp_servers.to_vec(),
            env_overlay: target.env_overlay.clone(),
            events_tx,
            process: Mutex::new(None),
            starting: AtomicBool::new(false),
            config: Arc::new(Mutex::new(commands::options())),
        });
        Ok(Connection { client, events })
    }
}

/// Session client. The `claude -p` child is spawned lazily in [`AgentClient::start`] because
/// `--resume` must be known on the command line, and the workbench only reveals the native
/// session id at that point.
struct Client {
    env: ExecutionEnv,
    binary: String,
    cwd: String,
    mcp_servers: Vec<McpServerInjection>,
    env_overlay: EnvOverlay,
    events_tx: mpsc::UnboundedSender<AgentEvent>,
    process: Mutex<Option<Arc<ClaudeProcess>>>,
    starting: AtomicBool,
    config: Arc<Mutex<SessionConfigState>>,
}

struct StartingGuard<'a>(&'a AtomicBool);
impl Drop for StartingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Client {
    fn emit(&self, event: AgentEvent) {
        let _ = self.events_tx.send(event);
    }

    fn with_config(&self, f: impl FnOnce(&mut SessionConfigState)) {
        let mut config = self.config.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut config);
        let snapshot = config.clone();
        drop(config);
        self.emit(AgentEvent::ConfigUpdated { config: snapshot });
    }

    fn process(&self) -> Result<Arc<ClaudeProcess>> {
        self.process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .context("Claude Code 会话尚未启动")
    }

    async fn send_user(&self, process: &ClaudeProcess, content: Vec<Value>, compacting: bool) -> Result<()> {
        ensure!(!content.is_empty(), "消息不能为空");
        process
            .stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .begin_turn(compacting);
        process.send(json!({
            "type": "user",
            "message": { "role": "user", "content": content },
        }))
    }
}

#[async_trait]
impl AgentClient for Client {
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState> {
        let resume = native_id.map(str::trim).filter(|id| !id.is_empty());
        ensure!(
            !self.starting.swap(true, Ordering::SeqCst),
            "Claude Code 会话正在启动"
        );
        let _starting_guard = StartingGuard(&self.starting);
        ensure!(
            self.process
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none(),
            "Claude Code 会话已启动"
        );
        let cwd = if cwd.trim().is_empty() { self.cwd.as_str() } else { cwd };
        let target = Target {
            env: &self.env,
            binary: &self.binary,
            cwd,
            mcp_servers: &self.mcp_servers,
            env_overlay: self.env_overlay.clone(),
        };
        let process = ClaudeProcess::spawn(
            &target,
            resume,
            resume.is_none(),
            Arc::clone(&self.config),
            self.events_tx.clone(),
        )
        .await?;
        *self.process.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&process));

        // Mirrors the Agent SDK handshake: `initialize` returns the slash-command catalogue
        // without needing a first user turn (the `system/init` event only follows one).
        match process.control(json!({"subtype": "initialize"})).await {
            Ok(response) => {
                let commands: Vec<SlashCommandInfo> = response["commands"]
                    .as_array()
                    .map(|list| {
                        list.iter()
                            .filter_map(|c| {
                                let name = c["name"].as_str()?;
                                Some(SlashCommandInfo {
                                    name: name.trim_start_matches('/').to_owned(),
                                    description: c["description"]
                                        .as_str()
                                        .unwrap_or("")
                                        .to_owned(),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !commands.is_empty() {
                    process
                        .stream
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .mark_described_commands();
                    self.emit(AgentEvent::AvailableCommands { commands });
                }
            }
            Err(err) => tracing::debug!(%err, "claude initialize control request unavailable"),
        }

        let config = self.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.emit(AgentEvent::SessionInitialized {
            // Fresh sessions receive their real id through `SessionPersisted` on the first turn.
            session_id: resume.unwrap_or_default().to_owned(),
            resumable: resume.is_some(),
            config: config.clone(),
            tier_name: None,
        });
        Ok(config)
    }

    async fn configure(&self, _session_id: &str, key: ConfigKey, value: &str) -> Result<()> {
        let process = self.process()?;
        let value = value.trim();
        ensure!(!value.is_empty(), "配置不能为空");
        match key {
            ConfigKey::Mode => {
                ensure!(
                    self.config
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .available_modes
                        .iter()
                        .any(|m| m.value == value),
                    "Claude Code 权限模式无效"
                );
                process
                    .control(json!({"subtype": "set_permission_mode", "mode": value}))
                    .await?;
                self.with_config(|config| config.mode = Some(value.to_owned()));
            }
            ConfigKey::Model => {
                process
                    .control(json!({"subtype": "set_model", "model": value}))
                    .await?;
                self.with_config(|config| config.model = Some(value.to_owned()));
            }
            ConfigKey::ThoughtLevel => {
                anyhow::bail!("Claude Code 仅支持在启动时通过 --effort 指定推理强度")
            }
        }
        Ok(())
    }

    async fn prompt(&self, _session_id: &str, input: PromptInput) -> Result<()> {
        let process = self.process()?;
        let mut content = Vec::new();
        if !input.text.trim().is_empty() {
            content.push(json!({"type": "text", "text": input.text}));
        }
        for image in input.images {
            content.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image.mime_type,
                    "data": image.base64_data,
                }
            }));
        }
        self.send_user(&process, content, false).await
    }

    async fn compact(&self, _session_id: &str) -> Result<()> {
        let process = self.process()?;
        self.send_user(&process, vec![json!({"type": "text", "text": "/compact"})], true)
            .await
    }

    fn cancel(&self, _session_id: &str) -> Result<()> {
        let process = self.process()?;
        process
            .stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .note_cancel();
        process.send(json!({
            "type": "control_request",
            "request_id": uuid::Uuid::new_v4().to_string(),
            "request": { "subtype": "interrupt" },
        }))
    }

    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()> {
        let process = self.process()?;
        let request_id = id.to_string();
        let input = process
            .stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .resolve_approval(&request_id)
            .context("审批已失效")?;
        let response = match option {
            "allow" => json!({ "behavior": "allow", "updatedInput": input }),
            "deny" => json!({
                "behavior": "deny",
                "message": "用户拒绝了此操作",
                "interrupt": false,
            }),
            other => anyhow::bail!("无效的审批选项: {other}"),
        };
        process.send(json!({
            "type": "control_response",
            "response": { "request_id": request_id, "response": response },
        }))?;
        self.emit(AgentEvent::PermissionResolved {
            request_id: id,
            option_id: option.to_owned(),
        });
        Ok(())
    }

    async fn shutdown(&self) {
        let process = self
            .process
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(process) = process {
            process.shutdown().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_agent::AgentProvider;

    #[test]
    fn claude_declares_stream_json_protocol_without_live_steer_or_fork() {
        assert_eq!(Claude.kind(), AgentKind::Claude);
        assert_eq!(Claude.protocol(), "Stream JSON");
        assert_eq!(Claude.full_access_mode(), Some(commands::FULL_ACCESS));
        assert!(!Claude.supports_live_steer());
        assert!(!Claude.commands().contains(&AgentCommand::Fork));
        assert!(Claude.commands().contains(&AgentCommand::Compact));
    }
}
