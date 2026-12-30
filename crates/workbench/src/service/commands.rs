use std::io::Write;

use aio_agent::{AgentCommand, FastModeChange};
use anyhow::ensure;

use super::*;

#[derive(Debug)]
pub enum SessionCommand {
    Fork,
    Side,
    Compact,
    Archive(bool),
    Fast(FastModeChange),
    Feedback(String),
    Share,
}

#[derive(Debug, PartialEq)]
pub enum CommandOutcome {
    Created { session_id: String, side: bool },
    Archived(bool),
    Snapshot(String),
    Message(&'static str),
}

impl SessionCommand {
    fn kind(&self) -> AgentCommand {
        match self {
            Self::Fork => AgentCommand::Fork,
            Self::Side => AgentCommand::Side,
            Self::Compact => AgentCommand::Compact,
            Self::Archive(_) => AgentCommand::Archive,
            Self::Fast(_) => AgentCommand::Fast,
            Self::Feedback(_) => AgentCommand::Feedback,
            Self::Share => AgentCommand::Share,
        }
    }
}

impl WorkbenchService {
    async fn command_client(&self, record: &SessionRecord) -> Result<Arc<dyn AgentClient>> {
        let project = self.get_project(&record.project_id).context("项目不存在")?;
        let binary = self.binary(record.agent_kind, &project.env).await?;
        let connection = self
            .provider(record.agent_kind)
            .connect(self.agent_target(record.agent_kind, &project.env, &binary, &record.cwd))
            .await?;
        Ok(connection.client)
    }

