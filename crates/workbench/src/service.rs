mod commands;
pub use commands::{CommandOutcome, SessionCommand};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use crate::agents::{AgentRegistry, Agents};
use aio_agent::{
    AgentClient, AgentEvent, AgentKind, ConfigKey, Connection, ImageAttachment,
    NativeSessionSummary, PromptInput, RpcId, SessionConfigState, Target,
};
use aio_platform::worktree::{self, ChangedFile, RepoKind};
use aio_platform::{Database, ExecutionEnv, OsSecretStore};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use tokio::sync::broadcast;

use crate::models::{
    NoticeLevel, PreviewContent, ProjectRecord, QueuedPrompt, SessionRecord, SessionStatus,
    SessionViewSnapshot, TimelineItem, UiPrefs, WorkbenchEvent, apply_agent_event,
};
use crate::repo::WorkbenchRepo;
use crate::vault::{VaultEntry, VaultEntryDraft, VaultEntryKind, VaultSecretPayload};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDelivery {
    /// Default Enter behavior: send immediately when idle, queue behind an active turn.
    QueueIfBusy,
    /// `Alt+M` live steer / interject: inject directly into a running turn when supported.
    SteerImmediate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDispatchOutcome {
    /// Dispatched immediately to an idle session.
    Sent,
    /// Injected immediately into an in-flight turn (live steering).
    Steered,
    /// Appended to the session's waiting queue behind the active turn.
    Queued,
    /// Agent does not support concurrent steering; placed at the front of the queue.
    PrioritizedInQueue,
}

/// Summary of an active Git Worktree already present in a project, reusable by additional sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingWorktreeInfo {
    pub cwd: String,
    pub branch: String,
    pub session_count: usize,
}

struct LiveSession {
    client: Arc<dyn AgentClient>,
    native_session_id: String,
}

/// Outcome returned by [`WorkbenchService::request_switch_session_agent`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchAgentOutcome {
    /// Switched immediately using local context handoff.
    Switched { inherited_turns: usize },
    /// Outgoing Agent is generating a structured handoff summary and will switch automatically
    /// when the turn finishes (or fall back to local handoff on failure/cancellation).
    SummarizingBeforeSwitch {
        from: AgentKind,
        to: AgentKind,
        unsynced_turns: usize,
    },
}

/// Core orchestrator for projects, agent sessions, worktrees, quota, and file/image preview.
/// Thread-safe and UI-agnostic so GPUI views stay purely reactive and non-blocking.
pub struct WorkbenchService {
    pub(crate) repo: WorkbenchRepo,
    pub(crate) runtime: tokio::runtime::Handle,
    pub(crate) events_tx: broadcast::Sender<WorkbenchEvent>,
    projects: RwLock<Vec<ProjectRecord>>,
    pub(crate) sessions: RwLock<HashMap<String, SessionViewSnapshot>>,
    agent_threads: RwLock<HashMap<String, HashMap<AgentKind, crate::AgentThreadState>>>,
    session_ref_summaries: RwLock<HashMap<String, crate::CachedSessionSummary>>,
    live: RwLock<HashMap<String, LiveSession>>,
    pub(crate) agents: Agents,
    vault_entries: RwLock<Vec<VaultEntry>>,
    vault_secrets: OsSecretStore,
    hosts_cache: RwLock<Option<Vec<aio_platform::ssh::Host>>>,
    persisted_timeline_revisions: std::sync::Mutex<HashMap<String, u64>>,
    pending_timeline_persists: std::sync::Mutex<HashSet<String>>,
    connecting: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    in_flight_turns: std::sync::Mutex<HashMap<String, usize>>,
    pending_handoff_switches: std::sync::Mutex<HashMap<String, AgentKind>>,
}

