use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use aio_agent_agy::{
    AgyAcpClient, ChangedFile, CliHealth, ImageAttachment, NativeSessionSummary, PromptInput,
    QuotaSnapshot, RepoKind, RpcId, SessionConfigState, fetch_quota, probe_cli_health, worktree,
};
use aio_platform::{Database, ExecutionEnv};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use tokio::sync::broadcast;

use crate::models::{
    McpServerSummary, NoticeLevel, PreviewContent, ProjectRecord, SessionRecord, SessionStatus,
    SessionViewSnapshot, TimelineItem, UiPrefs, WorkbenchEvent, apply_agent_event,
};
use crate::repo::WorkbenchRepo;

struct LiveSession {
    client: Arc<AgyAcpClient>,
    native_session_id: String,
}

/// Core orchestrator for projects, Agy ACP sessions, worktrees, quota, and file/image preview.
/// Thread-safe and UI-agnostic so GPUI views stay purely reactive and non-blocking.
pub struct WorkbenchService {
    repo: WorkbenchRepo,
    runtime: tokio::runtime::Handle,
    events_tx: broadcast::Sender<WorkbenchEvent>,
    projects: RwLock<Vec<ProjectRecord>>,
    sessions: RwLock<HashMap<String, SessionViewSnapshot>>,
    live: RwLock<HashMap<String, LiveSession>>,
    cli_health: RwLock<CliHealth>,
    quota: RwLock<Option<QuotaSnapshot>>,
}

