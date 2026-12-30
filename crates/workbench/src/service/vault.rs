use std::path::PathBuf;
use std::sync::Arc;

use aio_agent::AgentKind;
use anyhow::{Context, Result, anyhow, bail, ensure};

use super::WorkbenchService;
use crate::models::{
    ProjectRecord, SessionRecord, SessionStatus, WorkbenchEvent,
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

        let record = self
            .mutate_vault_entries(|entries| {
                let live_existing = entries.iter().find(|e| e.id == entry_id);
                let rec = VaultEntry {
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
                    use_count: live_existing.map_or(0, |e| e.use_count),
                    last_used_at: live_existing.and_then(|e| e.last_used_at.clone()),
                    created_at: live_existing
                        .map_or_else(|| now.clone(), |e| e.created_at.clone()),
                    updated_at: now,
                };
                if let Some(slot) = entries.iter_mut().find(|e| e.id == entry_id) {
                    *slot = rec.clone();
                } else {
                    entries.push(rec.clone());
                }
                Ok(Some(rec))
            })?
            .expect("upsert always produces a record");
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(record)
    }

    /// Serializes vault persistence while keeping `vault_entries` read/write locks off SQLite I/O,
    /// commits the updated snapshot to memory only after SQLite succeeds, and skips disk I/O
    /// entirely when the mutation reports no change (`Ok(None)`).
    fn mutate_vault_entries<T>(
        &self,
        mutate: impl FnOnce(&mut Vec<VaultEntry>) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let _persist_guard = self
            .vault_persist_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut next = self
            .vault_entries
            .read()
            .map_err(|_| anyhow!("vault lock poisoned"))?
            .clone();
        let Some(output) = mutate(&mut next)? else {
            return Ok(None);
        };
        self.repo.save_vault_entries(&next)?;
        *self
            .vault_entries
            .write()
            .map_err(|_| anyhow!("vault lock poisoned"))? = next;
        Ok(Some(output))
    }

    pub fn delete_vault_entry(&self, entry_id: &str) -> Result<()> {
        self.vault_secrets.forget(entry_id)?;
        let changed = self.mutate_vault_entries(|entries| {
            let before = entries.len();
            entries.retain(|e| e.id != entry_id);
            Ok((entries.len() != before).then_some(()))
        })?;
        if changed.is_some() {
            let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        }
        Ok(())
    }

    pub fn toggle_vault_pin(&self, entry_id: &str) -> Result<bool> {
        let pinned = self
            .mutate_vault_entries(|entries| {
                let Some(entry) = entries.iter_mut().find(|e| e.id == entry_id) else {
                    bail!("知识库条目不存在");
                };
                entry.pinned = !entry.pinned;
                entry.updated_at = chrono::Utc::now().to_rfc3339();
                Ok(Some(entry.pinned))
            })?
            .expect("toggle_vault_pin returns Some on found entry");
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(pinned)
    }

    pub fn record_vault_use(&self, entry_id: &str) {
        let updated = self.mutate_vault_entries(|entries| {
            let Some(entry) = entries.iter_mut().find(|e| e.id == entry_id) else {
                return Ok(None);
            };
            entry.use_count = entry.use_count.saturating_add(1);
            entry.last_used_at = Some(chrono::Utc::now().to_rfc3339());
            Ok(Some(()))
        });
        if matches!(updated, Ok(Some(()))) {
            let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        }
    }

    /// Resolves the active local LLM Wiki directory (user-configured path or profile-isolated default).
    pub fn wiki_root(&self) -> PathBuf {
        if let Ok(cache) = self.wiki_root_cache.read()
            && let Some(cached) = cache.as_ref()
        {
            return cached.clone();
        }
        let resolved = super::resolve_wiki_root(self.load_ui_prefs().wiki_root.as_deref());
        if let Ok(mut cache) = self.wiki_root_cache.write()
            && cache.is_none()
        {
            *cache = Some(resolved.clone());
        }
        resolved
    }

    /// Updates the custom LLM Wiki root path (or resets to default when `None` / empty).
    pub fn set_wiki_root(&self, path: Option<String>) -> Result<PathBuf> {
        let mut prefs = self.load_ui_prefs();
        let cleaned = path
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let resolved = super::resolve_wiki_root(cleaned.as_deref());
        crate::wiki::ensure_wiki_layout(&resolved)?;
        prefs.wiki_root = cleaned;
        self.save_ui_prefs(&prefs);
        let _ = self.ensure_wiki_project();
        let _ = self.events_tx.send(WorkbenchEvent::VaultChanged);
        Ok(resolved)
    }

    /// Ensures the reserved internal Knowledge Base project (`WIKI_PROJECT_ID`) exists and points
    /// at the current `wiki_root` directory. Hidden from `list_projects()` so it never clutters
    /// regular coding projects while enabling 100% reuse of the main Agent session engine.
    pub fn ensure_wiki_project(&self) -> Result<ProjectRecord> {
        let real_root = self.wiki_root();
        crate::wiki::ensure_wiki_layout(&real_root)?;
        self.ensure_internal_project(crate::wiki::WIKI_PROJECT_ID, "AI 知识库", &real_root)
    }

    /// Creates a new Agent session pinned to the hidden Knowledge Base workspace (`WIKI_PROJECT_ID`).
    /// Synchronous because Knowledge Base sessions always operate directly on `wiki_root` without Git worktrees.
    pub fn create_wiki_session(
        self: &Arc<Self>,
        agent_kind: Option<AgentKind>,
        title: Option<String>,
    ) -> Result<SessionRecord> {
        let project = self.ensure_wiki_project()?;
        let kind = agent_kind.unwrap_or_else(|| self.preferred_enabled_agent());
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
            role_id: None,
            parent_iteration_session_id: None,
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
        self.register_new_session(record)
    }

    /// Captures a chat reply (with optional preceding user question and source metadata)
    /// into an immutable `raw/` Markdown source document after passing Secret-Lint.
    pub fn capture_reply_to_wiki_raw(
        &self,
        title: &str,
        source_project: Option<&str>,
        source_session_title: &str,
        agent_name: &str,
        question_context: Option<&str>,
        reply_markdown: &str,
    ) -> Result<String> {
        let root = self.wiki_root();
        let mut sections = Vec::new();
        let mut meta_lines = vec![
            format!("- 来源会话：{source_session_title}"),
            format!("- 来源智能体：{agent_name}"),
        ];
        if let Some(proj) = source_project.filter(|s| !s.trim().is_empty()) {
            meta_lines.insert(0, format!("- 来源项目：{proj}"));
        }
        sections.push(meta_lines.join("\n"));
        if let Some(q) = question_context.map(str::trim).filter(|s| !s.is_empty()) {
            sections.push(format!("## 提问上下文\n\n{q}"));
        }
        sections.push(format!("## 回复内容\n\n{}", reply_markdown.trim()));
        crate::wiki::create_raw_capture(&root, title, &sections.join("\n\n"))
    }
}
