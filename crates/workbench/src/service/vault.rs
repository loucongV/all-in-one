use std::path::PathBuf;
use std::sync::Arc;

use aio_agent::{AgentKind, SessionConfigState};
use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, anyhow, bail, ensure};

use super::WorkbenchService;
use crate::models::{
    ProjectRecord, SessionRecord, SessionStatus, SessionViewSnapshot, WorkbenchEvent,
};
use crate::vault::{VaultEntry, VaultEntryDraft, VaultEntryKind, VaultSecretPayload};

impl WorkbenchService {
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
                generation_speed: crate::models::GenerationSpeed::default(),
            },
        );
        self.persisted_timeline_revisions
            .lock()
            .unwrap()
            .insert(record.id.clone(), 0);
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(record)
    }
}