impl WorkbenchService {
    pub fn new(db: Database, runtime: tokio::runtime::Handle) -> Result<Arc<Self>> {
        let repo = WorkbenchRepo::new(db);
        let recovered = repo.recover_stale_running_sessions()?;
        if recovered > 0 {
            tracing::info!(recovered, "marked stale sessions from prior run as interrupted");
        }

        let projects = repo.list_projects()?;
        let mut sessions_map = HashMap::new();
        for rec in repo.list_sessions(None)? {
            let timeline = repo.load_timeline(&rec.id).unwrap_or_default();
            let id = rec.id.clone();
            let initial_config = SessionConfigState {
                model: rec.model_id.clone(),
                thought_level: rec.thought_level.clone(),
                mode: rec.mode_id.clone(),
                ..Default::default()
            };
            sessions_map.insert(
                id,
                SessionViewSnapshot {
                    record: rec,
                    config: initial_config,
                    commands: Vec::new(),
                    timeline,
                    pending_permissions: Vec::new(),
                    connected: false,
                },
            );
        }

        let cached_quota = repo.load_cached_quota();
        let (events_tx, _) = broadcast::channel(512);

        Ok(Arc::new(Self {
            repo,
            runtime,
            events_tx,
            projects: RwLock::new(projects),
            sessions: RwLock::new(sessions_map),
            live: RwLock::new(HashMap::new()),
            cli_health: RwLock::new(CliHealth::default()),
            quota: RwLock::new(cached_quota),
        }))
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.runtime
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WorkbenchEvent> {
        self.events_tx.subscribe()
    }

    pub fn cli_health(&self) -> CliHealth {
        self.cli_health.read().expect("cli_health lock").clone()
    }

    pub fn quota(&self) -> Option<QuotaSnapshot> {
        self.quota.read().expect("quota lock").clone()
    }

    pub fn load_ui_prefs(&self) -> UiPrefs {
        self.repo.load_ui_prefs()
    }

    pub fn save_ui_prefs(&self, prefs: &UiPrefs) {
        if let Err(err) = self.repo.save_ui_prefs(prefs) {
            tracing::warn!(%err, "failed to persist ui prefs");
        }
    }

    pub fn list_projects(&self) -> Vec<ProjectRecord> {
        self.projects.read().expect("projects lock").clone()
    }

    pub fn get_project(&self, project_id: &str) -> Option<ProjectRecord> {
        self.projects
            .read()
            .expect("projects lock")
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
    }

    pub fn ensure_default_project(&self, cwd: &str) -> Result<ProjectRecord> {
        if let Some(existing) = self
            .projects
            .read()
            .expect("projects lock")
            .iter()
            .find(|p| p.root_path == cwd)
            .cloned()
        {
            return Ok(existing);
        }
        let name = Path::new(cwd)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        self.add_project(name, cwd.to_string(), ExecutionEnv::Local)
    }

    pub fn add_project(
        &self,
        name: String,
        root_path: String,
        env: ExecutionEnv,
    ) -> Result<ProjectRecord> {
        let now = chrono::Utc::now().to_rfc3339();
        let project = ProjectRecord {
            id: uuid::Uuid::new_v4().to_string(),
            name,
            root_path,
            env,
            created_at: now.clone(),
            updated_at: now,
        };
        self.repo.upsert_project(&project)?;
        {
            let mut guard = self.projects.write().expect("projects lock");
            guard.insert(0, project.clone());
        }
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(project)
    }

    pub fn rename_project(&self, project_id: &str, new_name: String) -> Result<ProjectRecord> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            bail!("项目名称不能为空");
        }
        let now = chrono::Utc::now().to_rfc3339();
        let updated = {
            let mut guard = self.projects.write().expect("projects lock");
            let proj = guard
                .iter_mut()
                .find(|p| p.id == project_id)
                .ok_or_else(|| anyhow!("项目不存在"))?;
            proj.name = trimmed.to_string();
            proj.updated_at = now;
            proj.clone()
        };
        self.repo.upsert_project(&updated)?;
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        Ok(updated)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<()> {
        let session_ids: Vec<String> = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .filter(|s| s.record.project_id == project_id)
            .map(|s| s.record.id.clone())
            .collect();
        for sid in session_ids {
            let _ = self.disconnect_session(&sid);
            self.sessions.write().expect("sessions lock").remove(&sid);
        }
        self.repo.delete_project(project_id)?;
        self.projects
            .write()
            .expect("projects lock")
            .retain(|p| p.id != project_id);
        let _ = self.events_tx.send(WorkbenchEvent::ProjectsChanged);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    pub fn list_sessions(&self, project_id: Option<&str>) -> Vec<SessionRecord> {
        let mut list: Vec<SessionRecord> = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .filter(|s| project_id.is_none_or(|pid| s.record.project_id == pid))
            .map(|s| s.record.clone())
            .collect();
        list.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        list
    }

    pub fn rename_session(&self, session_id: &str, new_title: String) -> Result<SessionRecord> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            bail!("会话标题不能为空");
        }
        self.mutate_session(session_id, |s| {
            s.record.title = trimmed.to_string();
            s.record.title_locked = true;
        });
        self.persist_session(session_id);
        self.session_snapshot(session_id)
            .map(|s| s.record)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_pinned(&self, session_id: &str, pinned: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.pinned = pinned;
        });
        self.persist_session(session_id);
        self.session_snapshot(session_id)
            .map(|s| s.record)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_archived(&self, session_id: &str, archived: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.archived = archived;
            if archived {
                s.record.pinned = false;
            }
        });
        self.persist_session(session_id);
        self.session_snapshot(session_id)
            .map(|s| s.record)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn export_session_markdown(&self, session_id: &str) -> Result<PathBuf> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))?;
        let mut md = String::new();
        md.push_str(&format!("# {}\n\n", snap.record.title));
        md.push_str(&format!("- 目录: `{}`\n", snap.record.cwd));
        if let Some(br) = &snap.record.worktree_branch {
            md.push_str(&format!("- Worktree 分支: `{br}`\n"));
        }
        if let Some(model) = &snap.record.model_id {
            md.push_str(&format!("- 模型: `{model}`\n"));
        }
        md.push_str(&format!("- 导出时间: {}\n\n---\n\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S")));

        for item in &snap.timeline {
            match item {
                TimelineItem::UserMessage { text, image_paths, .. } => {
                    md.push_str("## User\n\n");
                    md.push_str(text);
                    md.push_str("\n\n");
                    for img in image_paths {
                        md.push_str(&format!("![attachment]({img})\n\n"));
                    }
                }
                TimelineItem::AssistantMessage { text, .. } => {
                    md.push_str("## Assistant\n\n");
                    md.push_str(text);
                    md.push_str("\n\n");
                }
                TimelineItem::Thought { text, .. } => {
                    md.push_str("<details>\n<summary>Thinking</summary>\n\n");
                    md.push_str(text);
                    md.push_str("\n\n</details>\n\n");
                }
                TimelineItem::ToolCall(tc) => {
                    let label = tc.title.as_deref().unwrap_or(&tc.name);
                    md.push_str(&format!("### Tool: `{label}` ({})\n\n", tc.status));
                    if let Some(diff) = &tc.diff_preview {
                        md.push_str("```diff\n");
                        md.push_str(diff);
                        md.push_str("\n```\n\n");
                    } else if let Some(out) = &tc.raw_output {
                        md.push_str("```text\n");
                        md.push_str(out);
                        md.push_str("\n```\n\n");
                    }
                }
                TimelineItem::Permission { request, resolved_option } => {
                    let status = resolved_option.as_deref().unwrap_or("pending");
                    md.push_str(&format!(
                        "> Permission `{}` -> `{status}`\n\n",
                        request.tool_call.name
                    ));
                }
                TimelineItem::SystemNotice { message, .. } => {
                    md.push_str(&format!("> {message}\n\n"));
                }
            }
        }

        let base = dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("aio-exports");
        std::fs::create_dir_all(&base)?;
        let slug: String = snap
            .record
            .title
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .take(36)
            .collect();
        let slug = if slug.trim_matches('_').is_empty() {
            "session".to_string()
        } else {
            slug
        };
        let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = base.join(format!("{slug}-{ts}.md"));
        std::fs::write(&path, md)?;
        Ok(path)
    }

    pub fn session_snapshot(&self, session_id: &str) -> Option<SessionViewSnapshot> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .cloned()
    }

    pub fn spawn_refresh_cli_health(self: &Arc<Self>, env: ExecutionEnv) {
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let health = probe_cli_health(&env).await;
            let bin_opt = health.binary_path.clone();
            {
                *this.cli_health.write().expect("cli_health lock") = health;
            }
            let _ = this.events_tx.send(WorkbenchEvent::CliHealthUpdated);

            if let Some(bin) = bin_opt {
                this.refresh_quota_inner(&env, &bin).await;
            }
        });
    }

    pub fn spawn_refresh_quota(self: &Arc<Self>, env: ExecutionEnv) {
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            let bin = match this.cli_health().binary_path {
                Some(b) => b,
                None => match env.resolve_binary("agy").await {
                    Ok(b) => b,
                    Err(_) => return,
                },
            };
            this.refresh_quota_inner(&env, &bin).await;
        });
    }

    async fn refresh_quota_inner(&self, env: &ExecutionEnv, agy_bin: &str) {
        match fetch_quota(env, agy_bin).await {
            Ok(snap) => {
                let _ = self.repo.save_cached_quota(&snap);
                *self.quota.write().expect("quota lock") = Some(snap);
                let _ = self.events_tx.send(WorkbenchEvent::QuotaUpdated);
            }
            Err(err) => {
                tracing::warn!(%err, "background agy quota fetch failed");
            }
        }
    }

    pub fn project_repo_kind(&self, project_id: &str) -> RepoKind {
        let Some(project) = self.get_project(project_id) else {
            return RepoKind::Plain;
        };
        worktree::detect_repo_kind(&project.env, &project.root_path)
    }

    pub async fn create_session(
        self: &Arc<Self>,
        project_id: &str,
        title: Option<String>,
        use_worktree: bool,
        branch_name: Option<String>,
        selected_repos: Vec<String>,
    ) -> Result<SessionRecord> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found: {project_id}"))?;

        let (cwd, worktree_branch) = if use_worktree {
            let short_id = &uuid::Uuid::new_v4().to_string()[..6];
            let branch = branch_name
                .filter(|b| !b.trim().is_empty())
                .unwrap_or_else(|| format!("aio/session-{short_id}"));
            let safe_branch = branch.replace('/', "-");
            let base = dirs::data_local_dir()
                .or_else(dirs::home_dir)
                .unwrap_or_else(|| std::path::PathBuf::from("/tmp"));
            let target_dir = base
                .join("all-in-one")
                .join("worktrees")
                .join(&project.name)
                .join(&safe_branch);
            let target_str = project.env.to_env_path(&target_dir);

            match worktree::detect_repo_kind(&project.env, &project.root_path) {
                RepoKind::SingleGit => {
                    let wt = worktree::create_worktree(
                        &project.env,
                        &project.root_path,
                        &branch,
                        &target_str,
                    )
                    .await?;
                    (wt.path, wt.branch)
                }
                RepoKind::MultiRepo(_) => {
                    let wt = worktree::create_multi_repo_worktree(
                        &project.env,
                        &project.root_path,
                        &selected_repos,
                        &branch,
                        &target_str,
                    )
                    .await?;
                    (wt.path, wt.branch)
                }
                RepoKind::Plain => {
                    bail!("项目目录不是 Git 仓库，也未发现子 Git 仓库，无法创建隔离 Worktree");
                }
            }
        } else {
            (project.root_path.clone(), None)
        };

        let custom_title = title.and_then(|t| {
            let trimmed = t.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let title_locked = custom_title.is_some();
        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project.id.clone(),
            native_session_id: None,
            title: custom_title.unwrap_or_else(|| "新会话".to_string()),
            cwd,
            worktree_branch,
            status: SessionStatus::Idle,
            model_id: None,
            thought_level: None,
            mode_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked,
            created_at: now.clone(),
            updated_at: now,
        };
        self.repo.upsert_session(&record)?;
        self.sessions.write().expect("sessions lock").insert(
            record.id.clone(),
            SessionViewSnapshot {
                record: record.clone(),
                config: SessionConfigState::default(),
                commands: Vec::new(),
                timeline: Vec::new(),
                pending_permissions: Vec::new(),
                connected: false,
            },
        );
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    pub async fn list_native_sessions(&self, project_id: &str) -> Result<Vec<NativeSessionSummary>> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        let agy_bin = self.resolve_agy_bin(&project.env).await?;
        let (client, _init, _rx) =
            AgyAcpClient::connect(&project.env, &agy_bin, &project.root_path).await?;
        let list = client.list_sessions(&project.root_path).await;
        client.shutdown().await;
        list
    }

    pub fn import_native_session(
        &self,
        project_id: &str,
        summary: NativeSessionSummary,
    ) -> Result<SessionRecord> {
        if let Some(existing) = self
            .sessions
            .read()
            .expect("sessions lock")
            .values()
            .find(|s| s.record.native_session_id.as_deref() == Some(&summary.session_id))
        {
            return Ok(existing.record.clone());
        }

        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project_id.to_string(),
            native_session_id: Some(summary.session_id),
            title: summary.title,
            cwd: summary.cwd,
            worktree_branch: None,
            status: SessionStatus::Idle,
            model_id: None,
            thought_level: None,
            mode_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: 0,
            total_output_tokens: 0,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked: false,
            created_at: now.clone(),
            updated_at: summary.updated_at.unwrap_or(now),
        };
        self.repo.upsert_session(&record)?;
        self.sessions.write().expect("sessions lock").insert(
            record.id.clone(),
            SessionViewSnapshot {
                record: record.clone(),
                config: SessionConfigState::default(),
                commands: Vec::new(),
                timeline: Vec::new(),
                pending_permissions: Vec::new(),
                connected: false,
            },
        );
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    pub async fn ensure_connected(self: &Arc<Self>, session_id: &str) -> Result<()> {
        if self.live.read().expect("live lock").contains_key(session_id) {
            return Ok(());
        }

        let (project, cwd, existing_native_id, saved_model, saved_thought, saved_mode) = {
            let snap = self
                .session_snapshot(session_id)
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            let project = self
                .get_project(&snap.record.project_id)
                .ok_or_else(|| anyhow!("project not found"))?;
            (
                project,
                snap.record.cwd,
                snap.record.native_session_id,
                snap.record.model_id,
                snap.record.thought_level,
                snap.record.mode_id,
            )
        };

        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Connecting;
            s.record.last_error = None;
        });

        let agy_bin = match self.resolve_agy_bin(&project.env).await {
            Ok(b) => b,
            Err(err) => {
                self.record_session_error(session_id, err.to_string());
                return Err(err);
            }
        };

        let (client, init, mut event_rx) =
            match AgyAcpClient::connect(&project.env, &agy_bin, &cwd).await {
                Ok(v) => v,
                Err(err) => {
                    self.record_session_error(session_id, format!("连接 agy acp 失败: {err}"));
                    return Err(err);
                }
            };

        // Enrich CLI health with server info & auth methods.
        {
            let mut health = self.cli_health.write().expect("cli_health lock");
            health.installed = true;
            health.binary_path = Some(agy_bin);
            health.version = Some(init.server_version.clone());
            health.auth_methods = init.auth_methods.clone();
        }
        let _ = self.events_tx.send(WorkbenchEvent::CliHealthUpdated);

        // Start event pump BEFORE calling new_session / load_session so replayed history
        // and initial notifications (`available_commands_update`, `usage_update`) are captured.
        let is_reloading = existing_native_id.is_some();
        if is_reloading {
            self.mutate_session(session_id, |s| {
                s.timeline.clear();
            });
        }

        let this_pump = Arc::clone(self);
        let sid_pump = session_id.to_string();
        self.runtime.spawn(async move {
            while let Some(ev) = event_rx.recv().await {
                let mut should_persist = false;
                let mut tier_update: Option<String> = None;
                let mut exited = false;

                if let aio_agent_agy::AgentEvent::SessionInitialized { tier_name, .. } = &ev {
                    tier_update = tier_name.clone();
                    should_persist = true;
                }
                if matches!(
                    ev,
                    aio_agent_agy::AgentEvent::TitleUpdated { .. }
                        | aio_agent_agy::AgentEvent::ConfigUpdated { .. }
                        | aio_agent_agy::AgentEvent::UsageUpdated { .. }
                        | aio_agent_agy::AgentEvent::TurnFinished { .. }
                        | aio_agent_agy::AgentEvent::ToolCall { .. }
                        | aio_agent_agy::AgentEvent::PermissionRequested { .. }
                        | aio_agent_agy::AgentEvent::PermissionResolved { .. }
                        | aio_agent_agy::AgentEvent::ProcessExited { .. }
                        | aio_agent_agy::AgentEvent::Error { .. }
                ) {
                    should_persist = true;
                }
                if matches!(ev, aio_agent_agy::AgentEvent::ProcessExited { .. }) {
                    exited = true;
                }

                this_pump.mutate_session(&sid_pump, |snap| {
                    apply_agent_event(snap, &ev);
                });

                if let Some(tier) = tier_update {
                    this_pump.cli_health.write().expect("cli_health lock").tier_name = Some(tier);
                    let _ = this_pump.events_tx.send(WorkbenchEvent::CliHealthUpdated);
                }

                if exited {
                    this_pump.live.write().expect("live lock").remove(&sid_pump);
                }

                if should_persist {
                    this_pump.persist_session(&sid_pump);
                }
            }
        });

        let start_res = match existing_native_id {
            Some(native_id) => client.load_session(&native_id, &cwd).await,
            None => client.new_session(&cwd).await,
        };

        match start_res {
            Ok(started) => {
                // Re-apply persisted session preferences (mode / model / thought_level) onto the
                // freshly spawned ACP process so restarts never silently revert user choices.
                let replay_pairs: [(&str, Option<String>, Option<&str>); 3] = [
                    ("mode", saved_mode, started.config.mode.as_deref()),
                    ("model", saved_model, started.config.model.as_deref()),
                    (
                        "thought_level",
                        saved_thought,
                        started.config.thought_level.as_deref(),
                    ),
                ];
                for (cfg_id, wanted, current_on_server) in replay_pairs {
                    if let Some(val) = wanted
                        && current_on_server != Some(val.as_str())
                        && let Err(err) = client
                            .set_config_option(&started.session_id, cfg_id, &val)
                            .await
                    {
                        tracing::warn!(%err, cfg_id, %val, "failed to restore saved config option");
                        let fallback = current_on_server.map(ToString::to_string);
                        self.mutate_session(session_id, |s| match cfg_id {
                            "mode" => {
                                s.record.mode_id = fallback.clone();
                                s.config.mode = fallback;
                            }
                            "model" => {
                                s.record.model_id = fallback.clone();
                                s.config.model = fallback;
                            }
                            "thought_level" => {
                                s.record.thought_level = fallback.clone();
                                s.config.thought_level = fallback;
                            }
                            _ => {}
                        });
                    }
                }

                self.live.write().expect("live lock").insert(
                    session_id.to_string(),
                    LiveSession {
                        client,
                        native_session_id: started.session_id,
                    },
                );
                self.persist_session(session_id);
                Ok(())
            }
            Err(err) => {
                client.shutdown().await;
                self.record_session_error(session_id, format!("初始化会话失败: {err}"));
                Err(err)
            }
        }
    }

    pub fn spawn_send_prompt(
        self: &Arc<Self>,
        session_id: String,
        text: String,
        image_paths: Vec<String>,
    ) {
        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(err) = this.send_prompt_inner(&session_id, text, image_paths).await {
                this.record_session_error(&session_id, err.to_string());
            }
        });
    }

    async fn send_prompt_inner(
        self: &Arc<Self>,
        session_id: &str,
        text: String,
        image_paths: Vec<String>,
    ) -> Result<()> {
        self.ensure_connected(session_id).await?;

        let project = {
            let snap = self
                .session_snapshot(session_id)
                .ok_or_else(|| anyhow!("session not found"))?;
            self.get_project(&snap.record.project_id)
                .ok_or_else(|| anyhow!("project not found"))?
        };

        let mut images = Vec::new();
        for p in &image_paths {
            let bytes = project.env.read_file_bytes(p, 15 * 1024 * 1024).await?;
            let mime = guess_image_mime(p).to_string();
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            images.push(ImageAttachment {
                mime_type: mime,
                base64_data: b64,
                display_path: Some(p.clone()),
            });
        }

        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Running;
            s.record.last_error = None;
            s.timeline.push(TimelineItem::UserMessage {
                id: uuid::Uuid::new_v4().to_string(),
                text: text.clone(),
                image_paths: image_paths.clone(),
            });
        });
        self.persist_session(session_id);

        let (client, native_id) = {
            let guard = self.live.read().expect("live lock");
            let live = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session disconnected"))?;
            (Arc::clone(&live.client), live.native_session_id.clone())
        };

        client
            .prompt(&native_id, PromptInput { text, images })
            .await?;
        self.persist_session(session_id);
        Ok(())
    }

    pub fn cancel_turn(&self, session_id: &str) -> Result<()> {
        let guard = self.live.read().expect("live lock");
        let Some(live) = guard.get(session_id) else {
            return Ok(());
        };
        live.client.cancel(&live.native_session_id)
    }

    pub fn respond_permission(
        &self,
        session_id: &str,
        request_id: RpcId,
        option_id: &str,
    ) -> Result<()> {
        let guard = self.live.read().expect("live lock");
        let live = guard
            .get(session_id)
            .ok_or_else(|| anyhow!("session is not connected"))?;
        live.client.respond_permission(request_id, option_id)
    }

    pub fn spawn_set_config_option(
        self: &Arc<Self>,
        session_id: String,
        config_id: String,
        value: String,
    ) {
        // Optimistically update and persist immediately so closing/restarting the app right
        // after switching mode/model/thought_level never loses the selection.
        self.mutate_session(&session_id, |s| match config_id.as_str() {
            "model" => {
                s.record.model_id = Some(value.clone());
                s.config.model = Some(value.clone());
            }
            "thought_level" => {
                s.record.thought_level = Some(value.clone());
                s.config.thought_level = Some(value.clone());
            }
            "mode" => {
                s.record.mode_id = Some(value.clone());
                s.config.mode = Some(value.clone());
            }
            _ => {}
        });
        self.persist_session(&session_id);

        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(err) = this.ensure_connected(&session_id).await {
                this.record_session_error(&session_id, err.to_string());
                return;
            }
            let pair = {
                let guard = this.live.read().expect("live lock");
                guard
                    .get(&session_id)
                    .map(|l| (Arc::clone(&l.client), l.native_session_id.clone()))
            };
            if let Some((client, native_id)) = pair
                && let Err(err) = client
                    .set_config_option(&native_id, &config_id, &value)
                    .await
            {
                this.record_session_error(&session_id, format!("切换配置失败: {err}"));
            }
        });
    }

    pub async fn changed_files(&self, session_id: &str) -> Result<Vec<ChangedFile>> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::changed_files(&project.env, &snap.record.cwd).await
    }

    pub async fn load_preview(&self, session_id: &str, raw_path: &str) -> PreviewContent {
        let Some(snap) = self.session_snapshot(session_id) else {
            return PreviewContent::Error {
                path: raw_path.to_string(),
                message: "会话不存在".to_string(),
            };
        };
        let Some(project) = self.get_project(&snap.record.project_id) else {
            return PreviewContent::Error {
                path: raw_path.to_string(),
                message: "项目不存在".to_string(),
            };
        };

        let resolved = if raw_path.starts_with('/') {
            raw_path.to_string()
        } else {
            format!("{}/{}", snap.record.cwd.trim_end_matches('/'), raw_path)
        };

        if is_image_path(&resolved) {
            let host_path = project.env.to_host_path(&resolved);
            if tokio::fs::metadata(&host_path).await.is_ok() {
                return PreviewContent::Image {
                    path: resolved,
                    host_path,
                };
            }
        }

        match project.env.read_file_bytes(&resolved, 2 * 1024 * 1024).await {
            Ok(bytes) => PreviewContent::Text {
                path: resolved,
                content: String::from_utf8_lossy(&bytes).into_owned(),
                is_diff: false,
            },
            Err(err) => PreviewContent::Error {
                path: resolved,
                message: err.to_string(),
            },
        }
    }

    pub async fn load_file_diff(&self, session_id: &str, rel_path: &str) -> PreviewContent {
        let Some(snap) = self.session_snapshot(session_id) else {
            return PreviewContent::Error {
                path: rel_path.to_string(),
                message: "会话不存在".to_string(),
            };
        };
        let Some(project) = self.get_project(&snap.record.project_id) else {
            return PreviewContent::Error {
                path: rel_path.to_string(),
                message: "项目不存在".to_string(),
            };
        };
        match worktree::file_diff(&project.env, &snap.record.cwd, rel_path).await {
            Ok(diff) if !diff.trim().is_empty() => PreviewContent::Text {
                path: rel_path.to_string(),
                content: diff,
                is_diff: true,
            },
            Ok(_) => self.load_preview(session_id, rel_path).await,
            Err(err) => PreviewContent::Error {
                path: rel_path.to_string(),
                message: err.to_string(),
            },
        }
    }

    pub fn disconnect_session(&self, session_id: &str) -> Result<()> {
        let live = self.live.write().expect("live lock").remove(session_id);
        if let Some(live) = live {
            self.runtime.spawn(async move {
                live.client.shutdown().await;
            });
        }
        self.mutate_session(session_id, |s| {
            s.connected = false;
            if matches!(
                s.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            ) {
                s.record.status = SessionStatus::Interrupted;
            }
        });
        self.persist_session(session_id);
        Ok(())
    }

    pub async fn remove_session(&self, session_id: &str, delete_worktree: bool) -> Result<()> {
        let snap = self.session_snapshot(session_id);
        let _ = self.disconnect_session(session_id);
        if delete_worktree
            && let Some(snap) = &snap
            && snap.record.worktree_branch.is_some()
            && let Some(project) = self.get_project(&snap.record.project_id)
        {
            let _ = worktree::remove_worktree_auto(
                &project.env,
                &project.root_path,
                &snap.record.cwd,
                true,
            )
            .await;
        }
        self.repo.delete_session(session_id)?;
        self.sessions
            .write()
            .expect("sessions lock")
            .remove(session_id);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    pub fn shutdown_all(&self) {
        let all: Vec<LiveSession> = self
            .live
            .write()
            .expect("live lock")
            .drain()
            .map(|(_, v)| v)
            .collect();
        if all.is_empty() {
            return;
        }
        self.runtime.block_on(async {
            for live in all {
                live.client.shutdown().await;
            }
        });
    }

    async fn resolve_agy_bin(&self, env: &ExecutionEnv) -> Result<String> {
        if let Some(cached) = self.cli_health().binary_path {
            return Ok(cached);
        }
        env.resolve_binary("agy")
            .await
            .context("未在目标环境中找到 agy CLI，请先安装并登录 agy")
    }

    fn mutate_session(&self, session_id: &str, f: impl FnOnce(&mut SessionViewSnapshot)) {
        let mut updated = false;
        {
            let mut guard = self.sessions.write().expect("sessions lock");
            if let Some(snap) = guard.get_mut(session_id) {
                f(snap);
                snap.record.updated_at = chrono::Utc::now().to_rfc3339();
                updated = true;
            }
        }
        if updated {
            let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
                session_id: session_id.to_string(),
            });
            let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        }
    }

    fn record_session_error(&self, session_id: &str, msg: String) {
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Error;
            s.record.last_error = Some(msg.clone());
            s.timeline.push(TimelineItem::SystemNotice {
                level: NoticeLevel::Error,
                message: msg,
            });
        });
        self.persist_session(session_id);
    }

    fn persist_session(&self, session_id: &str) {
        if let Some(snap) = self.session_snapshot(session_id) {
            if let Err(err) = self.repo.upsert_session(&snap.record) {
                tracing::warn!(%err, session_id, "failed to persist session record");
            }
            if let Err(err) = self.repo.replace_timeline(session_id, &snap.timeline) {
                tracing::warn!(%err, session_id, "failed to persist session timeline");
            }
        }
    }
}

