use crate::agents::AgentSettings;
use aio_agent::AgentKind;
use aio_platform::{Database, ExecutionEnv};
use anyhow::Result;
use rusqlite::params;
use std::collections::BTreeSet;

use crate::models::{
    DailyTokenUsageRecord, ProjectRecord, SessionRecord, SessionStatus, TimelineItem, UiPrefs,
};
use crate::todo::{TodoItem, TodoPriority, TodoStatus};
use crate::vault::VaultEntry;

const SETTINGS_KEY: &str = "workbench.agents";
const SSH_GROUPS_KEY: &str = "workbench.ssh_groups";
const SSH_HOSTS_KEY: &str = "workbench.ssh_hosts";
const UI_PREFS_KEY: &str = "workbench.ui_prefs";
const VAULT_ENTRIES_KEY: &str = "workbench.vault_entries";
const REMOTE_WEIXIN_CONFIG_KEY: &str = "workbench.remote_weixin";

pub struct WorkbenchRepo {
    db: Database,
}

impl WorkbenchRepo {
    pub fn new(db: Database) -> Self {
        Self { db }
    }

    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Marks any stale in-flight sessions from a prior crash as `Interrupted` on startup.
    pub fn recover_stale_running_sessions(&self) -> Result<usize> {
        let now = chrono::Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            let affected = conn.execute(
                "UPDATE sessions
                 SET status = 'interrupted',
                     last_error = COALESCE(last_error, '上次应用异常退出，可基于原会话续接'),
                     updated_at = ?1
                 WHERE status IN ('connecting', 'running', 'waiting_permission')",
                params![now],
            )?;
            Ok(affected)
        })
    }

    pub fn list_projects(&self) -> Result<Vec<ProjectRecord>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, root_path, env_json, sort_order, default_workflow_id, created_at, updated_at
                 FROM projects ORDER BY sort_order ASC, updated_at DESC, id ASC",
            )?;
            let rows = stmt.query_map([], |row| {
                let env_json: String = row.get(3)?;
                let env: ExecutionEnv = serde_json::from_str(&env_json).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?;
                Ok(ProjectRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    root_path: row.get(2)?,
                    env,
                    sort_order: row.get(4)?,
                    default_workflow_id: row.get(5)?,
                    created_at: row.get(6)?,
                    updated_at: row.get(7)?,
                })
            })?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item?);
            }
            Ok(out)
        })
    }

    pub fn upsert_project(&self, project: &ProjectRecord) -> Result<()> {
        let env_json = serde_json::to_string(&project.env)?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO projects (id, name, root_path, env_json, sort_order, default_workflow_id, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   root_path = excluded.root_path,
                   env_json = excluded.env_json,
                   sort_order = excluded.sort_order,
                   default_workflow_id = excluded.default_workflow_id,
                   updated_at = excluded.updated_at",
                params![
                    project.id,
                    project.name,
                    project.root_path,
                    env_json,
                    project.sort_order,
                    project.default_workflow_id,
                    project.created_at,
                    project.updated_at
                ],
            )?;
            Ok(())
        })
    }

    pub fn update_project_default_workflow(
        &self,
        project_id: &str,
        workflow_id: Option<&str>,
    ) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE projects SET default_workflow_id = ?1, updated_at = ?2 WHERE id = ?3",
                params![workflow_id, now, project_id],
            )?;
            Ok(())
        })
    }

    /// Atomically persists custom display order for the given `(project_id, sort_order)` pairs
    /// without altering each project's `updated_at` timestamp.
    pub fn update_project_orders(&self, orders: &[(String, i64)]) -> Result<()> {
        if orders.is_empty() {
            return Ok(());
        }
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            {
                let mut stmt = tx.prepare("UPDATE projects SET sort_order = ?1 WHERE id = ?2")?;
                for (project_id, sort_order) in orders {
                    stmt.execute(params![sort_order, project_id])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn delete_project(&self, project_id: &str) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM projects WHERE id = ?1", params![project_id])?;
            Ok(())
        })
    }

    pub fn list_sessions(&self, project_id: Option<&str>) -> Result<Vec<SessionRecord>> {
        const SESSION_COLUMNS: &str = "id, project_id, native_session_id, title, cwd, worktree_branch, status,
            model_id, thought_level, mode_id, context_used, context_size,
            total_input_tokens, total_output_tokens, total_thought_tokens,
            total_cached_tokens, last_error, pinned, archived, title_locked,
            created_at, updated_at, agent_kind, role_id, parent_iteration_session_id";
        self.db.with_conn(|conn| {
            let sql = if project_id.is_some() {
                format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions WHERE project_id = ?1 ORDER BY pinned DESC, updated_at DESC"
                )
            } else {
                format!(
                    "SELECT {SESSION_COLUMNS} FROM sessions ORDER BY pinned DESC, updated_at DESC"
                )
            };
            let mut stmt = conn.prepare(&sql)?;
            let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<SessionRecord> {
                let status_str: String = row.get(6)?;
                let agent_raw: String = row.get(22)?;
                let agent_kind = AgentKind::from_id(&agent_raw).ok_or_else(|| {
                    rusqlite::Error::FromSqlConversionFailure(
                        22,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("unknown agent_kind: {agent_raw}"),
                        )),
                    )
                })?;
                Ok(SessionRecord {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    native_session_id: row.get(2)?,
                    title: row.get(3)?,
                    cwd: row.get(4)?,
                    worktree_branch: row.get(5)?,
                    status: SessionStatus::from_db(&status_str),
                    model_id: row.get(7)?,
                    thought_level: row.get(8)?,
                    mode_id: row.get(9)?,
                    role_id: row.get(23)?,
                    parent_iteration_session_id: row.get(24)?,
                    context_used: row.get::<_, i64>(10)?.max(0) as u64,
                    context_size: row.get::<_, i64>(11)?.max(0) as u64,
                    total_input_tokens: row.get::<_, i64>(12)?.max(0) as u64,
                    total_output_tokens: row.get::<_, i64>(13)?.max(0) as u64,
                    total_thought_tokens: row.get::<_, i64>(14)?.max(0) as u64,
                    total_cached_tokens: row.get::<_, i64>(15)?.max(0) as u64,
                    last_error: row.get(16)?,
                    pinned: row.get::<_, i64>(17)? != 0,
                    archived: row.get::<_, i64>(18)? != 0,
                    title_locked: row.get::<_, i64>(19)? != 0,
                    created_at: row.get(20)?,
                    updated_at: row.get(21)?,
                    agent_kind,
                })
            };
            let mut out = Vec::new();
            if let Some(pid) = project_id {
                for row in stmt.query_map(params![pid], map_row)? {
                    out.push(row?);
                }
            } else {
                for row in stmt.query_map([], map_row)? {
                    out.push(row?);
                }
            }
            Ok(out)
        })
    }

    pub fn upsert_session(&self, session: &SessionRecord) -> Result<()> {
        self.db
            .with_conn(|conn| upsert_session_on_conn(conn, session))
    }

    pub fn list_iterations(&self) -> Result<Vec<crate::iteration::IterationState>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT session_id, template_id, goal, status, active_stage_index, stages_json,
                        artifacts_dir, created_at, updated_at
                 FROM iterations
                 ORDER BY updated_at DESC",
            )?;
            let mut out = Vec::new();
            let rows = stmt.query_map([], |row| {
                let status_raw: String = row.get(3)?;
                let stages_json: String = row.get(5)?;
                let decoded =
                    crate::iteration::decode_iteration_stages_blob(&stages_json).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            5,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?;
                Ok(crate::iteration::IterationState {
                    session_id: row.get(0)?,
                    template_id: row.get(1)?,
                    goal: row.get(2)?,
                    status: crate::iteration::IterationStatus::from_db(&status_raw),
                    active_stage_index: row.get::<_, i64>(4)?.max(0) as usize,
                    round: decoded.round,
                    loop_enabled: decoded.loop_enabled,
                    next_round_entry_stage_id: decoded.next_round_entry_stage_id,
                    round_history: decoded.round_history,
                    stages: decoded.stages,
                    artifacts_dir: row.get(6)?,
                    created_at: row.get(7)?,
                    updated_at: row.get(8)?,
                })
            })?;
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    pub fn upsert_iteration(&self, iter: &crate::iteration::IterationState) -> Result<()> {
        let stages_json = crate::iteration::encode_iteration_stages_blob(iter)?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO iterations (
                    session_id, template_id, goal, status, active_stage_index, stages_json,
                    artifacts_dir, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                ON CONFLICT(session_id) DO UPDATE SET
                    template_id = excluded.template_id,
                    goal = excluded.goal,
                    status = excluded.status,
                    active_stage_index = excluded.active_stage_index,
                    stages_json = excluded.stages_json,
                    artifacts_dir = excluded.artifacts_dir,
                    updated_at = excluded.updated_at",
                params![
                    iter.session_id,
                    iter.template_id,
                    iter.goal,
                    iter.status.as_str(),
                    iter.active_stage_index as i64,
                    stages_json,
                    iter.artifacts_dir,
                    iter.created_at,
                    iter.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_iteration(&self, session_id: &str) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute(
                "DELETE FROM iterations WHERE session_id = ?1",
                params![session_id],
            )?;
            Ok(())
        })
    }

    /// Atomically persists the `sessions` metadata row and, when `timeline_items` is `Some`,
    /// replaces `session_events` inside the same SQLite transaction.
    pub fn persist_session_atomic<T: AsRef<TimelineItem>>(
        &self,
        session: &SessionRecord,
        timeline_items: Option<&[T]>,
    ) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        // Pre-serialize JSON outside the global SQLite connection lock so concurrent reads/writes
        // are never stalled on serde CPU work during long-session persistence.
        let payloads: Option<Vec<String>> = match timeline_items {
            Some(items) => Some(
                items
                    .iter()
                    .map(|item| serde_json::to_string(item.as_ref()))
                    .collect::<std::result::Result<_, _>>()?,
            ),
            None => None,
        };
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            upsert_session_on_conn(&tx, session)?;
            if let Some(payloads) = &payloads {
                tx.execute(
                    "DELETE FROM session_events WHERE session_id = ?1",
                    params![session.id],
                )?;
                let mut stmt = tx.prepare(
                    "INSERT INTO session_events (session_id, kind, payload_json, created_at)
                     VALUES (?1, 'timeline_item', ?2, ?3)",
                )?;
                for payload in payloads {
                    stmt.execute(params![session.id, payload, now])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn delete_session(&self, session_id: &str) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute("DELETE FROM sessions WHERE id = ?1", params![session_id])?;
            Ok(())
        })
    }

    pub fn replace_timeline<T: AsRef<TimelineItem>>(
        &self,
        session_id: &str,
        items: &[T],
    ) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        let payloads: Vec<String> = items
            .iter()
            .map(|item| serde_json::to_string(item.as_ref()))
            .collect::<std::result::Result<_, _>>()?;
        self.db.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM session_events WHERE session_id = ?1",
                params![session_id],
            )?;
            {
                let mut stmt = tx.prepare(
                    "INSERT INTO session_events (session_id, kind, payload_json, created_at)
                     VALUES (?1, 'timeline_item', ?2, ?3)",
                )?;
                for payload in &payloads {
                    stmt.execute(params![session_id, payload, now])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn load_timeline(&self, session_id: &str) -> Result<Vec<TimelineItem>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT payload_json FROM session_events
                 WHERE session_id = ?1 AND kind = 'timeline_item'
                 ORDER BY seq ASC",
            )?;
            let rows = stmt.query_map(params![session_id], |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for raw in rows {
                let json = raw?;
                match serde_json::from_str::<TimelineItem>(&json) {
                    Ok(item) => out.push(item),
                    Err(err) => {
                        tracing::warn!(%err, session_id, "skipping malformed timeline_item row");
                    }
                }
            }
            Ok(out)
        })
    }

    pub fn load_agent_settings(&self) -> Result<AgentSettings> {
        match self.db.get_kv(SETTINGS_KEY)? {
            Some(raw) => {
                let mut settings: AgentSettings = serde_json::from_str(&raw)?;
                settings.backfill_missing_agents();
                Ok(settings)
            }
            None => Ok(AgentSettings::default()),
        }
    }

    pub fn save_agent_settings(&self, settings: &AgentSettings) -> Result<()> {
        self.db
            .set_kv(SETTINGS_KEY, &serde_json::to_string(settings)?)
    }

    pub(crate) fn native_archive(&self, id: &str) -> Result<bool> {
        Ok(self
            .db
            .get_kv(&format!("session.native_archive.{id}"))?
            .as_deref()
            == Some("true"))
    }

    pub(crate) fn mark_native_archive(&self, id: &str, archived: bool) -> Result<()> {
        self.db.set_kv(
            &format!("session.native_archive.{id}"),
            if archived { "true" } else { "false" },
        )
    }

    pub fn load_hosts(&self) -> Result<Vec<aio_platform::ssh::Host>> {
        let Some(json) = self.db.get_kv(SSH_HOSTS_KEY)? else {
            return Ok(Vec::new());
        };
        let hosts: Vec<aio_platform::ssh::Host> = serde_json::from_str(&json)?;
        validate_hosts(&hosts)?;
        Ok(hosts)
    }

    pub fn save_hosts(&self, hosts: &[aio_platform::ssh::Host]) -> Result<()> {
        validate_hosts(hosts)?;
        self.db
            .set_kv(SSH_HOSTS_KEY, &serde_json::to_string(hosts)?)
    }

    pub fn load_host_library(&self) -> Result<(Vec<aio_platform::ssh::Host>, BTreeSet<String>)> {
        let hosts = self.load_hosts()?;
        let mut groups: BTreeSet<String> = match self.db.get_kv(SSH_GROUPS_KEY)? {
            Some(json) => serde_json::from_str(&json)?,
            None => BTreeSet::new(),
        };
        // 已有主机只在 group 字段保存分组。独立目录还保留暂时没有主机的分组。
        groups.extend(
            hosts
                .iter()
                .filter(|h| !h.group.is_empty())
                .map(|h| h.group.clone()),
        );
        anyhow::ensure!(!groups.contains(""), "主机分组名称不能为空");
        Ok((hosts, groups))
    }

    pub fn save_host_library(
        &self,
        hosts: &[aio_platform::ssh::Host],
        groups: &BTreeSet<String>,
    ) -> Result<()> {
        validate_hosts(hosts)?;
        anyhow::ensure!(!groups.contains(""), "主机分组名称不能为空");
        anyhow::ensure!(
            hosts
                .iter()
                .all(|h| h.group.is_empty() || groups.contains(&h.group)),
            "主机所属分组不存在"
        );
        // 改名和解散分组同时影响目录和主机，任一写入失败都要保留原状态。
        self.db.set_kvs(&[
            (SSH_HOSTS_KEY, &serde_json::to_string(hosts)?),
            (SSH_GROUPS_KEY, &serde_json::to_string(groups)?),
        ])
    }

    pub fn load_ui_prefs(&self) -> UiPrefs {
        match self.db.get_kv(UI_PREFS_KEY) {
            Ok(Some(raw)) => match serde_json::from_str(&raw) {
                Ok(prefs) => prefs,
                Err(err) => {
                    tracing::warn!(%err, "failed to deserialize ui_prefs, falling back to default");
                    UiPrefs::default()
                }
            },
            Ok(None) => UiPrefs::default(),
            Err(err) => {
                tracing::warn!(%err, "failed to read ui_prefs from sqlite");
                UiPrefs::default()
            }
        }
    }

    pub fn save_ui_prefs(&self, prefs: &UiPrefs) -> Result<()> {
        let json = serde_json::to_string(prefs)?;
        self.db.set_kv(UI_PREFS_KEY, &json)
    }

    pub fn load_weixin_remote_config(&self) -> crate::remote::WeixinRemoteConfig {
        match self.db.get_kv(REMOTE_WEIXIN_CONFIG_KEY) {
            Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or_default(),
            _ => crate::remote::WeixinRemoteConfig::default(),
        }
    }

    pub fn save_weixin_remote_config(
        &self,
        cfg: &crate::remote::WeixinRemoteConfig,
    ) -> Result<()> {
        let json = serde_json::to_string(cfg)?;
        self.db.set_kv(REMOTE_WEIXIN_CONFIG_KEY, &json)
    }

    pub fn load_session_agent_threads(
        &self,
    ) -> Result<
        std::collections::HashMap<
            String,
            std::collections::HashMap<AgentKind, crate::AgentThreadState>,
        >,
    > {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT session_id, agent_kind, native_session_id, synced_timeline_len
                 FROM session_agent_threads",
            )?;
            let mut out: std::collections::HashMap<
                String,
                std::collections::HashMap<AgentKind, crate::AgentThreadState>,
            > = std::collections::HashMap::new();
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?.max(0) as usize,
                ))
            })?;
            for row in rows {
                let (sid, kind_raw, native_session_id, synced_timeline_len) = row?;
                let Some(kind) = AgentKind::from_id(&kind_raw) else {
                    tracing::warn!(session_id = %sid, agent_kind = %kind_raw, "skipping unknown agent_kind in session_agent_threads");
                    continue;
                };
                out.entry(sid).or_default().insert(
                    kind,
                    crate::AgentThreadState {
                        native_session_id,
                        synced_timeline_len,
                    },
                );
            }
            Ok(out)
        })
    }

    pub fn upsert_session_agent_thread(
        &self,
        session_id: &str,
        agent_kind: AgentKind,
        state: &crate::AgentThreadState,
    ) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO session_agent_threads
                    (session_id, agent_kind, native_session_id, synced_timeline_len)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id, agent_kind) DO UPDATE SET
                    native_session_id = excluded.native_session_id,
                    synced_timeline_len = excluded.synced_timeline_len",
                params![
                    session_id,
                    agent_kind.id(),
                    state.native_session_id,
                    state.synced_timeline_len as i64,
                ],
            )?;
            Ok(())
        })
    }

    pub fn load_session_ref_summaries(
        &self,
    ) -> Result<std::collections::HashMap<String, crate::CachedSessionSummary>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT session_id, timeline_len, summary, updated_at
                 FROM session_ref_summaries",
            )?;
            let mut out = std::collections::HashMap::new();
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    crate::CachedSessionSummary {
                        timeline_len: row.get::<_, i64>(1)?.max(0) as usize,
                        summary: row.get::<_, String>(2)?,
                        updated_at: row.get::<_, String>(3)?,
                    },
                ))
            })?;
            for row in rows {
                let (sid, cached) = row?;
                out.insert(sid, cached);
            }
            Ok(out)
        })
    }

    pub fn upsert_session_ref_summary(
        &self,
        session_id: &str,
        cached: &crate::CachedSessionSummary,
    ) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO session_ref_summaries
                    (session_id, timeline_len, summary, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                    timeline_len = excluded.timeline_len,
                    summary = excluded.summary,
                    updated_at = excluded.updated_at",
                params![
                    session_id,
                    cached.timeline_len as i64,
                    cached.summary,
                    cached.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_session_ref_summary(&self, session_id: &str) -> Result<()> {
        self.db.with_conn(|conn| {
            conn.execute(
                "DELETE FROM session_ref_summaries WHERE session_id = ?1",
                params![session_id],
            )?;
            Ok(())
        })
    }

    pub fn load_vault_entries(&self) -> Result<Vec<VaultEntry>> {
        let Some(json) = self.db.get_kv(VAULT_ENTRIES_KEY)? else {
            return Ok(Vec::new());
        };
        let entries: Vec<VaultEntry> = serde_json::from_str(&json)?;
        Ok(entries)
    }

    pub fn save_vault_entries(&self, entries: &[VaultEntry]) -> Result<()> {
        let json = serde_json::to_string(entries)?;
        self.db.set_kv(VAULT_ENTRIES_KEY, &json)
    }

    pub fn list_todos(&self) -> Result<Vec<TodoItem>> {
        self.db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, project_id, title, detail, status, priority, tags_json,
                        source_session_id, linked_session_id, related_files_json,
                        created_at, updated_at
                 FROM todo_items
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt.query_map([], |row| {
                let status_str: String = row.get(4)?;
                let priority_str: String = row.get(5)?;
                let tags_json: String = row.get(6)?;
                let files_json: String = row.get(9)?;
                let status = TodoStatus::parse_strict(&status_str).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        4,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())),
                    )
                })?;
                let priority = TodoPriority::parse_strict(&priority_str).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        5,
                        rusqlite::types::Type::Text,
                        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())),
                    )
                })?;
                Ok(TodoItem {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    title: row.get(2)?,
                    detail: row.get(3)?,
                    status,
                    priority,
                    tags: serde_json::from_str(&tags_json).unwrap_or_default(),
                    source_session_id: row.get(7)?,
                    linked_session_id: row.get(8)?,
                    related_files: serde_json::from_str(&files_json).unwrap_or_default(),
                    created_at: row.get(10)?,
                    updated_at: row.get(11)?,
                })
            })?;
            let mut out = Vec::new();
            for item in rows {
                out.push(item?);
            }
            Ok(out)
        })
    }

    pub fn upsert_todo(&self, item: &TodoItem) -> Result<()> {
        let tags_json = serde_json::to_string(&item.tags)?;
        let files_json = serde_json::to_string(&item.related_files)?;
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO todo_items (
                    id, project_id, title, detail, status, priority, tags_json,
                    source_session_id, linked_session_id, related_files_json,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                    project_id = excluded.project_id,
                    title = excluded.title,
                    detail = excluded.detail,
                    status = excluded.status,
                    priority = excluded.priority,
                    tags_json = excluded.tags_json,
                    source_session_id = excluded.source_session_id,
                    linked_session_id = excluded.linked_session_id,
                    related_files_json = excluded.related_files_json,
                    updated_at = excluded.updated_at",
                params![
                    item.id,
                    item.project_id,
                    item.title,
                    item.detail,
                    item.status.as_str(),
                    item.priority.as_str(),
                    tags_json,
                    item.source_session_id,
                    item.linked_session_id,
                    files_json,
                    item.created_at,
                    item.updated_at,
                ],
            )?;
            Ok(())
        })
    }

    pub fn delete_todo(&self, id: &str) -> Result<bool> {
        self.db.with_conn(|conn| {
            let affected = conn.execute("DELETE FROM todo_items WHERE id = ?1", params![id])?;
            Ok(affected > 0)
        })
    }

    pub fn record_daily_token_usage(
        &self,
        local_date: &str,
        agent_kind: AgentKind,
        usage: &aio_agent::TurnUsage,
    ) -> Result<()> {
        anyhow::ensure!(
            local_date.len() == 10
                && chrono::NaiveDate::parse_from_str(local_date, "%Y-%m-%d").is_ok(),
            "local_date 必须为有效的 YYYY-MM-DD 日期"
        );
        if usage.input_tokens == 0
            && usage.output_tokens == 0
            && usage.thought_tokens == 0
            && usage.cached_read_tokens == 0
        {
            return Ok(());
        }
        let clamp_i64 = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        let now = chrono::Utc::now().to_rfc3339();
        self.db.with_conn(|conn| {
            conn.execute(
                "INSERT INTO token_usage_daily (
                    local_date, agent_kind, input_tokens, output_tokens, thought_tokens,
                    cached_tokens, turns, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)
                 ON CONFLICT(local_date, agent_kind) DO UPDATE SET
                    input_tokens = CASE
                        WHEN input_tokens > 9223372036854775807 - excluded.input_tokens
                        THEN 9223372036854775807
                        ELSE input_tokens + excluded.input_tokens
                    END,
                    output_tokens = CASE
                        WHEN output_tokens > 9223372036854775807 - excluded.output_tokens
                        THEN 9223372036854775807
                        ELSE output_tokens + excluded.output_tokens
                    END,
                    thought_tokens = CASE
                        WHEN thought_tokens > 9223372036854775807 - excluded.thought_tokens
                        THEN 9223372036854775807
                        ELSE thought_tokens + excluded.thought_tokens
                    END,
                    cached_tokens = CASE
                        WHEN cached_tokens > 9223372036854775807 - excluded.cached_tokens
                        THEN 9223372036854775807
                        ELSE cached_tokens + excluded.cached_tokens
                    END,
                    turns = CASE
                        WHEN turns >= 9223372036854775807 THEN 9223372036854775807
                        ELSE turns + 1
                    END,
                    updated_at = excluded.updated_at",
                params![
                    local_date,
                    agent_kind.id(),
                    clamp_i64(usage.input_tokens),
                    clamp_i64(usage.output_tokens),
                    clamp_i64(usage.thought_tokens),
                    clamp_i64(usage.cached_read_tokens),
                    now,
                ],
            )?;
            Ok(())
        })
    }

    pub fn list_daily_token_usage(
        &self,
        agent_kind: Option<AgentKind>,
    ) -> Result<Vec<DailyTokenUsageRecord>> {
        self.db.with_conn(|conn| {
            let mut out = Vec::new();
            let mut push_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<()> {
                let kind_str: String = row.get(1)?;
                if let Some(kind) = AgentKind::from_id(&kind_str) {
                    out.push(DailyTokenUsageRecord {
                        local_date: row.get(0)?,
                        agent_kind: kind,
                        input_tokens: row.get::<_, i64>(2)?.max(0) as u64,
                        output_tokens: row.get::<_, i64>(3)?.max(0) as u64,
                        thought_tokens: row.get::<_, i64>(4)?.max(0) as u64,
                        cached_tokens: row.get::<_, i64>(5)?.max(0) as u64,
                        turns: row.get::<_, i64>(6)?.max(0) as u64,
                    });
                }
                Ok(())
            };
            if let Some(kind) = agent_kind {
                let mut stmt = conn.prepare(
                    "SELECT local_date, agent_kind, input_tokens, output_tokens, thought_tokens,
                            cached_tokens, turns
                     FROM token_usage_daily
                     WHERE agent_kind = ?1
                     ORDER BY local_date ASC",
                )?;
                let mut rows = stmt.query(params![kind.id()])?;
                while let Some(row) = rows.next()? {
                    push_row(row)?;
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT local_date, agent_kind, input_tokens, output_tokens, thought_tokens,
                            cached_tokens, turns
                     FROM token_usage_daily
                     ORDER BY local_date ASC, agent_kind ASC",
                )?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    push_row(row)?;
                }
            }
            Ok(out)
        })
    }
}