impl WorkbenchService {
    pub fn new(
        db: Database,
        runtime: tokio::runtime::Handle,
        registry: AgentRegistry,
    ) -> Result<Arc<Self>> {
        let vault_secrets = if db.path() == Path::new(":memory:") {
            OsSecretStore::in_memory()
        } else {
            let dir = db
                .path()
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(aio_platform::profile::app_data_dir);
            OsSecretStore::new("vault", &dir)
        };
        let repo = WorkbenchRepo::new(db);
        let recovered = repo.recover_stale_running_sessions()?;
        if recovered > 0 {
            tracing::info!(
                recovered,
                "marked stale sessions from prior run as interrupted"
            );
        }

        let projects = repo.list_projects()?;
        let vault_entries = repo.load_vault_entries().unwrap_or_default();
        let mut agent_threads = repo.load_session_agent_threads().unwrap_or_default();
        let session_ref_summaries = repo.load_session_ref_summaries().unwrap_or_default();
        let mut sessions_map = HashMap::new();
        for rec in repo.list_sessions(None)? {
            let timeline = repo.load_timeline(&rec.id).unwrap_or_default();
            let id = rec.id.clone();
            let entry = agent_threads.entry(id.clone()).or_default();
            entry
                .entry(rec.agent_kind)
                .or_insert_with(|| crate::AgentThreadState {
                    native_session_id: rec.native_session_id.clone(),
                    synced_timeline_len: timeline.len(),
                });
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
                    timeline: Arc::new(timeline),
                    timeline_revision: 0,
                    pending_permissions: Vec::new(),
                    queued_prompts: Vec::new(),
                    connected: false,
                },
            );
        }

        let agents = Agents::new(registry, repo.load_agent_settings()?)?;
        let (events_tx, _) = broadcast::channel(512);
        let initial_revisions: HashMap<String, u64> =
            sessions_map.keys().map(|id| (id.clone(), 0)).collect();

        Ok(Arc::new(Self {
            repo,
            runtime,
            events_tx,
            projects: RwLock::new(projects),
            sessions: RwLock::new(sessions_map),
            agent_threads: RwLock::new(agent_threads),
            session_ref_summaries: RwLock::new(session_ref_summaries),
            live: RwLock::new(HashMap::new()),
            agents,
            vault_entries: RwLock::new(vault_entries),
            vault_secrets,
            hosts_cache: RwLock::new(None),
            persisted_timeline_revisions: std::sync::Mutex::new(initial_revisions),
            pending_timeline_persists: Default::default(),
            connecting: Default::default(),
            in_flight_turns: Default::default(),
            pending_handoff_switches: Default::default(),
        }))
    }

    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.runtime
    }

    pub fn database(&self) -> &Database {
        self.repo.database()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<WorkbenchEvent> {
        self.events_tx.subscribe()
    }

    pub fn load_ui_prefs(&self) -> UiPrefs {
        self.repo.load_ui_prefs()
    }

    pub fn save_ui_prefs(&self, prefs: &UiPrefs) {
        if let Err(err) = self.repo.save_ui_prefs(prefs) {
            tracing::warn!(%err, "failed to persist ui prefs");
        }
    }

    /// Persists UI preferences off the UI thread so resizing or session switching never blocks GPUI.
    pub fn spawn_save_ui_prefs(self: &Arc<Self>, prefs: UiPrefs) {
        let this = Arc::clone(self);
        self.runtime.spawn_blocking(move || {
            this.save_ui_prefs(&prefs);
        });
    }

    pub fn load_hosts(&self) -> Result<Vec<aio_platform::ssh::Host>> {
        if let Some(cached) = self.hosts_cache.read().expect("hosts_cache lock").as_ref() {
            return Ok(cached.clone());
        }
        let hosts = self.repo.load_hosts()?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.clone());
        Ok(hosts)
    }

    pub fn save_hosts(&self, hosts: &[aio_platform::ssh::Host]) -> Result<()> {
        self.repo.save_hosts(hosts)?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.to_vec());
        Ok(())
    }

    pub fn load_host_library(&self) -> Result<(Vec<aio_platform::ssh::Host>, BTreeSet<String>)> {
        let (hosts, groups) = self.repo.load_host_library()?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.clone());
        Ok((hosts, groups))
    }

    pub fn save_host_library(
        &self,
        hosts: &[aio_platform::ssh::Host],
        groups: &BTreeSet<String>,
    ) -> Result<()> {
        self.repo.save_host_library(hosts, groups)?;
        *self.hosts_cache.write().expect("hosts_cache lock") = Some(hosts.to_vec());
        Ok(())
    }

    pub fn list_vault_entries(&self) -> Vec<VaultEntry> {
        let mut items = self
            .vault_entries
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();
        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.use_count.cmp(&a.use_count))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    pub fn get_vault_entry(&self, id: &str) -> Option<VaultEntry> {
        self.vault_entries
            .read()
            .ok()?
            .iter()
            .find(|e| e.id == id)
            .cloned()
    }

    pub fn load_vault_secret(&self, entry_id: &str) -> Result<Option<VaultSecretPayload>> {
        let Some(raw) = self.vault_secrets.load(entry_id)? else {
            return Ok(None);
        };
        let payload: VaultSecretPayload =
            serde_json::from_str(raw.as_str()).context("解析加密凭证内容失败")?;
        Ok(Some(payload))
    }

    pub fn upsert_vault_entry(&self, draft: VaultEntryDraft) -> Result<VaultEntry> {
        let title = draft.title.trim().to_owned();
        ensure!(!title.is_empty(), "标题不能为空");
        let now = chrono::Utc::now().to_rfc3339();
        let entry_id = draft
            .id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

        let existing = self.get_vault_entry(&entry_id);
        let (has_secret, extra_secret_labels) = if draft.kind != VaultEntryKind::Secret {
            let _ = self.vault_secrets.forget(&entry_id);
            (false, Vec::new())
        } else if let Some(payload) = draft.secret_update {
            if payload.is_empty() {
                self.vault_secrets.forget(&entry_id)?;
                (false, Vec::new())
            } else {
                let json = serde_json::to_string(&payload)?;
                self.vault_secrets.save(&entry_id, &json)?;
                let labels = payload
                    .extras
                    .iter()
                    .filter(|f| !f.label.trim().is_empty() && !f.value.is_empty())
                    .map(|f| f.label.trim().to_owned())
                    .collect();
                (!payload.primary.is_empty(), labels)
            }
        } else if let Some(prev) = &existing {
            (prev.has_secret, prev.extra_secret_labels.clone())
        } else {
            (false, Vec::new())
        };

        let record = VaultEntry {
            id: entry_id.clone(),
            kind: draft.kind,
            title,
            env: draft.env,
            tags: draft.tags,
            pinned: draft.pinned,
            username: draft.username.trim().to_owned(),
            target: draft.target.trim().to_owned(),
            content: draft.content,
            notes: draft.notes,
            has_secret,
            extra_secret_labels,
            terminal_binding: if draft.kind == VaultEntryKind::Secret {
                draft.terminal_binding
            } else {
                None
            },
            use_count: existing.as_ref().map_or(0, |e| e.use_count),
            last_used_at: existing.as_ref().and_then(|e| e.last_used_at.clone()),
            created_at: existing
                .as_ref()
                .map_or_else(|| now.clone(), |e| e.created_at.clone()),
            updated_at: now,
        };

        {
            let mut guard = self
                .vault_entries
                .write()
                .map_err(|_| anyhow!("vault lock poisoned"))?;
            if let Some(slot) = guard.iter_mut().find(|e| e.id == entry_id) {
                *slot = record.clone();
            } else {
                guard.push(record.clone());
            }
            self.repo.save_vault_entries(&guard)?;
        }
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(record)
    }

    pub fn delete_vault_entry(&self, entry_id: &str) -> Result<()> {
        self.vault_secrets.forget(entry_id)?;
        {
            let mut guard = self
                .vault_entries
                .write()
                .map_err(|_| anyhow!("vault lock poisoned"))?;
            guard.retain(|e| e.id != entry_id);
            self.repo.save_vault_entries(&guard)?;
        }
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(())
    }

    pub fn toggle_vault_pin(&self, entry_id: &str) -> Result<bool> {
        let pinned = {
            let mut guard = self
                .vault_entries
                .write()
                .map_err(|_| anyhow!("vault lock poisoned"))?;
            let Some(entry) = guard.iter_mut().find(|e| e.id == entry_id) else {
                bail!("知识库条目不存在");
            };
            entry.pinned = !entry.pinned;
            entry.updated_at = chrono::Utc::now().to_rfc3339();
            let pinned = entry.pinned;
            self.repo.save_vault_entries(&guard)?;
            pinned
        };
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(pinned)
    }

    pub fn record_vault_use(&self, entry_id: &str) {
        let Ok(mut guard) = self.vault_entries.write() else {
            return;
        };
        if let Some(entry) = guard.iter_mut().find(|e| e.id == entry_id) {
            entry.use_count = entry.use_count.saturating_add(1);
            entry.last_used_at = Some(chrono::Utc::now().to_rfc3339());
            let _ = self.repo.save_vault_entries(&guard);
            drop(guard);
            let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        }
    }

    /// Resolves the active local LLM Wiki directory (user-configured path or profile-isolated default).
    pub fn wiki_root(&self) -> PathBuf {
        let prefs = self.load_ui_prefs();
        if let Some(custom) = prefs.wiki_root.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(custom);
        }
        aio_platform::profile::app_data_dir().join("knowledge")
    }

    /// Updates the custom LLM Wiki root path (or resets to default when `None` / empty).
    pub fn set_wiki_root(&self, path: Option<String>) -> Result<PathBuf> {
        let mut prefs = self.load_ui_prefs();
        let cleaned = path
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let resolved = cleaned
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| aio_platform::profile::app_data_dir().join("knowledge"));
        crate::wiki::ensure_wiki_layout(&resolved)?;
        prefs.wiki_root = cleaned;
        self.save_ui_prefs(&prefs);
        let _ = self.ensure_wiki_project();
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(resolved)
    }

    /// Resolves the preferred execution environment for the built-in Knowledge Base workspace:
    /// prefers `Local` when an enabled agent has a local CLI configured or no WSL CLI is set,
    /// otherwise selects a configured WSL distro so the Agent CLI can directly access `wiki_root`.
    fn preferred_wiki_env(&self) -> ExecutionEnv {
        let settings = self.agent_settings();
        let primary = if settings.agents.get(&settings.default).is_some_and(|c| c.enabled) {
            Some(settings.default)
        } else {
            settings.enabled().next()
        };
        if let Some(kind) = primary
            && let Some(cfg) = settings.agents.get(&kind)
        {
            if cfg.local_path.is_some() {
                return ExecutionEnv::Local;
            }
            if let Some(distro) = cfg.wsl_paths.keys().next() {
                return ExecutionEnv::Wsl {
                    distro: distro.clone(),
                };
            }
        }
        for project in self.list_projects() {
            if matches!(project.env, ExecutionEnv::Wsl { .. }) {
                return project.env;
            }
        }
        ExecutionEnv::Local
    }

    /// Ensures the reserved internal Knowledge Base project (`WIKI_PROJECT_ID`) exists and points
    /// at the current `wiki_root` directory. Hidden from `list_projects()` so it never clutters
    /// regular coding projects while enabling 100% reuse of the main Agent session engine.
    pub fn ensure_wiki_project(&self) -> Result<ProjectRecord> {
        let real_root = self.wiki_root();
        crate::wiki::ensure_wiki_layout(&real_root)?;
        let env = self.preferred_wiki_env();
        let root_path = env.to_env_path(&real_root);
        let now = chrono::Utc::now().to_rfc3339();

        let record = {
            let mut guard = self.projects.write().expect("projects lock");
            if let Some(existing) = guard
                .iter_mut()
                .find(|p| p.id == crate::wiki::WIKI_PROJECT_ID)
            {
                if existing.root_path == root_path && existing.env == env {
                    return Ok(existing.clone());
                }
                existing.root_path = root_path;
                existing.env = env;
                existing.updated_at = now;
                existing.clone()
            } else {
                let created = ProjectRecord {
                    id: crate::wiki::WIKI_PROJECT_ID.to_owned(),
                    name: "AI 知识库".to_owned(),
                    root_path,
                    env,
                    created_at: now.clone(),
                    updated_at: now,
                };
                guard.push(created.clone());
                created
            }
        };
        self.repo.upsert_project(&record)?;
        Ok(record)
    }

    /// Creates a new Agent session pinned to the hidden Knowledge Base workspace (`WIKI_PROJECT_ID`).
    /// Synchronous because Knowledge Base sessions always operate directly on `wiki_root` without Git worktrees.
    pub fn create_wiki_session(
        self: &Arc<Self>,
        agent_kind: Option<AgentKind>,
        title: Option<String>,
    ) -> Result<SessionRecord> {
        let project = self.ensure_wiki_project()?;
        let settings = self.agent_settings();
        let kind = agent_kind.unwrap_or_else(|| {
            if settings
                .agents
                .get(&settings.default)
                .is_some_and(|c| c.enabled)
            {
                settings.default
            } else {
                settings.enabled().next().unwrap_or(settings.default)
            }
        });
        let defaults = self.require_enabled(kind)?;
        let custom_title = title.and_then(|t| {
            let trimmed = t.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let title_locked = custom_title.is_some();
        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            agent_kind: kind,
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project.id,
            native_session_id: None,
            title: custom_title.unwrap_or_else(|| "知识库助手".to_string()),
            cwd: project.root_path,
            worktree_branch: None,
            status: SessionStatus::Idle,
            model_id: defaults.model,
            thought_level: defaults.effort,
            mode_id: defaults.mode,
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
                config: SessionConfigState {
                    mode: record.mode_id.clone(),
                    model: record.model_id.clone(),
                    thought_level: record.thought_level.clone(),
                    ..self.provider(kind).options()
                },
                commands: Vec::new(),
                timeline: Arc::new(Vec::new()),
                timeline_revision: 0,
                pending_permissions: Vec::new(),
                queued_prompts: Vec::new(),
                connected: false,
            },
        );
        self.persisted_timeline_revisions
            .lock()
            .unwrap()
            .insert(record.id.clone(), 0);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    pub fn list_projects(&self) -> Vec<ProjectRecord> {
        self.projects
            .read()
            .expect("projects lock")
            .iter()
            .filter(|p| p.id != crate::wiki::WIKI_PROJECT_ID)
            .cloned()
            .collect()
    }

    pub fn get_project(&self, project_id: &str) -> Option<ProjectRecord> {
        self.projects
            .read()
            .expect("projects lock")
            .iter()
            .find(|p| p.id == project_id)
            .cloned()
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
        let removed_any = !session_ids.is_empty();
        for sid in &session_ids {
            let _ = self.disconnect_session(sid);
            self.evict_session_state(sid);
        }
        if removed_any {
            self.persist_session_ref_summaries();
            self.persist_agent_threads();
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
            .filter(|s| match project_id {
                Some(pid) => s.record.project_id == pid,
                None => s.record.project_id != crate::wiki::WIKI_PROJECT_ID,
            })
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
        self.persist_session_record(session_id);
        self.session_record(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_pinned(&self, session_id: &str, pinned: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.pinned = pinned;
        });
        self.persist_session_record(session_id);
        self.session_record(session_id)
            .ok_or_else(|| anyhow!("会话不存在"))
    }

    pub fn set_session_archived(&self, session_id: &str, archived: bool) -> Result<SessionRecord> {
        self.mutate_session(session_id, |s| {
            s.record.archived = archived;
            if archived {
                s.record.pinned = false;
            }
        });
        self.persist_session_record(session_id);
        self.session_record(session_id)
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
        md.push_str(&format!(
            "- 导出时间: {}\n\n---\n\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        ));

        for item in snap.timeline.iter() {
            match item {
                TimelineItem::UserMessage {
                    text, image_paths, ..
                } => {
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
                TimelineItem::Permission {
                    request,
                    resolved_option,
                } => {
                    let status = resolved_option.as_deref().unwrap_or("pending");
                    md.push_str(&format!(
                        "> Permission `{}` -> `{status}`\n\n",
                        request.tool_call.name
                    ));
                }
                TimelineItem::SystemNotice { message, .. } => {
                    md.push_str(&format!("> {message}\n\n"));
                }
                TimelineItem::AgentSwitched {
                    from,
                    to,
                    inherited_turns,
                } => {
                    md.push_str(&format!(
                        "---\n> 已从 {} 切换至 {}（自动继承前序 {inherited_turns} 轮上下文）\n---\n\n",
                        from.name(),
                        to.name()
                    ));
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
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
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

    pub fn session_agent(&self, id: &str) -> Option<(AgentKind, String)> {
        self.sessions
            .read()
            .unwrap()
            .get(id)
            .map(|s| (s.record.agent_kind, s.record.project_id.clone()))
    }

    pub fn agent_commands(
        &self,
        kind: AgentKind,
        project_id: Option<&str>,
    ) -> Vec<aio_agent::SlashCommandInfo> {
        self.sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| {
                s.record.agent_kind == kind
                    && Some(s.record.project_id.as_str()) == project_id
                    && s.connected
            })
            .flat_map(|s| s.commands.clone())
            .collect()
    }

    pub fn session_snapshot(&self, session_id: &str) -> Option<SessionViewSnapshot> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .cloned()
    }

    /// Lightweight metadata-only read avoiding timeline or permission cloning.
    pub fn session_record(&self, session_id: &str) -> Option<SessionRecord> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(|s| s.record.clone())
    }

    /// Lightweight status check avoiding any allocation or cloning.
    pub fn session_status(&self, session_id: &str) -> Option<SessionStatus> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(|s| s.record.status)
    }

    /// Borrows a session snapshot under a short read lock without cloning.
    pub fn with_session<R>(
        &self,
        session_id: &str,
        f: impl FnOnce(&SessionViewSnapshot) -> R,
    ) -> Option<R> {
        self.sessions
            .read()
            .expect("sessions lock")
            .get(session_id)
            .map(f)
    }

    pub fn project_repo_kind(&self, project_id: &str) -> RepoKind {
        let Some(project) = self.get_project(project_id) else {
            return RepoKind::Plain;
        };
        worktree::detect_repo_kind(&project.env, &project.root_path)
    }

    pub async fn list_worktree_base_refs(
        &self,
        project_id: &str,
        selected_repos: Vec<String>,
    ) -> Vec<String> {
        let Some(project) = self.get_project(project_id) else {
            return Vec::new();
        };
        worktree::list_base_refs(&project.env, &project.root_path, &selected_repos).await
    }

    pub fn inspect_session_multi_worktree(
        &self,
        session_id: &str,
    ) -> Option<worktree::MultiWorktreeStatus> {
        let (project_id, cwd) = self.with_session(session_id, |snap| {
            snap.record
                .worktree_branch
                .as_ref()
                .map(|_| (snap.record.project_id.clone(), snap.record.cwd.clone()))
        })??;
        let project = self.get_project(&project_id)?;
        worktree::inspect_multi_worktree(&project.env, &cwd)
            .ok()
            .flatten()
    }

    pub async fn promote_session_worktree_repo(
        &self,
        session_id: &str,
        repo_name: &str,
        base_ref: Option<String>,
        fetch_remote: bool,
    ) -> Result<worktree::MultiWorktreeStatus> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::promote_subrepo_to_worktree(
            &project.env,
            &snap.record.cwd,
            repo_name,
            &worktree::WorktreeCreateOptions {
                base_ref,
                fetch_remote,
                reuse_worktree: None,
            },
        )
        .await
    }

    pub fn list_project_worktrees(&self, project_id: &str) -> Vec<ExistingWorktreeInfo> {
        let mut by_cwd: HashMap<String, ExistingWorktreeInfo> = HashMap::new();
        let guard = self.sessions.read().expect("sessions lock");
        for snap in guard.values() {
            if snap.record.project_id != project_id || snap.record.archived {
                continue;
            }
            let Some(branch) = &snap.record.worktree_branch else {
                continue;
            };
            by_cwd
                .entry(snap.record.cwd.clone())
                .and_modify(|info| info.session_count += 1)
                .or_insert_with(|| ExistingWorktreeInfo {
                    cwd: snap.record.cwd.clone(),
                    branch: branch.clone(),
                    session_count: 1,
                });
        }
        let mut out: Vec<ExistingWorktreeInfo> = by_cwd.into_values().collect();
        out.sort_by(|a, b| a.branch.cmp(&b.branch));
        out
    }

    pub fn worktree_shared_count(&self, session_id: &str) -> usize {
        let guard = self.sessions.read().expect("sessions lock");
        let Some(target) = guard.get(session_id) else {
            return 0;
        };
        if target.record.worktree_branch.is_none() {
            return 0;
        }
        guard
            .values()
            .filter(|s| s.record.worktree_branch.is_some() && s.record.cwd == target.record.cwd)
            .count()
    }

    pub fn set_handoff_mode(&self, mode: crate::HandoffMode) -> Result<()> {
        let mut settings = self.agent_settings();
        if settings.handoff_mode == mode {
            return Ok(());
        }
        settings.handoff_mode = mode;
        self.save_agent_settings(settings)
    }

    pub fn set_handoff_auto_turns(&self, turns: usize) -> Result<()> {
        let clamped = crate::clamp_handoff_threshold(turns);
        let mut settings = self.agent_settings();
        if settings.handoff_auto_turns == clamped {
            return Ok(());
        }
        settings.handoff_auto_turns = clamped;
        self.save_agent_settings(settings)
    }

    /// Initiates an in-place Agent switch honoring the configured [`crate::HandoffMode`].
    /// Either switches immediately or asks the outgoing Agent for an automatic handoff summary
    /// first and switches as soon as that summary turn completes (with automatic fallback on error).
    pub fn request_switch_session_agent(
        self: &Arc<Self>,
        session_id: &str,
        target: AgentKind,
    ) -> Result<SwitchAgentOutcome> {
        let _ = self.require_enabled(target)?;
        let (from_kind, pre_timeline) = {
            let guard = self.sessions.read().expect("sessions lock");
            let snap = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            ) {
                bail!("请等待当前执行轮次结束或中断后再切换 Agent");
            }
            if snap.record.agent_kind == target {
                return Ok(SwitchAgentOutcome::Switched { inherited_turns: 0 });
            }
            (snap.record.agent_kind, snap.timeline.clone())
        };

        let synced_len = self
            .agent_threads
            .read()
            .expect("agent_threads lock")
            .get(session_id)
            .and_then(|m| m.get(&target))
            .map(|st| st.synced_timeline_len)
            .unwrap_or(0);
        let unsynced_turns = crate::handoff::count_handoff_turns(&pre_timeline, synced_len);
        let settings = self.agent_settings();

        if !settings
            .handoff_mode
            .should_auto_summarize(unsynced_turns, settings.handoff_auto_turns)
        {
            let inherited_turns = self.switch_session_agent(session_id, target)?;
            return Ok(SwitchAgentOutcome::Switched { inherited_turns });
        }

        // Automatically ask the outgoing Agent to author a structured handoff summary,
        // then switch to `target` as soon as the turn finishes (or fall back on error/cancel).
        {
            self.session_ref_summaries
                .write()
                .expect("session_ref_summaries lock")
                .remove(session_id);
        }
        self.persist_session_ref_summaries();
        {
            self.pending_handoff_switches
                .lock()
                .unwrap()
                .insert(session_id.to_owned(), target);
            self.in_flight_turns
                .lock()
                .unwrap()
                .insert(session_id.to_owned(), 1);
        }
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Running;
            s.record.last_error = None;
            s.timeline_mut().push(TimelineItem::SystemNotice {
                level: NoticeLevel::Info,
                message: format!(
                    "正在由 {} 自动生成交接摘要，完成后切换至 {}…",
                    from_kind.name(),
                    target.name()
                ),
            });
        });
        self.persist_session(session_id);

        let this = Arc::clone(self);
        let sid = session_id.to_owned();
        let prompt_text = crate::handoff::build_handoff_summary_prompt(target);
        self.runtime.spawn(async move {
            let send_res: Result<()> = async {
                this.ensure_connected(&sid).await?;
                this.mutate_session(&sid, |s| {
                    s.record.status = SessionStatus::Running;
                    s.record.last_error = None;
                });
                let (client, native_id) = {
                    let guard = this.live.read().expect("live lock");
                    let live = guard
                        .get(&sid)
                        .ok_or_else(|| anyhow!("session disconnected"))?;
                    (Arc::clone(&live.client), live.native_session_id.clone())
                };
                client
                    .prompt(
                        &native_id,
                        PromptInput {
                            text: prompt_text,
                            images: Vec::new(),
                        },
                    )
                    .await?;
                Ok(())
            }
            .await;

            if let Err(err) = send_res {
                tracing::warn!(%err, session_id = %sid, "auto handoff summary failed; falling back to local switch");
                this.complete_pending_handoff_switch(&sid, true);
            }
        });

        Ok(SwitchAgentOutcome::SummarizingBeforeSwitch {
            from: from_kind,
            to: target,
            unsynced_turns,
        })
    }

    fn complete_pending_handoff_switch(&self, session_id: &str, fallback: bool) -> bool {
        let Some(target) = self
            .pending_handoff_switches
            .lock()
            .unwrap()
            .remove(session_id)
        else {
            return false;
        };
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Idle;
            if fallback {
                s.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: format!(
                        "交接摘要未完成，已自动降级为本地上下文切换至 {}",
                        target.name()
                    ),
                });
            }
        });
        match self.switch_session_agent(session_id, target) {
            Ok(inherited_turns) => {
                let _ = self.events_tx.send(WorkbenchEvent::AgentAutoSwitched {
                    session_id: session_id.to_owned(),
                    to: target,
                    inherited_turns,
                    fallback,
                });
            }
            Err(err) => {
                tracing::warn!(%err, session_id = %session_id, "auto handoff final switch failed");
                self.record_session_error(session_id, format!("自动切换 Agent 失败：{err}"));
            }
        }
        true
    }

    /// Switches the active Agent inside an existing session (in-place handoff).
    /// Preserves the outgoing Agent's backend thread ID and synced timeline watermark, restores
    /// the incoming Agent's prior thread (if any), and records how many unsynced turns will be
    /// incrementally handed off on the next prompt.
    pub fn switch_session_agent(&self, session_id: &str, target: AgentKind) -> Result<usize> {
        let defaults = self.require_enabled(target)?;
        let (from_kind, from_native, pre_timeline) = {
            let guard = self.sessions.read().expect("sessions lock");
            let snap = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            ) {
                bail!("请等待当前执行轮次结束或中断后再切换 Agent");
            }
            if snap.record.agent_kind == target {
                return Ok(0);
            }
            (
                snap.record.agent_kind,
                snap.record.native_session_id.clone(),
                snap.timeline.clone(),
            )
        };

        // Tear down the outgoing Agent process cleanly before swapping.
        let _ = self.disconnect_session(session_id);

        let target_state = {
            let mut threads = self.agent_threads.write().expect("agent_threads lock");
            let per_sess = threads.entry(session_id.to_owned()).or_default();
            per_sess.insert(
                from_kind,
                crate::AgentThreadState {
                    native_session_id: from_native,
                    synced_timeline_len: pre_timeline.len(),
                },
            );
            per_sess.get(&target).cloned().unwrap_or_default()
        };

        let inherited_turns =
            crate::handoff::count_handoff_turns(&pre_timeline, target_state.synced_timeline_len);
        let provider_options = self.provider(target).options();

        self.mutate_session(session_id, |s| {
            s.record.agent_kind = target;
            s.record.native_session_id = target_state.native_session_id.clone();
            s.record.model_id = defaults.model.clone();
            s.record.thought_level = defaults.effort.clone();
            s.record.mode_id = defaults.mode.clone();
            s.record.status = SessionStatus::Idle;
            s.record.last_error = None;
            s.config = SessionConfigState {
                mode: defaults.mode.clone(),
                model: defaults.model.clone(),
                thought_level: defaults.effort.clone(),
                ..provider_options
            };
            s.commands.clear();
            s.pending_permissions.clear();
            s.connected = false;
            if !s.timeline.is_empty() {
                s.timeline_mut().push(TimelineItem::AgentSwitched {
                    from: from_kind,
                    to: target,
                    inherited_turns,
                });
            }
        });
        self.persist_session(session_id);
        self.persist_agent_threads();
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(inherited_turns)
    }

    fn persist_session_ref_summaries(&self) {
        let snapshot = self
            .session_ref_summaries
            .read()
            .expect("session_ref_summaries lock")
            .clone();
        if let Err(err) = self.repo.save_session_ref_summaries(&snapshot) {
            tracing::warn!(%err, "failed to persist session reference summaries");
        }
    }

    /// Lists all non-archived, non-Wiki sessions with at least 1 conversational turn so the
    /// composer `@会话` popup can reference them across projects (excluding the active session).
    pub fn list_mentionable_sessions(
        &self,
        exclude_session_id: Option<&str>,
    ) -> Vec<crate::SessionMentionInfo> {
        let project_names: HashMap<String, String> = self
            .projects
            .read()
            .expect("projects lock")
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let sessions = self.sessions.read().expect("sessions lock");
        let mut items: Vec<crate::SessionMentionInfo> = sessions
            .values()
            .filter(|snap| {
                !snap.record.archived
                    && snap.record.project_id != crate::WIKI_PROJECT_ID
                    && exclude_session_id != Some(snap.record.id.as_str())
            })
            .filter_map(|snap| {
                let turn_count = crate::count_handoff_turns(&snap.timeline, 0);
                if turn_count == 0 {
                    return None;
                }
                let project_name = project_names
                    .get(&snap.record.project_id)
                    .cloned()
                    .unwrap_or_default();
                Some(crate::SessionMentionInfo {
                    id: snap.record.id.clone(),
                    title: snap.record.title.clone(),
                    project_id: snap.record.project_id.clone(),
                    project_name,
                    agent_kind: snap.record.agent_kind,
                    worktree_branch: snap.record.worktree_branch.clone(),
                    turn_count,
                    pinned: snap.record.pinned,
                    updated_at: snap.record.updated_at.clone(),
                })
            })
            .collect();
        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    /// Resolves a referenced session into a `<referenced_session>` wire block.
    /// Honors the shared `HandoffMode` + `handoff_auto_turns` settings: short sessions return
    /// immediately; long sessions check the SQLite summary cache keyed by `timeline_len` and
    /// run an ephemeral read-only AI distillation on cache miss (falling back cleanly on error).
    pub async fn resolve_referenced_session_context(
        self: &Arc<Self>,
        requester_session_id: &str,
        target_session_id: &str,
    ) -> Option<String> {
        let target_snap = self.session_snapshot(target_session_id)?;
        let project_name = self
            .get_project(&target_snap.record.project_id)
            .map(|p| p.name)
            .unwrap_or_default();
        let turn_count = crate::count_handoff_turns(&target_snap.timeline, 0);
        if turn_count == 0 {
            return None;
        }
        let timeline_len = target_snap.timeline.len();
        let title = target_snap.record.title.clone();
        let source_cwd = target_snap.record.cwd.clone();

        let cached_hit = self
            .session_ref_summaries
            .read()
            .expect("session_ref_summaries lock")
            .get(target_session_id)
            .filter(|c| c.timeline_len == timeline_len && !c.summary.trim().is_empty())
            .map(|c| c.summary.clone());

        if let Some(summary) = cached_hit {
            return crate::build_referenced_session_context(
                &title,
                &project_name,
                Some(&source_cwd),
                &target_snap.timeline,
                Some(&summary),
            );
        }

        let settings = self.agent_settings();
        if settings
            .handoff_mode
            .should_auto_summarize(turn_count, settings.handoff_auto_turns)
        {
            self.mutate_session(requester_session_id, |s| {
                s.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Info,
                    message: format!(
                        "正在提炼引用会话「{title}」（{turn_count} 轮）的核心结论并缓存…"
                    ),
                });
            });
            match self
                .distill_session_ephemeral(
                    requester_session_id,
                    &title,
                    &project_name,
                    &source_cwd,
                    &target_snap.timeline,
                )
                .await
            {
                Ok(summary) if !summary.trim().is_empty() => {
                    {
                        self.session_ref_summaries
                            .write()
                            .expect("session_ref_summaries lock")
                            .insert(
                                target_session_id.to_owned(),
                                crate::CachedSessionSummary {
                                    timeline_len,
                                    summary: summary.clone(),
                                    updated_at: chrono::Utc::now().to_rfc3339(),
                                },
                            );
                    }
                    self.persist_session_ref_summaries();
                    return crate::build_referenced_session_context(
                        &title,
                        &project_name,
                        Some(&source_cwd),
                        &target_snap.timeline,
                        Some(&summary),
                    );
                }
                Ok(_) => {
                    tracing::warn!(target_session_id, "ephemeral session distill returned empty summary");
                }
                Err(err) => {
                    tracing::warn!(%err, target_session_id, "ephemeral session distill failed; falling back to local extract");
                    self.mutate_session(requester_session_id, |s| {
                        s.timeline_mut().push(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "提炼引用会话「{title}」失败，已自动降级为本地分层上下文"
                            ),
                        });
                    });
                }
            }
        }

        crate::build_referenced_session_context(
            &title,
            &project_name,
            Some(&source_cwd),
            &target_snap.timeline,
            None,
        )
    }

    async fn distill_session_ephemeral(
        self: &Arc<Self>,
        requester_session_id: &str,
        title: &str,
        project_name: &str,
        source_cwd: &str,
        timeline: &[TimelineItem],
    ) -> Result<String> {
        let prompt_text =
            crate::build_session_distill_prompt(title, project_name, Some(source_cwd), timeline)
                .context("引用会话无有效内容")?;
        let req_snap = self
            .session_snapshot(requester_session_id)
            .context("当前会话不存在")?;
        let project = self
            .get_project(&req_snap.record.project_id)
            .context("项目不存在")?;
        let settings = self.agent_settings();
        let kind = if settings
            .agents
            .get(&req_snap.record.agent_kind)
            .is_some_and(|c| c.enabled)
        {
            req_snap.record.agent_kind
        } else {
            settings.default
        };
        let binary = self.binary(kind, &project.env).await?;
        let cwd = req_snap.record.cwd.clone();

        let Connection { client, mut events } = self
            .provider(kind)
            .connect(Target {
                env: &project.env,
                binary: &binary,
                cwd: &cwd,
            })
            .await?;

        let run_result: Result<String> = tokio::time::timeout(
            std::time::Duration::from_secs(75),
            async {
                let _ = client.start(&cwd, None).await?;
                let mut native_id = None;
                while let Ok(ev) = events.try_recv() {
                    if let AgentEvent::SessionInitialized { session_id, .. } = ev {
                        native_id = Some(session_id);
                    }
                }
                let native_id = native_id.context("临时提炼会话未返回会话 ID")?;
                let client_for_events = Arc::clone(&client);
                let collector = tokio::spawn(async move {
                    let mut buf = String::new();
                    while let Some(ev) = events.recv().await {
                        match ev {
                            AgentEvent::MessageDelta { text, .. } => buf.push_str(&text),
                            AgentEvent::PermissionRequested { request } => {
                                if let Some(reject) = select_reject_option(&request) {
                                    let _ = client_for_events
                                        .respond_permission(request.request_id, &reject);
                                }
                            }
                            AgentEvent::TurnFinished { .. } | AgentEvent::ProcessExited { .. } => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    buf
                });
                client
                    .prompt(
                        &native_id,
                        PromptInput {
                            text: prompt_text,
                            images: Vec::new(),
                        },
                    )
                    .await?;
                let collected = collector.await.unwrap_or_default();
                Ok(collected.trim().to_owned())
            },
        )
        .await
        .context("提炼引用会话超时")
        .and_then(|res| res);

        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), client.shutdown()).await;
        run_result
    }

    fn persist_agent_threads(&self) {
        let snapshot = self
            .agent_threads
            .read()
            .expect("agent_threads lock")
            .clone();
        if let Err(err) = self.repo.save_session_agent_threads(&snapshot) {
            tracing::warn!(%err, "failed to persist session agent threads");
        }
    }

    fn sync_active_agent_thread_progress(&self, session_id: &str) {
        let Some((agent_kind, native_session_id, timeline_len)) =
            self.with_session(session_id, |snap| {
                (
                    snap.record.agent_kind,
                    snap.record.native_session_id.clone(),
                    snap.timeline.len(),
                )
            })
        else {
            return;
        };
        {
            let mut threads = self.agent_threads.write().expect("agent_threads lock");
            threads.entry(session_id.to_owned()).or_default().insert(
                agent_kind,
                crate::AgentThreadState {
                    native_session_id,
                    synced_timeline_len: timeline_len,
                },
            );
        }
        self.persist_agent_threads();
    }

    pub async fn demote_session_worktree_repo(
        &self,
        session_id: &str,
        repo_name: &str,
    ) -> Result<worktree::MultiWorktreeStatus> {
        let snap = self
            .session_snapshot(session_id)
            .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
        let project = self
            .get_project(&snap.record.project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        worktree::demote_subrepo_from_worktree(&project.env, &snap.record.cwd, repo_name).await
    }

    pub async fn create_session(
        self: &Arc<Self>,
        project_id: &str,
        agent_kind: AgentKind,
        title: Option<String>,
        use_worktree: bool,
        branch_name: Option<String>,
        selected_repos: Vec<String>,
    ) -> Result<SessionRecord> {
        self.create_session_with_options(
            project_id,
            agent_kind,
            title,
            use_worktree,
            branch_name,
            selected_repos,
            worktree::WorktreeCreateOptions::default(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_with_options(
        self: &Arc<Self>,
        project_id: &str,
        agent_kind: AgentKind,
        title: Option<String>,
        use_worktree: bool,
        branch_name: Option<String>,
        selected_repos: Vec<String>,
        worktree_opts: worktree::WorktreeCreateOptions,
    ) -> Result<SessionRecord> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found: {project_id}"))?;

        let defaults = self.require_enabled(agent_kind)?;
        let (cwd, worktree_branch) = if let Some((reuse_cwd, reuse_branch)) =
            worktree_opts.reuse_worktree.clone()
        {
            (reuse_cwd, Some(reuse_branch))
        } else if use_worktree {
            let short_id = &uuid::Uuid::new_v4().to_string()[..6];
            let branch = branch_name
                .filter(|b| !b.trim().is_empty())
                .unwrap_or_else(|| format!("aio/session-{short_id}"));
            let target_str = worktree::resolve_worktree_target_dir(
                &project.env,
                &project.root_path,
                &project.name,
                &branch,
            )
            .await?;

            match worktree::detect_repo_kind(&project.env, &project.root_path) {
                RepoKind::SingleGit => {
                    let wt = worktree::create_worktree(
                        &project.env,
                        &project.root_path,
                        &branch,
                        &target_str,
                        &worktree_opts,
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
                        &worktree_opts,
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
            agent_kind,
            id: uuid::Uuid::new_v4().to_string(),
            project_id: project.id.clone(),
            native_session_id: None,
            title: custom_title.unwrap_or_else(|| "新会话".to_string()),
            cwd,
            worktree_branch,
            status: SessionStatus::Idle,
            model_id: defaults.model,
            thought_level: defaults.effort,
            mode_id: defaults.mode,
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
                config: SessionConfigState {
                    mode: record.mode_id.clone(),
                    model: record.model_id.clone(),
                    thought_level: record.thought_level.clone(),
                    ..self.provider(agent_kind).options()
                },
                commands: Vec::new(),
                timeline: Arc::new(Vec::new()),
                timeline_revision: 0,
                pending_permissions: Vec::new(),
                queued_prompts: Vec::new(),
                connected: false,
            },
        );
        self.persisted_timeline_revisions
            .lock()
            .unwrap()
            .insert(record.id.clone(), 0);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    pub async fn list_native_sessions(
        &self,
        project_id: &str,
        kind: AgentKind,
    ) -> Result<Vec<NativeSessionSummary>> {
        let project = self
            .get_project(project_id)
            .ok_or_else(|| anyhow!("project not found"))?;
        let binary = self.binary(kind, &project.env).await?;
        tokio::time::timeout(
            std::time::Duration::from_secs(45),
            self.provider(kind).list_sessions(Target {
                env: &project.env,
                binary: &binary,
                cwd: &project.root_path,
            }),
        )
        .await
        .context("历史会话查询超时")?
    }

    pub fn import_native_session(
        &self,
        project_id: &str,
        agent_kind: AgentKind,
        summary: NativeSessionSummary,
    ) -> Result<SessionRecord> {
        self.require_enabled(agent_kind)?;
        self.get_project(project_id).context("项目不存在")?;
        anyhow::ensure!(
            !summary.session_id.trim().is_empty() && !summary.cwd.trim().is_empty(),
            "原生会话无效"
        );
        let mut sessions = self.sessions.write().unwrap();
        if let Some(existing) = sessions.values().find(|s| {
            s.record.project_id == project_id
                && s.record.agent_kind == agent_kind
                && s.record.native_session_id.as_deref() == Some(&summary.session_id)
        }) {
            return Ok(existing.record.clone());
        }

        let now = chrono::Utc::now().to_rfc3339();
        let record = SessionRecord {
            agent_kind,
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
        sessions.insert(
            record.id.clone(),
            SessionViewSnapshot {
                record: record.clone(),
                config: SessionConfigState {
                    ..self.provider(agent_kind).options()
                },
                commands: Vec::new(),
                timeline: Arc::new(Vec::new()),
                timeline_revision: 0,
                pending_permissions: Vec::new(),
                queued_prompts: Vec::new(),
                connected: false,
            },
        );
        drop(sessions);
        self.persisted_timeline_revisions
            .lock()
            .unwrap()
            .insert(record.id.clone(), 0);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }

    pub async fn ensure_connected(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let gate = self
            .connecting
            .lock()
            .unwrap()
            .entry(session_id.to_owned())
            .or_default()
            .clone();
        let _guard = gate.lock().await;
        let record = self
            .session_snapshot(session_id)
            .context("会话不存在")?
            .record;
        self.require_enabled(record.agent_kind)?;
        if self.live.read().unwrap().contains_key(session_id) {
            return Ok(());
        }
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Connecting;
            s.record.last_error = None;
        });
        let start = tokio::time::timeout(
            std::time::Duration::from_secs(90),
            self.open_session(&record),
        )
        .await
        .context("初始化会话超时")
        .and_then(|started| started);
        if let Err(err) = &start {
            self.record_session_error(
                session_id,
                format!("{} 初始化失败 · {err:#}", record.agent_kind.name()),
            );
        }
        start
    }

    async fn open_session(self: &Arc<Self>, record: &SessionRecord) -> Result<()> {
        let project = self.get_project(&record.project_id).context("项目不存在")?;
        let kind = record.agent_kind;
        let binary = self.binary(kind, &project.env).await?;
        let Connection { client, mut events } = self
            .provider(kind)
            .connect(Target {
                env: &project.env,
                binary: &binary,
                cwd: &record.cwd,
            })
            .await?;
        let config = client
            .start(&record.cwd, record.native_session_id.as_deref())
            .await?;

        // Buffer the replay until initialization and all saved settings have succeeded.
        // A failed resume must leave the user's local timeline intact.
        let mut initial = Vec::new();
        while let Ok(event) = events.try_recv() {
            initial.push(event);
        }
        let native_id = initial
            .iter()
            .find_map(|event| match event {
                AgentEvent::SessionInitialized { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .context("Agent 未返回会话 ID")?;
        for (key, saved, current) in [
            (ConfigKey::Mode, &record.mode_id, &config.mode),
            (ConfigKey::Model, &record.model_id, &config.model),
            (
                ConfigKey::ThoughtLevel,
                &record.thought_level,
                &config.thought_level,
            ),
        ] {
            if let Some(value) = saved
                && saved != current
                && let Err(err) = client.configure(&native_id, key, value).await
            {
                // Keep server choices available so a rejected default can be corrected.
                self.mutate_session(&record.id, |s| {
                    s.config.available_modes = config.available_modes.clone();
                    s.config.available_models = config.available_models.clone();
                    s.config.available_thought_levels = config.available_thought_levels.clone();
                });
                return Err(err).context("恢复会话参数失败，请检查本会话的审批、模型和推理选项");
            }
        }
        while let Ok(event) = events.try_recv() {
            initial.push(event);
        }
        anyhow::ensure!(
            !initial
                .iter()
                .any(|e| matches!(e, AgentEvent::ProcessExited { .. })),
            "Agent 已退出"
        );
        if let Some(tier) = initial.iter().find_map(|event| match event {
            AgentEvent::SessionInitialized { tier_name, .. } => tier_name.clone(),
            _ => None,
        }) {
            self.set_tier(kind, &project.id, tier);
        }

        let sid = record.id.clone();
        self.require_enabled(kind)?;
        {
            let mut live = self.live.write().unwrap();
            let mut sessions = self.sessions.write().unwrap();
            let snapshot = sessions.get_mut(&sid).context("会话已删除")?;
            anyhow::ensure!(
                snapshot.record.status == SessionStatus::Connecting,
                "连接已取消"
            );
            // Local SQLite timeline is authoritative once populated: it holds multi-agent turns,
            // AgentSwitched dividers, masked vault badges, and clean display text (never raw
            // `<handoff_context>` wire prompts). Only hydrate from backend replay when the local
            // timeline is still empty (e.g. freshly imported native session).
            let preserve_local_timeline =
                record.native_session_id.is_some() && !snapshot.timeline.is_empty();
            for event in initial {
                if preserve_local_timeline && is_replay_timeline_event(&event) {
                    continue;
                }
                apply_agent_event(snapshot, &event);
            }
            live.insert(
                sid.clone(),
                LiveSession {
                    client: client.clone(),
                    native_session_id: native_id,
                },
            );
        }
        self.persist_session(&sid);
        let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
            session_id: sid.clone(),
        });
        let this = Arc::downgrade(self);
        let client = Arc::downgrade(&client);
        self.runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                let Some(this) = this.upgrade() else {
                    break;
                };
                let exited = matches!(event, AgentEvent::ProcessExited { .. });
                let live_client = if exited {
                    let mut live = this.live.write().unwrap();
                    let matched = live
                        .get(&sid)
                        .filter(|session| client.ptr_eq(&Arc::downgrade(&session.client)))
                        .map(|session| Arc::clone(&session.client));
                    if matched.is_some() {
                        live.remove(&sid);
                    }
                    matched
                } else {
                    let live = this.live.read().unwrap();
                    live.get(&sid)
                        .filter(|session| client.ptr_eq(&Arc::downgrade(&session.client)))
                        .map(|session| Arc::clone(&session.client))
                };
                let Some(live_client) = live_client else {
                    break;
                };
                // 释放 live 锁后再读写 sessions，避免逐 token 持有写锁并杜绝锁嵌套。
                let mut auto_approve: Option<(Arc<dyn AgentClient>, RpcId, String)> = None;
                if let AgentEvent::PermissionRequested { request } = &event
                    && this.is_session_full_access(&sid)
                    && let Some(allow_id) = select_allow_option(request)
                {
                    auto_approve = Some((live_client, request.request_id.clone(), allow_id));
                } else {
                    this.mutate_session(&sid, |snapshot| apply_agent_event(snapshot, &event));
                }
                if let Some((live_client, req_id, allow_id)) = auto_approve {
                    if let Err(err) = live_client.respond_permission(req_id, &allow_id) {
                        tracing::warn!(%err, session_id = %sid, "failed to auto-approve permission in full-access mode");
                        this.mutate_session(&sid, |snapshot| apply_agent_event(snapshot, &event));
                        this.schedule_persist_session(&sid);
                    }
                    continue;
                }
                let next_queued = match &event {
                    AgentEvent::TurnFinished {
                        stop_reason,
                        empty_reply,
                        ..
                    } => {
                        this.in_flight_turns.lock().unwrap().remove(&sid);
                        this.sync_active_agent_thread_progress(&sid);
                        let fallback = stop_reason == "cancelled" || *empty_reply;
                        if this.complete_pending_handoff_switch(&sid, fallback) {
                            None
                        } else if stop_reason != "cancelled"
                            && stop_reason != "compacted"
                            && !*empty_reply
                        {
                            this.pop_next_queued_prompt(&sid)
                        } else {
                            None
                        }
                    }
                    AgentEvent::ProcessExited { .. } => {
                        this.in_flight_turns.lock().unwrap().remove(&sid);
                        this.complete_pending_handoff_switch(&sid, true);
                        None
                    }
                    _ => None,
                };
                match &event {
                    AgentEvent::MessageDelta { .. }
                    | AgentEvent::ThoughtDelta { .. }
                    | AgentEvent::AvailableCommands { .. } => {}
                    AgentEvent::UsageUpdated { .. }
                    | AgentEvent::ConfigUpdated { .. }
                    | AgentEvent::SessionPersisted { .. } => {
                        this.persist_session_record(&sid);
                    }
                    AgentEvent::ToolCall { .. }
                    | AgentEvent::PermissionRequested { .. }
                    | AgentEvent::PermissionResolved { .. } => {
                        this.schedule_persist_session(&sid);
                    }
                    _ => {
                        this.persist_session(&sid);
                    }
                }
                if let Some(queued) = next_queued {
                    let wire = queued.wire_text.unwrap_or_else(|| queued.text.clone());
                    this.spawn_send_prompt_with_sessions(
                        sid.clone(),
                        queued.text,
                        wire,
                        queued.vault_refs,
                        queued.referenced_session_ids,
                        queued.image_paths,
                        PromptDelivery::QueueIfBusy,
                    );
                }
                if exited {
                    break;
                }
            }
        });
        Ok(())
    }

    /// Sends a prompt immediately when the session is idle, or queues it behind the active
    /// turn so overlapping `session/prompt` / `turn/start` RPCs never race (matching native `agy`).
    /// Returns `true` when queued behind an in-flight turn.
    pub fn spawn_send_prompt(
        self: &Arc<Self>,
        session_id: String,
        text: String,
        image_paths: Vec<String>,
    ) -> bool {
        matches!(
            self.spawn_send_prompt_with_delivery(
                session_id,
                text,
                image_paths,
                PromptDelivery::QueueIfBusy,
            ),
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue
        )
    }

    /// Sends a prompt with explicit delivery semantics (`QueueIfBusy` vs `Alt+M` `SteerImmediate`).
    pub fn spawn_send_prompt_with_delivery(
        self: &Arc<Self>,
        session_id: String,
        text: String,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        self.spawn_send_prompt_masked(
            session_id,
            text.clone(),
            text,
            Vec::new(),
            image_paths,
            delivery,
        )
    }

    /// Sends a prompt where `display_text` + `vault_refs` are shown in the chat timeline and
    /// persisted to SQLite, while `wire_text` (e.g. containing resolved Vault secrets) is sent
    /// strictly in-memory to the Agent CLI and never persisted to chat history.
    pub fn spawn_send_prompt_masked(
        self: &Arc<Self>,
        session_id: String,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        self.spawn_send_prompt_with_sessions(
            session_id,
            display_text,
            wire_text,
            vault_refs,
            Vec::new(),
            image_paths,
            delivery,
        )
    }

    /// Extended prompt dispatch that also hydrates `@会话` references asynchronously (with
    /// automatic AI distillation + SQLite caching for long sessions).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_send_prompt_with_sessions(
        self: &Arc<Self>,
        session_id: String,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        referenced_session_ids: Vec<String>,
        image_paths: Vec<String>,
        delivery: PromptDelivery,
    ) -> PromptDispatchOutcome {
        let (supports_steer, active_status) = self
            .with_session(&session_id, |s| {
                (
                    self.provider(s.record.agent_kind).supports_live_steer(),
                    matches!(
                        s.record.status,
                        SessionStatus::Running | SessionStatus::WaitingPermission
                    ),
                )
            })
            .unwrap_or((false, false));

        let outcome = {
            let mut in_flight = self.in_flight_turns.lock().unwrap();
            let active_count = in_flight.get(&session_id).copied().unwrap_or(0);
            let is_busy = active_count > 0 || active_status;
            if !is_busy {
                in_flight.insert(session_id.clone(), 1);
                PromptDispatchOutcome::Sent
            } else {
                match delivery {
                    PromptDelivery::QueueIfBusy => PromptDispatchOutcome::Queued,
                    PromptDelivery::SteerImmediate if supports_steer => {
                        in_flight.insert(session_id.clone(), active_count.saturating_add(1));
                        PromptDispatchOutcome::Steered
                    }
                    PromptDelivery::SteerImmediate => PromptDispatchOutcome::PrioritizedInQueue,
                }
            }
        };

        let wire_opt = (wire_text != display_text).then_some(wire_text.clone());
        match outcome {
            PromptDispatchOutcome::Queued => {
                self.mutate_session(&session_id, |s| {
                    s.queued_prompts.push(QueuedPrompt {
                        id: uuid::Uuid::new_v4().to_string(),
                        text: display_text,
                        wire_text: wire_opt,
                        vault_refs,
                        referenced_session_ids,
                        image_paths,
                    });
                });
                return outcome;
            }
            PromptDispatchOutcome::PrioritizedInQueue => {
                self.mutate_session(&session_id, |s| {
                    s.queued_prompts.insert(
                        0,
                        QueuedPrompt {
                            id: uuid::Uuid::new_v4().to_string(),
                            text: display_text,
                            wire_text: wire_opt,
                            vault_refs,
                            referenced_session_ids,
                            image_paths,
                        },
                    );
                });
                return outcome;
            }
            PromptDispatchOutcome::Sent | PromptDispatchOutcome::Steered => {}
        }

        let this = Arc::clone(self);
        self.runtime.spawn(async move {
            // ensure_connected records initialization failures once for every entry point.
            if this.ensure_connected(&session_id).await.is_err() {
                this.decrement_in_flight(&session_id);
                return;
            }
            if let Err(err) = this
                .send_prompt_inner(
                    &session_id,
                    display_text,
                    wire_text,
                    vault_refs,
                    referenced_session_ids,
                    image_paths,
                )
                .await
            {
                let remaining = this.decrement_in_flight(&session_id);
                if remaining == 0 {
                    this.record_session_error(&session_id, err.to_string());
                } else {
                    this.mutate_session(&session_id, |s| {
                        s.timeline_mut().push(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!("插话发送失败: {err}"),
                        });
                    });
                }
            }
        });
        outcome
    }

    /// Pops the first queued prompt and immediately steers it into the running turn.
    pub fn steer_next_queued_prompt(
        self: &Arc<Self>,
        session_id: &str,
    ) -> Option<PromptDispatchOutcome> {
        let next = self.pop_next_queued_prompt(session_id)?;
        let wire = next.wire_text.unwrap_or_else(|| next.text.clone());
        Some(self.spawn_send_prompt_with_sessions(
            session_id.to_string(),
            next.text,
            wire,
            next.vault_refs,
            next.referenced_session_ids,
            next.image_paths,
            PromptDelivery::SteerImmediate,
        ))
    }

    fn decrement_in_flight(&self, session_id: &str) -> usize {
        let mut in_flight = self.in_flight_turns.lock().unwrap();
        match in_flight.get_mut(session_id) {
            Some(count) if *count > 1 => {
                *count -= 1;
                *count
            }
            Some(_) => {
                in_flight.remove(session_id);
                0
            }
            None => 0,
        }
    }

    pub fn remove_queued_prompt(&self, session_id: &str, queued_id: &str) {
        self.mutate_session(session_id, |s| {
            s.queued_prompts.retain(|q| q.id != queued_id);
        });
    }

    pub fn flush_next_queued_prompt(self: &Arc<Self>, session_id: &str) {
        if let Some(next) = self.pop_next_queued_prompt(session_id) {
            let wire = next.wire_text.unwrap_or_else(|| next.text.clone());
            self.spawn_send_prompt_with_sessions(
                session_id.to_string(),
                next.text,
                wire,
                next.vault_refs,
                next.referenced_session_ids,
                next.image_paths,
                PromptDelivery::QueueIfBusy,
            );
        }
    }

    fn pop_next_queued_prompt(&self, session_id: &str) -> Option<QueuedPrompt> {
        let mut popped = None;
        self.mutate_session(session_id, |s| {
            if !s.queued_prompts.is_empty() {
                popped = Some(s.queued_prompts.remove(0));
            }
        });
        popped
    }

    async fn send_prompt_inner(
        self: &Arc<Self>,
        session_id: &str,
        display_text: String,
        wire_text: String,
        vault_refs: Vec<String>,
        referenced_session_ids: Vec<String>,
        image_paths: Vec<String>,
    ) -> Result<()> {
        let (project, snap_before) = {
            let snap = self
                .session_snapshot(session_id)
                .ok_or_else(|| anyhow!("session not found"))?;
            let proj = self
                .get_project(&snap.record.project_id)
                .ok_or_else(|| anyhow!("project not found"))?;
            (proj, snap)
        };

        // Immediately record the user's visible message and enter Running state so the UI
        // responds instantaneously even when an uncached long `@会话` triggers AI distillation.
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Running;
            s.record.last_error = None;
            s.timeline_mut().push(TimelineItem::UserMessage {
                id: uuid::Uuid::new_v4().to_string(),
                text: display_text,
                image_paths: image_paths.clone(),
                vault_refs,
            });
        });
        self.persist_session(session_id);

        let mut prefix_blocks: Vec<String> = Vec::new();
        for ref_sid in &referenced_session_ids {
            if let Some(block) = self
                .resolve_referenced_session_context(session_id, ref_sid)
                .await
            {
                prefix_blocks.push(block);
            }
        }

        // If the session was switched to another Agent with unsynced turns, synthesize an
        // incremental `<handoff_context>` block (plus live Git worktree state) invisibly onto
        // `wire_text` while keeping `display_text` completely clean.
        let synced_len = self
            .agent_threads
            .read()
            .expect("agent_threads lock")
            .get(session_id)
            .and_then(|m| m.get(&snap_before.record.agent_kind))
            .map(|st| st.synced_timeline_len)
            .unwrap_or(0);
        if synced_len < snap_before.timeline.len() {
            let changed = worktree::changed_files(&project.env, &snap_before.record.cwd)
                .await
                .unwrap_or_default();
            if let Some(handoff) = crate::handoff::build_handoff_context(
                &snap_before.timeline,
                synced_len,
                snap_before.record.agent_kind,
                snap_before.record.worktree_branch.as_deref(),
                &changed,
            ) {
                prefix_blocks.push(handoff);
            }
        }
        let final_wire_text = if prefix_blocks.is_empty() {
            wire_text
        } else {
            format!("{}\n\n[用户当前新指令]\n{wire_text}", prefix_blocks.join("\n\n"))
        };

        let clipboard_dir = aio_platform::env::clipboard_temp_dir();
        let mut images = Vec::new();
        for p in &image_paths {
            // Clipboard images are always materialized on the host OS; when a Linux host
            // drives another WSL distro, read them locally instead of through the target distro.
            let bytes = if project.env.is_wsl()
                && !cfg!(windows)
                && std::path::Path::new(p).starts_with(&clipboard_dir)
            {
                aio_platform::env::ExecutionEnv::Local
                    .read_file_bytes(p, 15 * 1024 * 1024)
                    .await?
            } else {
                project.env.read_file_bytes(p, 15 * 1024 * 1024).await?
            };
            let path_for_encode = p.clone();
            let (b64, mime) = tokio::task::spawn_blocking(move || {
                let (normalized_bytes, mime) = normalize_image_payload(bytes, &path_for_encode)?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(normalized_bytes);
                Ok::<_, anyhow::Error>((b64, mime))
            })
            .await
            .context("image encode task panicked")??;
            images.push(ImageAttachment {
                mime_type: mime.to_string(),
                base64_data: b64,
                display_path: Some(p.clone()),
            });
        }

        let (client, native_id) = {
            let guard = self.live.read().expect("live lock");
            let live = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session disconnected"))?;
            (Arc::clone(&live.client), live.native_session_id.clone())
        };

        client
            .prompt(
                &native_id,
                PromptInput {
                    text: final_wire_text,
                    images,
                },
            )
            .await?;
        self.sync_active_agent_thread_progress(session_id);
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
        key: ConfigKey,
        value: String,
    ) {
        let Some(agent_kind) = self.with_session(&session_id, |s| s.record.agent_kind) else {
            return;
        };
        if self.require_enabled(agent_kind).is_err() {
            return;
        }
        let this = self.clone();
        self.runtime.spawn(async move {
            let connection = this
                .live
                .read()
                .unwrap()
                .get(&session_id)
                .map(|session| (session.client.clone(), session.native_session_id.clone()));
            if let Some((client, id)) = &connection
                && let Err(err) = client.configure(id, key, &value).await
            {
                this.record_session_error(&session_id, format!("切换配置失败 · {err}"));
                return;
            }
            // ACP may acknowledge the change without echoing a configuration event.
            this.mutate_session(&session_id, |s| match key {
                ConfigKey::Model => {
                    s.config.model = Some(value.clone());
                    s.record.model_id = Some(value);
                }
                ConfigKey::Mode => {
                    s.config.mode = Some(value.clone());
                    s.record.mode_id = Some(value);
                }
                ConfigKey::ThoughtLevel => {
                    s.config.thought_level = Some(value.clone());
                    s.record.thought_level = Some(value);
                }
            });
            this.persist_session_record(&session_id);
            if key == ConfigKey::Mode
                && this.is_session_full_access(&session_id)
                && let Some(pending) =
                    this.with_session(&session_id, |s| s.pending_permissions.clone())
            {
                for req in pending {
                    if let Some(allow_id) = select_allow_option(&req) {
                        let _ = this.respond_permission(&session_id, req.request_id, &allow_id);
                    }
                }
            }
            if connection.is_none() {
                let _ = this.ensure_connected(&session_id).await;
            }
        });
    }

    fn is_session_full_access(&self, session_id: &str) -> bool {
        self.with_session(session_id, |snap| {
            let Some(full_mode) = self.provider(snap.record.agent_kind).full_access_mode() else {
                return false;
            };
            let active_mode = snap
                .config
                .mode
                .as_deref()
                .or(snap.record.mode_id.as_deref());
            active_mode == Some(full_mode)
        })
        .unwrap_or(false)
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

        let resolved =
            if raw_path.starts_with('/') || aio_platform::env::is_windows_host_path(raw_path) {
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

        match project
            .env
            .read_file_bytes(&resolved, 2 * 1024 * 1024)
            .await
        {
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
        self.in_flight_turns.lock().unwrap().remove(session_id);
        let live = self.live.write().expect("live lock").remove(session_id);
        if let Some(live) = live {
            self.runtime.spawn(async move {
                live.client.shutdown().await;
            });
        }
        self.mutate_session(session_id, |s| {
            s.connected = false;
            s.pending_permissions.clear();
            if matches!(
                s.record.status,
                SessionStatus::Running
                    | SessionStatus::Connecting
                    | SessionStatus::WaitingPermission
            ) {
                s.record.status = SessionStatus::Interrupted;
            }
        });
        self.persist_session(session_id);
        Ok(())
    }

    pub async fn remove_session(&self, session_id: &str, delete_worktree: bool) -> Result<()> {
        let snap = self.session_snapshot(session_id);
        let shared_wt_count = self.worktree_shared_count(session_id);
        let _ = self.disconnect_session(session_id);
        // Only remove the worktree directory when no other session shares the same worktree path.
        if delete_worktree
            && shared_wt_count <= 1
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
        self.evict_session_state(session_id);
        self.persist_session_ref_summaries();
        self.persist_agent_threads();
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(())
    }

    fn evict_session_state(&self, session_id: &str) {
        self.connecting.lock().unwrap().remove(session_id);
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.pending_handoff_switches
            .lock()
            .unwrap()
            .remove(session_id);
        self.persisted_timeline_revisions
            .lock()
            .unwrap()
            .remove(session_id);
        self.pending_timeline_persists
            .lock()
            .unwrap()
            .remove(session_id);
        self.sessions
            .write()
            .expect("sessions lock")
            .remove(session_id);
        self.session_ref_summaries
            .write()
            .expect("session_ref_summaries lock")
            .remove(session_id);
        self.agent_threads
            .write()
            .expect("agent_threads lock")
            .remove(session_id);
    }

    pub fn shutdown_all(&self) {
        self.in_flight_turns.lock().unwrap().clear();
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
            let mut set = tokio::task::JoinSet::new();
            for live in all {
                set.spawn(async move {
                    live.client.shutdown().await;
                });
            }
            while set.join_next().await.is_some() {}
        });
    }

    fn mutate_session(&self, session_id: &str, f: impl FnOnce(&mut SessionViewSnapshot)) {
        let mut updated = false;
        let mut sidebar_changed = false;
        {
            let mut guard = self.sessions.write().expect("sessions lock");
            if let Some(snap) = guard.get_mut(session_id) {
                let before = (
                    snap.record.title.clone(),
                    snap.record.status,
                    snap.record.pinned,
                    snap.record.archived,
                    snap.record.agent_kind,
                    snap.record.worktree_branch.clone(),
                );
                f(snap);
                snap.record.updated_at = chrono::Utc::now().to_rfc3339();
                updated = true;
                sidebar_changed = before.0 != snap.record.title
                    || before.1 != snap.record.status
                    || before.2 != snap.record.pinned
                    || before.3 != snap.record.archived
                    || before.4 != snap.record.agent_kind
                    || before.5 != snap.record.worktree_branch;
            }
        }
        if updated {
            let _ = self.events_tx.send(WorkbenchEvent::SessionUpdated {
                session_id: session_id.to_string(),
            });
            if sidebar_changed {
                let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
            }
        }
    }

    fn record_session_error(&self, session_id: &str, msg: String) {
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Error;
            s.record.last_error = Some(msg.clone());
            s.timeline_mut().push(TimelineItem::SystemNotice {
                level: NoticeLevel::Error,
                message: msg,
            });
        });
        self.persist_session(session_id);
    }

    /// Persists only `sessions` metadata row without touching `session_events`.
    fn persist_session_record(&self, session_id: &str) {
        if let Some(record) = self.session_record(session_id)
            && let Err(err) = self.repo.upsert_session(&record)
        {
            tracing::warn!(%err, session_id, "failed to persist session record");
        }
    }

    /// Persists session metadata and, only when `timeline_revision` advanced, writes `session_events`.
    fn persist_session(&self, session_id: &str) {
        let Some((record, timeline, revision)) = self.with_session(session_id, |snap| {
            (
                snap.record.clone(),
                Arc::clone(&snap.timeline),
                snap.timeline_revision,
            )
        }) else {
            return;
        };
        if let Err(err) = self.repo.upsert_session(&record) {
            tracing::warn!(%err, session_id, "failed to persist session record");
        }
        let already_persisted = self
            .persisted_timeline_revisions
            .lock()
            .unwrap()
            .get(session_id)
            .copied()
            == Some(revision);
        if !already_persisted {
            match self.repo.replace_timeline(session_id, &timeline) {
                Ok(()) => {
                    self.persisted_timeline_revisions
                        .lock()
                        .unwrap()
                        .insert(session_id.to_owned(), revision);
                }
                Err(err) => {
                    tracing::warn!(%err, session_id, "failed to persist session timeline");
                }
            }
        }
    }

    /// Debounced background persistence for rapid mid-turn events (`ToolCall`, permissions).
    /// Coalesces bursts over 350ms and offloads SQLite writes onto `spawn_blocking`.
    fn schedule_persist_session(self: &Arc<Self>, session_id: &str) {
        {
            let mut pending = self.pending_timeline_persists.lock().unwrap();
            if !pending.insert(session_id.to_owned()) {
                return;
            }
        }
        let this = Arc::downgrade(self);
        let sid = session_id.to_owned();
        self.runtime.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.pending_timeline_persists.lock().unwrap().remove(&sid);
            let _ = tokio::task::spawn_blocking(move || {
                this.persist_session(&sid);
            })
            .await;
        });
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