pub fn is_image_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
}

fn guess_image_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else {
        "image/png"
    }
}

/// Read-only discovery of native MCP server entries (global + project) without exposing env secrets.
pub fn discover_native_mcp_servers(project_root: Option<&str>) -> Vec<McpServerSummary> {
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push((home.join(".gemini/config/mcp_config.json"), "全局 MCP"));
        candidates.push((home.join(".gemini/antigravity-cli/settings.json"), "Agy 设置"));
    }
    if let Some(root) = project_root {
        let p = Path::new(root);
        candidates.push((p.join(".mcp.json"), "项目 .mcp.json"));
        candidates.push((p.join(".gemini/mcp_config.json"), "项目 MCP"));
    }

    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (path, source) in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(servers) = json.get("mcpServers").and_then(|v| v.as_object()) else {
            continue;
        };
        for (name, cfg) in servers {
            if !seen.insert(name.clone()) {
                continue;
            }
            let (transport, target) = if let Some(url) = cfg
                .get("url")
                .or_else(|| cfg.get("serverUrl"))
                .and_then(|v| v.as_str())
            {
                let kind = cfg
                    .get("type")
                    .or_else(|| cfg.get("transport"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("http")
                    .to_string();
                (kind, url.to_string())
            } else if let Some(cmd) = cfg.get("command").and_then(|v| v.as_str()) {
                let args: Vec<&str> = cfg
                    .get("args")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|x| x.as_str()).collect())
                    .unwrap_or_default();
                let summary = if args.is_empty() {
                    cmd.to_string()
                } else {
                    format!("{cmd} {}", args.join(" "))
                };
                ("stdio".to_string(), summary)
            } else {
                ("unknown".to_string(), "--".to_string())
            };
            out.push(McpServerSummary {
                name: name.clone(),
                transport,
                target,
                source: source.to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Fast bounded file walk for `@` file path autocomplete (skips VCS & build output folders).
pub fn list_workspace_files(root_dir: &str, max_files: usize) -> Vec<String> {
    let root = Path::new(root_dir);
    if !root.is_dir() {
        return Vec::new();
    }
    const SKIP_DIRS: &[&str] = &[
        ".git",
        "target",
        "node_modules",
        "dist",
        "build",
        ".next",
        ".venv",
        "__pycache__",
        ".idea",
        ".cache",
        "vendor",
    ];
    let mut stack = vec![root.to_path_buf()];
    let mut out = Vec::new();
    while let Some(dir) = stack.pop() {
        if out.len() >= max_files {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut child_dirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if !SKIP_DIRS.contains(&name) {
                    child_dirs.push(path);
                }
            } else if path.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= max_files {
                    break;
                }
            }
        }
        for d in child_dirs.into_iter().rev() {
            stack.push(d);
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_agent_agy::{AgentEvent, ContextUsage, TurnUsage};

    #[tokio::test]
    async fn recovers_stale_running_sessions_and_persists_timeline() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, Some("测试会话".into()), false, None, Vec::new())
            .await
            .expect("create session");

        svc.mutate_session(&session.id, |snap| {
            snap.record.status = SessionStatus::Running;
            apply_agent_event(
                snap,
                &AgentEvent::MessageDelta {
                    text: "hello ".into(),
                    message_id: Some("m1".into()),
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::MessageDelta {
                    text: "world".into(),
                    message_id: Some("m1".into()),
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::UsageUpdated {
                    context: ContextUsage {
                        used: 5000,
                        size: 1_048_576,
                    },
                    turn_usage: None,
                },
            );
        });
        svc.persist_session(&session.id);

        // Simulate restart against the same DB
        let restarted =
            WorkbenchService::new(db, tokio::runtime::Handle::current()).expect("restarted");
        let snap = restarted
            .session_snapshot(&session.id)
            .expect("restored session");
        assert_eq!(snap.record.status, SessionStatus::Interrupted);
        assert_eq!(snap.record.context_used, 5000);
        assert_eq!(snap.timeline.len(), 1);
        match &snap.timeline[0] {
            TimelineItem::AssistantMessage { text, .. } => assert_eq!(text, "hello world"),
            other => panic!("unexpected timeline item: {other:?}"),
        }
    }

    #[tokio::test]
    async fn flags_empty_reply_and_unexpected_exit_cleanly() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, None, false, None, Vec::new())
            .await
            .expect("create");

        svc.mutate_session(&session.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::TurnFinished {
                    stop_reason: "end_turn".into(),
                    usage: Some(TurnUsage {
                        input_tokens: 100,
                        output_tokens: 0,
                        cached_read_tokens: 0,
                        cached_write_tokens: 0,
                        thought_tokens: 0,
                        total_tokens: 100,
                    }),
                    empty_reply: true,
                },
            );
        });
        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.record.status, SessionStatus::Interrupted);
        assert_eq!(snap.record.total_input_tokens, 100);
        assert!(matches!(
            snap.timeline.last(),
            Some(TimelineItem::SystemNotice {
                level: NoticeLevel::Warning,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn renames_pins_archives_exports_and_lists_workspace_files() {
        let root = std::env::temp_dir().join(format!("aio-wb-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).expect("src dir");
        std::fs::create_dir_all(root.join("target")).expect("target dir");
        std::fs::write(root.join("src/main.rs"), "fn main() {}").expect("main.rs");
        std::fs::write(root.join("target/ignored.o"), "bin").expect("ignored");

        let files = list_workspace_files(&root.to_string_lossy(), 100);
        assert_eq!(files, vec!["src/main.rs".to_string()]);

        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current()).expect("svc");
        let proj = svc
            .add_project(
                "orig".into(),
                root.to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .expect("add project");
        let renamed_proj = svc
            .rename_project(&proj.id, "renamed-proj".into())
            .expect("rename project");
        assert_eq!(renamed_proj.name, "renamed-proj");

        let s1 = svc
            .create_session(&proj.id, Some("first".into()), false, None, vec![])
            .await
            .expect("s1");
        let s2 = svc
            .create_session(&proj.id, Some("second".into()), false, None, vec![])
            .await
            .expect("s2");

        svc.rename_session(&s1.id, "first-renamed".into())
            .expect("rename session");
        svc.set_session_pinned(&s1.id, true).expect("pin s1");
        let ordered = svc.list_sessions(Some(&proj.id));
        assert_eq!(ordered[0].id, s1.id);
        assert!(ordered[0].pinned);
        assert_eq!(ordered[0].title, "first-renamed");

        svc.set_session_archived(&s2.id, true).expect("archive s2");
        assert!(svc.session_snapshot(&s2.id).unwrap().record.archived);

        let exported = svc
            .export_session_markdown(&s1.id)
            .expect("export markdown");
        let content = std::fs::read_to_string(&exported).expect("read exported md");
        assert!(content.contains("# first-renamed"));
        let _ = std::fs::remove_file(exported);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn preserves_custom_title_and_saved_config_across_session_reinit() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current()).expect("svc");
        let proj = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("proj");
        let auto_sess = svc
            .create_session(&proj.id, None, false, None, vec![])
            .await
            .expect("auto_sess");
        let custom_sess = svc
            .create_session(&proj.id, None, false, None, vec![])
            .await
            .expect("custom_sess");

        // User renames custom_sess and saves mode/model/thought preferences.
        svc.rename_session(&custom_sess.id, "我的自定义标题".into())
            .expect("rename");
        svc.mutate_session(&custom_sess.id, |s| {
            s.record.mode_id = Some("accept-edits".into());
            s.record.model_id = Some("gemini-4-carbon".into());
            s.record.thought_level = Some("xhigh".into());
        });
        svc.persist_session(&custom_sess.id);

        // Simulate app restart from SQLite + ACP replaying default SessionInitialized & TitleUpdated.
        let reloaded =
            WorkbenchService::new(db, tokio::runtime::Handle::current()).expect("reload");
        reloaded.mutate_session(&custom_sess.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::SessionInitialized {
                    session_id: "native-1".into(),
                    config: SessionConfigState {
                        model: Some("gemini-4-neon".into()),
                        thought_level: Some("high".into()),
                        mode: Some("default".into()),
                        ..Default::default()
                    },
                    tier_name: None,
                },
            );
            apply_agent_event(
                snap,
                &AgentEvent::TitleUpdated {
                    title: "服务器旧标题".into(),
                },
            );
        });
        let snap = reloaded.session_snapshot(&custom_sess.id).unwrap();
        assert_eq!(snap.record.title, "我的自定义标题");
        assert!(snap.record.title_locked);
        assert_eq!(snap.record.mode_id.as_deref(), Some("accept-edits"));
        assert_eq!(snap.record.model_id.as_deref(), Some("gemini-4-carbon"));
        assert_eq!(snap.record.thought_level.as_deref(), Some("xhigh"));
        assert_eq!(snap.config.mode.as_deref(), Some("accept-edits"));

        // Auto-titled session (title_locked == false) still accepts server title updates.
        reloaded.mutate_session(&auto_sess.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::TitleUpdated {
                    title: "自动生成标题".into(),
                },
            );
        });
        assert_eq!(
            reloaded.session_snapshot(&auto_sess.id).unwrap().record.title,
            "自动生成标题"
        );
    }
}