    pub async fn execute_command(
        self: &Arc<Self>,
        sid: &str,
        command: SessionCommand,
    ) -> Result<CommandOutcome> {
        let snapshot = self.session_snapshot(sid).context("会话不存在")?;
        let record = &snapshot.record;
        let provider = self.provider(record.agent_kind);
        let supported = provider.commands().contains(&command.kind());
        if let SessionCommand::Archive(archived) = command {
            ensure_idle(record)?;
            ensure!(archived != record.archived, "归档状态已经变更");
            // Historical local-only archives have no remote state to restore.
            if supported
                && let Some(id) = record.native_session_id.as_deref()
                && (archived || self.repo.native_archive(sid)?)
            {
                let active = self.live.read().unwrap().get(sid).map(|s| s.client.clone());
                if let Some(client) = active {
                    client.set_archived(id, archived).await?;
                } else {
                    let client = self.command_client(record).await?;
                    let result = client.set_archived(id, archived).await;
                    client.shutdown().await;
                    result?;
                }
                self.repo.mark_native_archive(sid, archived)?;
                if archived {
                    self.disconnect_session(sid)?;
                }
            }
            self.set_session_archived(sid, archived)?;
            return Ok(CommandOutcome::Archived(archived));
        }
        ensure!(supported, "{} 不支持该指令", record.agent_kind.name());
        if matches!(command, SessionCommand::Share) {
            let url = tokio::task::spawn_blocking(move || {
                let directory = dirs::home_dir()
                    .context("用户目录不可用")?
                    .join("aio-exports");
                write_snapshot(&snapshot.timeline, &directory)
            })
            .await??;
            return Ok(CommandOutcome::Snapshot(url));
        }
        ensure!(!record.archived, "请先取消归档");
        ensure_idle(record)?;
        if matches!(command, SessionCommand::Fork | SessionCommand::Side) {
            let side = matches!(command, SessionCommand::Side);
            let id = record
                .native_session_id
                .as_deref()
                .context("请先完成一轮会话")?;
            // A fork owns the new thread until its writer exits. Release it
            // before the new session opens a dedicated connection.
            let client = self.command_client(record).await?;
            let result = client.fork(id, &record.cwd).await;
            client.shutdown().await;
            let mut native = result?;
            let prefix = if side { "侧边" } else { "分支" };
            native.title = format!("{prefix} · {}", record.title);
            let branch =
                self.import_native_session(&record.project_id, record.agent_kind, native)?;
            // Retain the user's per-session restrictions even before the next turn.
            self.mutate_session(&branch.id, |s| {
                s.record.title_locked = true;
                s.record.model_id = record.model_id.clone();
                s.record.mode_id = record.mode_id.clone();
                s.record.thought_level = record.thought_level.clone();
            });
            self.persist_session(&branch.id);
            return Ok(CommandOutcome::Created {
                session_id: branch.id,
                side,
            });
        }
        self.ensure_connected(sid).await?;
        let (client, native_id) = self
            .live
            .read()
            .unwrap()
            .get(sid)
            .map(|s| (s.client.clone(), s.native_session_id.clone()))
            .context("会话已断开")?;
        match command {
            SessionCommand::Compact => {
                ensure!(
                    record.native_session_id.is_some(),
                    "当前会话还没有可压缩的历史"
                );
                self.mutate_session(sid, |s| s.record.status = SessionStatus::Running);
                if let Err(err) = client.compact(&native_id).await {
                    self.mutate_session(sid, |s| s.record.status = record.status);
                    return Err(err);
                }
                // Re-inject bound role SOUL/MEMORY after context compaction.
                self.invalidate_role_injection_for_session(sid);
                Ok(CommandOutcome::Message("已请求压缩上下文"))
            }
            SessionCommand::Feedback(reason) => {
                client.feedback(&native_id, reason.trim()).await?;
                Ok(CommandOutcome::Message("反馈已提交"))
            }
            SessionCommand::Fast(change) => {
                let enabled = client.change_fast_mode(change)?;
                Ok(CommandOutcome::Message(if enabled {
                    "当前会话已启用快速模式"
                } else {
                    "当前会话已切换为标准速度"
                }))
            }
            SessionCommand::Archive(_)
            | SessionCommand::Share
            | SessionCommand::Fork
            | SessionCommand::Side => unreachable!(),
        }
    }
}

fn ensure_idle(record: &SessionRecord) -> Result<()> {
    ensure!(
        !matches!(
            record.status,
            SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
        ),
        "请等待当前会话完成后再操作"
    );
    Ok(())
}

// A shareable snapshot must not include tool output, hidden reasoning or attachment paths.
fn write_snapshot<T: AsRef<TimelineItem>>(timeline: &[T], directory: &Path) -> Result<String> {
    let mut text = String::new();
    for item in timeline {
        let (author, content) = match item.as_ref() {
            TimelineItem::UserMessage { text, .. } => ("用户", text),
            TimelineItem::AssistantMessage { text, .. } => ("助手", text),
            _ => continue,
        };
        text.push_str(author);
        text.push('\n');
        text.push_str(content);
        text.push_str("\n\n");
    }
    ensure!(!text.is_empty(), "当前会话没有可分享的文字");
    std::fs::create_dir_all(directory)?;
    let file = directory.join(format!("chat-{}.txt", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&file)?.write_all(text.as_bytes())?;
    Ok(url::Url::from_file_path(file)
        .map_err(|_| anyhow!("无法生成本地链接"))?
        .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_snapshot_only_contains_visible_chat_text() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let timeline = [
            TimelineItem::Thought {
                id: "1".into(),
                text: "hidden".into(),
            },
            TimelineItem::UserMessage {
                id: "2".into(),
                text: "question".into(),
                image_paths: vec!["/private/a.png".into()],
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "3".into(),
                text: "answer".into(),
                agent_kind: None,
            },
        ];
        let directory = dir.path().join("聊天 记录");
        assert!(write_snapshot(&timeline[..1], &directory).is_err());
        assert!(!directory.exists());
        let link = write_snapshot(&timeline, &directory)?;
        let path = url::Url::parse(&link)?.to_file_path().unwrap();
        assert_eq!(path.parent(), Some(directory.as_path()));
        assert_eq!(
            std::fs::read_to_string(&path)?,
            "用户\nquestion\n\n助手\nanswer\n\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        }
        Ok(())
    }
}