fn is_replay_timeline_event(event: &AgentEvent) -> bool {
    matches!(
        event,
        AgentEvent::UserMessageReplayed { .. }
            | AgentEvent::ThoughtDelta { .. }
            | AgentEvent::MessageDelta { .. }
            | AgentEvent::ToolCall { .. }
            | AgentEvent::TurnFinished { .. }
    )
}

fn select_reject_option(request: &aio_agent::PermissionRequest) -> Option<String> {
    request
        .options
        .iter()
        .find(|opt| {
            opt.kind
                .as_deref()
                .is_some_and(|k| k.to_ascii_lowercase().contains("reject"))
                || opt.option_id.to_ascii_lowercase().contains("deny")
                || opt.option_id.to_ascii_lowercase().contains("reject")
                || opt.option_id.to_ascii_lowercase().contains("decline")
        })
        .map(|opt| opt.option_id.clone())
}

fn select_allow_option(request: &aio_agent::PermissionRequest) -> Option<String> {
    let is_reject = |opt: &aio_agent::PermissionOption| {
        opt.kind
            .as_deref()
            .is_some_and(|k| k.to_ascii_lowercase().contains("reject"))
            || opt.option_id.to_ascii_lowercase().contains("deny")
            || opt.option_id.to_ascii_lowercase().contains("reject")
    };
    request
        .options
        .iter()
        .find(|opt| {
            !is_reject(opt)
                && opt
                    .kind
                    .as_deref()
                    .is_some_and(|k| k.to_ascii_lowercase().contains("allow"))
        })
        .or_else(|| {
            request.options.iter().find(|opt| {
                !is_reject(opt)
                    && (opt.option_id.to_ascii_lowercase().contains("allow")
                        || opt.option_id.to_ascii_lowercase().contains("accept"))
            })
        })
        .map(|opt| opt.option_id.clone())
}