fn validate_hosts(hosts: &[aio_platform::ssh::Host]) -> Result<()> {
    let mut ids = std::collections::HashSet::new();
    for host in hosts {
        host.validate()?;
        anyhow::ensure!(ids.insert(host.id), "SSH 主机 ID 重复");
    }
    Ok(())
}

fn upsert_session_on_conn(
    conn: &rusqlite::Connection,
    session: &SessionRecord,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sessions (
            id, project_id, native_session_id, title, cwd, worktree_branch, status,
            model_id, thought_level, mode_id, context_used, context_size,
            total_input_tokens, total_output_tokens, total_thought_tokens,
            total_cached_tokens, last_error, pinned, archived, title_locked,
            created_at, updated_at, agent_kind, role_id, parent_iteration_session_id
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)
        ON CONFLICT(id) DO UPDATE SET
            native_session_id = excluded.native_session_id,
            title = excluded.title,
            cwd = excluded.cwd,
            worktree_branch = excluded.worktree_branch,
            status = excluded.status,
            model_id = excluded.model_id,
            thought_level = excluded.thought_level,
            mode_id = excluded.mode_id,
            context_used = excluded.context_used,
            context_size = excluded.context_size,
            total_input_tokens = excluded.total_input_tokens,
            total_output_tokens = excluded.total_output_tokens,
            total_thought_tokens = excluded.total_thought_tokens,
            total_cached_tokens = excluded.total_cached_tokens,
            last_error = excluded.last_error,
            pinned = excluded.pinned,
            archived = excluded.archived,
            title_locked = excluded.title_locked,
            updated_at = excluded.updated_at,
            agent_kind = excluded.agent_kind,
            role_id = excluded.role_id,
            parent_iteration_session_id = excluded.parent_iteration_session_id",
        params![
            session.id,
            session.project_id,
            session.native_session_id,
            session.title,
            session.cwd,
            session.worktree_branch,
            session.status.as_str(),
            session.model_id,
            session.thought_level,
            session.mode_id,
            session.context_used as i64,
            session.context_size as i64,
            session.total_input_tokens as i64,
            session.total_output_tokens as i64,
            session.total_thought_tokens as i64,
            session.total_cached_tokens as i64,
            session.last_error,
            i64::from(session.pinned),
            i64::from(session.archived),
            i64::from(session.title_locked),
            session.created_at,
            session.updated_at,
            session.agent_kind.id(),
            session.role_id,
            session.parent_iteration_session_id,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use aio_platform::ssh::{Auth, Host};

    #[test]
    fn group_catalog_keeps_empty_groups_and_rolls_back_both_writes_on_failure() {
        let db = Database::open_in_memory().unwrap();
        let repo = WorkbenchRepo::new(db.clone());
        let host = Host {
            name: "server".into(),
            address: "example.test".into(),
            group: "ops".into(),
            ..Host::default()
        };
        repo.save_hosts(std::slice::from_ref(&host)).unwrap();
        let (hosts, mut groups) = repo.load_host_library().unwrap();
        assert_eq!(groups, BTreeSet::from(["ops".into()]));
        groups.insert("empty".into());
        repo.save_host_library(&hosts, &groups).unwrap();
        assert_eq!(
            repo.load_host_library().unwrap(),
            (hosts.clone(), groups.clone())
        );

        db.with_conn(|conn| {
            conn.execute_batch(
                "CREATE TRIGGER fail_group_write BEFORE UPDATE ON app_kv
                WHEN new.key = 'workbench.ssh_groups'
                BEGIN SELECT RAISE(ABORT, 'group write failed'); END;",
            )?;
            Ok(())
        })
        .unwrap();
        let mut renamed = host.clone();
        renamed.group = "staging".into();
        let updated = BTreeSet::from(["staging".into(), "empty".into()]);
        assert!(repo.save_host_library(&[renamed], &updated).is_err());
        assert_eq!(repo.load_host_library().unwrap(), (hosts, groups));
    }

    #[test]
    fn legacy_host_links_are_ignored_without_rewriting_the_library_on_load() {
        let db = Database::open_in_memory().unwrap();
        let repo = WorkbenchRepo::new(db.clone());
        let host = Host {
            name: "api".into(),
            address: "example.test".into(),
            auth: Auth::Password,
            user: "demo".into(),
            group: "ops".into(),
            tags: vec!["api".into()],
            credential: Some(uuid::Uuid::new_v4()),
            ..Host::default()
        };
        let mut old = serde_json::json!([host]);
        old[0]["projects"] = serde_json::json!(["a", "b"]);
        let original = old.to_string();
        db.set_kv(SSH_HOSTS_KEY, &original).unwrap();

        let (hosts, groups) = repo.load_host_library().unwrap();
        assert_eq!(hosts, [host]);
        assert_eq!(groups, BTreeSet::from(["ops".into()]));
        assert_eq!(db.get_kv(SSH_HOSTS_KEY).unwrap(), Some(original));

        repo.save_host_library(&hosts, &groups).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&db.get_kv(SSH_HOSTS_KEY).unwrap().unwrap()).unwrap();
        assert!(saved[0].get("projects").is_none());
        assert_eq!(repo.load_host_library().unwrap(), (hosts, groups));
    }

    #[test]
    fn host_library_roundtrips_references_and_rejects_invalid_replacement() {
        let db = Database::open_in_memory().unwrap();
        let repo = WorkbenchRepo::new(db.clone());
        let host = Host {
            name: "test".into(),
            address: "example.test".into(),
            auth: Auth::Password,
            user: "test".into(),
            credential: Some(uuid::Uuid::new_v4()),
            ..Host::default()
        };
        repo.save_hosts(std::slice::from_ref(&host)).unwrap();
        let persisted = db.get_kv(SSH_HOSTS_KEY).unwrap().unwrap();
        let json: serde_json::Value = serde_json::from_str(&persisted).unwrap();
        assert_eq!(json[0]["credential"], host.credential.unwrap().to_string());
        for key in ["secret", "password", "passphrase", "private_key"] {
            assert!(json[0].get(key).is_none());
        }
        assert!(repo.save_hosts(&[Host::default()]).is_err());
        assert!(repo.save_hosts(&[host.clone(), host.clone()]).is_err());
        assert_eq!(repo.load_hosts().unwrap(), vec![host]);
        repo.save_hosts(&[]).unwrap();
        assert!(repo.load_hosts().unwrap().is_empty());
        db.set_kv(SSH_HOSTS_KEY, "[{}]").unwrap();
        assert!(repo.load_hosts().is_err());
    }

    #[test]
    fn daily_token_usage_accumulates_per_day_and_agent_independently() {
        let db = Database::open_in_memory().unwrap();
        let repo = WorkbenchRepo::new(db);
        let u1 = aio_agent::TurnUsage {
            input_tokens: 1_000,
            output_tokens: 200,
            cached_read_tokens: 500,
            cached_write_tokens: 0,
            thought_tokens: 50,
            total_tokens: 1_250,
        };
        let u2 = aio_agent::TurnUsage {
            input_tokens: 3_000,
            output_tokens: 400,
            cached_read_tokens: 0,
            cached_write_tokens: 0,
            thought_tokens: 100,
            total_tokens: 3_500,
        };
        repo.record_daily_token_usage("2026-12-27", AgentKind::Agy, &u1)
            .unwrap();
        repo.record_daily_token_usage("2026-12-27", AgentKind::Agy, &u2)
            .unwrap();
        repo.record_daily_token_usage("2026-12-28", AgentKind::Agy, &u1)
            .unwrap();
        repo.record_daily_token_usage("2026-12-27", AgentKind::Codex, &u2)
            .unwrap();

        let agy = repo.list_daily_token_usage(Some(AgentKind::Agy)).unwrap();
        assert_eq!(agy.len(), 2);
        assert_eq!(agy[0].local_date, "2026-12-27");
        assert_eq!(agy[0].input_tokens, 4_000);
        assert_eq!(agy[0].output_tokens, 600);
        assert_eq!(agy[0].thought_tokens, 150);
        assert_eq!(agy[0].cached_tokens, 500);
        assert_eq!(agy[0].turns, 2);
        assert_eq!(agy[1].local_date, "2026-12-28");
        assert_eq!(agy[1].turns, 1);

        let codex = repo.list_daily_token_usage(Some(AgentKind::Codex)).unwrap();
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].input_tokens, 3_000);
    }
}