/// Detects the true image format from magic header bytes (never trusting file extensions)
/// and transcodes formats unsupported by ACP/Codex (such as Windows clipboard BMP or TIFF)
/// into standard PNG so payload bytes and MIME type always match.
pub fn normalize_image_payload(bytes: Vec<u8>, path_hint: &str) -> Result<(Vec<u8>, &'static str)> {
    if bytes.is_empty() {
        return Err(anyhow!("图片附件内容为空: {path_hint}"));
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Ok((bytes, "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok((bytes, "image/jpeg"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Ok((bytes, "image/webp"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Ok((bytes, "image/gif"));
    }

    // Transcode BMP / TIFF / other decoded image payloads into real PNG bytes.
    let img = image::load_from_memory(&bytes)
        .map_err(|err| anyhow!("无法解析图片格式 ({path_hint}): {err}"))?;
    let mut png_bytes = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
        .map_err(|err| anyhow!("图片转码为 PNG 失败 ({path_hint}): {err}"))?;
    Ok((png_bytes, "image/png"))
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
    use aio_agent::{AgentProvider, ContextUsage, TurnUsage};

    fn registry() -> AgentRegistry {
        AgentRegistry::new([
            Arc::new(aio_agent_agy::Agy) as Arc<dyn AgentProvider>,
            Arc::new(aio_agent_codex::Codex),
        ])
        .unwrap()
    }

    #[tokio::test]
    async fn recovers_stale_running_sessions_and_persists_timeline() {
        let db = Database::open_in_memory().expect("db");
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(
                &project.id,
                AgentKind::Agy,
                Some("测试会话".into()),
                false,
                None,
                Vec::new(),
            )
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
        let restarted = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("restarted");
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
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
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
    async fn queues_follow_up_prompts_while_session_is_running() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");
        let session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create");

        svc.mutate_session(&session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        assert!(svc.spawn_send_prompt(
            session.id.clone(),
            "第二条追加消息".into(),
            Vec::new()
        ));
        let snap = svc.session_snapshot(&session.id).expect("snap");
        assert_eq!(snap.queued_prompts.len(), 1);
        assert_eq!(snap.queued_prompts[0].text, "第二条追加消息");
        assert!(snap.timeline.is_empty());

        let qid = snap.queued_prompts[0].id.clone();
        svc.remove_queued_prompt(&session.id, &qid);
        assert!(
            svc.session_snapshot(&session.id)
                .expect("snap")
                .queued_prompts
                .is_empty()
        );

        // Disconnecting mid-turn must release the in-flight guard so subsequent prompts do not stay stuck.
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(session.id.clone(), 1);
        svc.disconnect_session(&session.id).expect("disconnect");
        assert!(
            !svc.in_flight_turns
                .lock()
                .unwrap()
                .contains_key(&session.id)
        );
    }

    #[tokio::test]
    async fn steer_immediate_bypasses_queue_for_agy_and_prioritizes_for_codex() {
        let db = Database::open_in_memory().expect("db");
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
        let project = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("add project");

        // Agy supports live steering: SteerImmediate must NOT queue behind active turn.
        let agy_session = svc
            .create_session(&project.id, AgentKind::Agy, None, false, None, Vec::new())
            .await
            .expect("create agy");
        svc.mutate_session(&agy_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        svc.in_flight_turns
            .lock()
            .unwrap()
            .insert(agy_session.id.clone(), 1);
        let outcome = svc.spawn_send_prompt_with_delivery(
            agy_session.id.clone(),
            "先只改接口层".into(),
            Vec::new(),
            PromptDelivery::SteerImmediate,
        );
        assert_eq!(outcome, PromptDispatchOutcome::Steered);
        assert!(
            svc.session_snapshot(&agy_session.id)
                .expect("snap")
                .queued_prompts
                .is_empty()
        );

        // Codex does not support concurrent steering: SteerImmediate places at front of queue.
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).expect("enable codex");
        let codex_session = svc
            .create_session(
                &project.id,
                AgentKind::Codex,
                None,
                false,
                None,
                Vec::new(),
            )
            .await
            .expect("create codex");
        svc.mutate_session(&codex_session.id, |s| {
            s.record.status = SessionStatus::Running;
        });
        assert_eq!(
            svc.spawn_send_prompt_with_delivery(
                codex_session.id.clone(),
                "普通排队".into(),
                Vec::new(),
                PromptDelivery::QueueIfBusy,
            ),
            PromptDispatchOutcome::Queued
        );
        assert_eq!(
            svc.spawn_send_prompt_with_delivery(
                codex_session.id.clone(),
                "优先插队".into(),
                Vec::new(),
                PromptDelivery::SteerImmediate,
            ),
            PromptDispatchOutcome::PrioritizedInQueue
        );
        let queued = svc
            .session_snapshot(&codex_session.id)
            .expect("snap")
            .queued_prompts;
        assert_eq!(queued.len(), 2);
        assert_eq!(queued[0].text, "优先插队");
        assert_eq!(queued[1].text, "普通排队");
    }

    #[test]
    fn full_access_selects_allow_option_and_never_picks_deny() {
        let req = aio_agent::PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: "s1".into(),
            tool_call: aio_agent::ToolCallState {
                tool_call_id: "c1".into(),
                name: "run_command".into(),
                title: Some("kubectl delete pod".into()),
                kind: None,
                status: "pending".into(),
                locations: Vec::new(),
                raw_input: None,
                raw_output: None,
                diff_preview: None,
            },
            options: vec![
                aio_agent::PermissionOption {
                    option_id: "deny".into(),
                    name: "Deny".into(),
                    kind: Some("reject_once".into()),
                },
                aio_agent::PermissionOption {
                    option_id: "allow".into(),
                    name: "Allow".into(),
                    kind: Some("allow_once".into()),
                },
            ],
        };
        assert_eq!(select_allow_option(&req).as_deref(), Some("allow"));

        let deny_only = aio_agent::PermissionRequest {
            options: vec![aio_agent::PermissionOption {
                option_id: "deny".into(),
                name: "Deny".into(),
                kind: Some("reject_once".into()),
            }],
            ..req
        };
        assert_eq!(select_allow_option(&deny_only), None);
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
        let svc =
            WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).expect("svc");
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
            .create_session(
                &proj.id,
                AgentKind::Agy,
                Some("first".into()),
                false,
                None,
                vec![],
            )
            .await
            .expect("s1");
        let s2 = svc
            .create_session(
                &proj.id,
                AgentKind::Agy,
                Some("second".into()),
                false,
                None,
                vec![],
            )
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
        let svc = WorkbenchService::new(db.clone(), tokio::runtime::Handle::current(), registry())
            .expect("svc");
        let proj = svc
            .add_project("demo".into(), "/tmp/demo".into(), ExecutionEnv::Local)
            .expect("proj");
        let auto_sess = svc
            .create_session(&proj.id, AgentKind::Agy, None, false, None, vec![])
            .await
            .expect("auto_sess");
        let custom_sess = svc
            .create_session(&proj.id, AgentKind::Agy, None, false, None, vec![])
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
        let reloaded = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry())
            .expect("reload");
        reloaded.mutate_session(&custom_sess.id, |snap| {
            apply_agent_event(
                snap,
                &AgentEvent::SessionInitialized {
                    resumable: true,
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
            reloaded
                .session_snapshot(&auto_sess.id)
                .unwrap()
                .record
                .title,
            "自动生成标题"
        );
    }

    #[test]
    fn transcodes_bmp_payload_to_png_and_sniffs_real_magic_headers() {
        // Synthesize a genuine 2x2 BMP image (like Windows clipboard CF_DIB screenshots)
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([20, 120, 240, 255]));
        let mut bmp_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut bmp_bytes),
                image::ImageFormat::Bmp,
            )
            .unwrap();
        assert!(bmp_bytes.starts_with(b"BM"));

        let (normalized, mime) = normalize_image_payload(bmp_bytes, "paste.png").unwrap();
        assert_eq!(mime, "image/png");
        assert!(normalized.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));

        // Real JPEG bytes pass through as image/jpeg even if extension is .png
        let fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let (out, jpeg_mime) = normalize_image_payload(fake_jpeg.clone(), "misnamed.png").unwrap();
        assert_eq!(jpeg_mime, "image/jpeg");
        assert_eq!(out, fake_jpeg);
    }

    #[test]
    fn vault_keeps_secrets_out_of_sqlite_and_preserves_secret_on_metadata_edit() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db.clone(), rt.handle().clone(), registry()).unwrap();

        let created = svc
            .upsert_vault_entry(VaultEntryDraft {
                id: None,
                kind: VaultEntryKind::Secret,
                title: "WSL sudo".into(),
                env: Some(crate::VaultEnv::Local),
                tags: vec!["sudo".into()],
                pinned: true,
                username: "liqin".into(),
                target: "wsl".into(),
                content: String::new(),
                notes: "本机密码".into(),
                terminal_binding: Some(crate::VaultTerminalBinding::Wsl {
                    distro: "Ubuntu".into(),
                }),
                secret_update: Some(VaultSecretPayload {
                    primary: "TopSecretSudo#99".into(),
                    extras: vec![crate::VaultSecretField {
                        label: "Token".into(),
                        value: "tok-xyz".into(),
                    }],
                }),
            })
            .unwrap();
        assert!(created.has_secret);
        assert_eq!(created.extra_secret_labels, vec!["Token"]);

        // SQLite KV must never contain plaintext secret values.
        let raw_kv = db.get_kv("workbench.vault_entries").unwrap().unwrap();
        assert!(!raw_kv.contains("TopSecretSudo#99"));
        assert!(!raw_kv.contains("tok-xyz"));

        // Editing title with `secret_update: None` keeps the stored secret intact.
        let updated = svc
            .upsert_vault_entry(VaultEntryDraft {
                id: Some(created.id.clone()),
                kind: VaultEntryKind::Secret,
                title: "WSL Ubuntu sudo".into(),
                env: Some(crate::VaultEnv::Local),
                tags: vec!["sudo".into(), "wsl".into()],
                pinned: true,
                username: "liqin".into(),
                target: "wsl".into(),
                content: String::new(),
                notes: "更新备注".into(),
                terminal_binding: Some(crate::VaultTerminalBinding::Wsl {
                    distro: "Ubuntu".into(),
                }),
                secret_update: None,
            })
            .unwrap();
        assert!(updated.has_secret);
        let secret = svc.load_vault_secret(&updated.id).unwrap().unwrap();
        assert_eq!(secret.primary, "TopSecretSudo#99");
        assert_eq!(secret.extras[0].value, "tok-xyz");

        svc.delete_vault_entry(&updated.id).unwrap();
        assert!(svc.list_vault_entries().is_empty());
        assert!(svc.load_vault_secret(&updated.id).unwrap().is_none());
    }

    #[test]
    fn wiki_workspace_project_and_sessions_stay_isolated_from_coding_lists() {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, rt.handle().clone(), registry()).unwrap();
        let wiki_dir = dir.path().join("my-wiki");
        svc.set_wiki_root(Some(wiki_dir.to_string_lossy().into_owned()))
            .unwrap();

        let wiki_proj = svc.ensure_wiki_project().unwrap();
        assert_eq!(wiki_proj.id, crate::wiki::WIKI_PROJECT_ID);
        assert!(
            svc.list_projects()
                .iter()
                .all(|p| p.id != crate::wiki::WIKI_PROJECT_ID)
        );
        assert!(svc.get_project(crate::wiki::WIKI_PROJECT_ID).is_some());

        let wiki_sess = svc
            .create_wiki_session(None, Some("测试知识库会话".into()))
            .unwrap();
        assert_eq!(wiki_sess.project_id, crate::wiki::WIKI_PROJECT_ID);
        assert!(
            svc.list_sessions(None)
                .iter()
                .all(|s| s.id != wiki_sess.id)
        );
        let wiki_sessions = svc.list_sessions(Some(crate::wiki::WIKI_PROJECT_ID));
        assert_eq!(wiki_sessions.len(), 1);
        assert_eq!(wiki_sessions[0].id, wiki_sess.id);
    }

    #[tokio::test]
    async fn switches_agent_in_place_preserving_threads_and_protecting_shared_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).unwrap();
        let mut settings = svc.agent_settings();
        settings.agents.get_mut(&AgentKind::Codex).unwrap().enabled = true;
        svc.save_agent_settings(settings).unwrap();
        let project = svc
            .add_project(
                "demo".into(),
                dir.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();

        let s1 = svc
            .create_session(&project.id, AgentKind::Agy, Some("主会话".into()), false, None, vec![])
            .await
            .unwrap();

        // Simulate Agy completing a turn with a persisted native thread ID
        svc.mutate_session(&s1.id, |snap| {
            snap.record.native_session_id = Some("agy-thread-1".into());
            let timeline = snap.timeline_mut();
            timeline.push(TimelineItem::UserMessage {
                id: "u1".into(),
                text: "设计方案".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
            timeline.push(TimelineItem::AssistantMessage {
                id: "a1".into(),
                text: "方案如下".into(),
                agent_kind: Some(AgentKind::Agy),
            });
        });
        svc.sync_active_agent_thread_progress(&s1.id);

        // Switch Agy -> Codex: Codex gets 1 inherited turn & fresh native_session_id
        let inherited = svc.switch_session_agent(&s1.id, AgentKind::Codex).unwrap();
        assert_eq!(inherited, 1);
        let snap = svc.session_snapshot(&s1.id).unwrap();
        assert_eq!(snap.record.agent_kind, AgentKind::Codex);
        assert_eq!(snap.record.native_session_id, None);
        assert!(matches!(
            snap.timeline.last(),
            Some(TimelineItem::AgentSwitched {
                from: AgentKind::Agy,
                to: AgentKind::Codex,
                inherited_turns: 1
            })
        ));

        // Simulate Codex completing a turn
        svc.mutate_session(&s1.id, |snap| {
            snap.record.native_session_id = Some("codex-thread-1".into());
            let timeline = snap.timeline_mut();
            timeline.push(TimelineItem::UserMessage {
                id: "u2".into(),
                text: "开始实现".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            });
            timeline.push(TimelineItem::AssistantMessage {
                id: "a2".into(),
                text: "已修改文件".into(),
                agent_kind: Some(AgentKind::Codex),
            });
        });
        svc.sync_active_agent_thread_progress(&s1.id);

        // Switch Codex -> Agy: Agy restores `agy-thread-1` and only inherits Codex's 1 incremental turn!
        let delta_turns = svc.switch_session_agent(&s1.id, AgentKind::Agy).unwrap();
        assert_eq!(delta_turns, 1);
        let snap_back = svc.session_snapshot(&s1.id).unwrap();
        assert_eq!(snap_back.record.agent_kind, AgentKind::Agy);
        assert_eq!(
            snap_back.record.native_session_id.as_deref(),
            Some("agy-thread-1")
        );

        // Shared worktree ref-counting check
        let wt_path = dir.path().join("wt-shared").to_string_lossy().into_owned();
        let w1 = svc
            .create_session_with_options(
                &project.id,
                AgentKind::Agy,
                None,
                true,
                None,
                vec![],
                worktree::WorktreeCreateOptions {
                    reuse_worktree: Some((wt_path.clone(), "feat/shared".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let w2 = svc
            .create_session_with_options(
                &project.id,
                AgentKind::Codex,
                None,
                true,
                None,
                vec![],
                worktree::WorktreeCreateOptions {
                    reuse_worktree: Some((wt_path.clone(), "feat/shared".into())),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(svc.worktree_shared_count(&w1.id), 2);
        let wts = svc.list_project_worktrees(&project.id);
        assert_eq!(wts.len(), 1);
        assert_eq!(wts[0].session_count, 2);
        svc.remove_session(&w1.id, true).await.unwrap();
        assert_eq!(svc.worktree_shared_count(&w2.id), 1);
    }

    #[tokio::test]
    async fn env_report_reuses_workspace_probe_cache_without_reprobing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open_in_memory().unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), registry()).unwrap();
        let project = svc
            .add_project(
                "demo".into(),
                dir.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();

        let mut cached = aio_agent::AgentReport::default();
        cached.health.installed = true;
        cached.health.version = Some("1.2.3".into());
        cached.health.binary_path = Some("/usr/local/bin/agy".into());
        cached.health.signed_in = Some(true);
        svc.seed_report_for_test(AgentKind::Agy, Some(project.id.clone()), cached);

        let via_env = svc.agent_report_for_env(AgentKind::Agy, &ExecutionEnv::Local);
        assert_eq!(via_env.health.version.as_deref(), Some("1.2.3"));
        assert_eq!(
            via_env.health.binary_path.as_deref(),
            Some("/usr/local/bin/agy")
        );

        // Non-forced env refresh must short-circuit and backfill `env_reports` without entering `probing`.
        svc.refresh_agent_for_env(AgentKind::Agy, ExecutionEnv::Local, false);
        let after = svc.agent_report_for_env(AgentKind::Agy, &ExecutionEnv::Local);
        assert!(!after.probing);
        assert_eq!(after.health.version.as_deref(), Some("1.2.3"));
    }
}
