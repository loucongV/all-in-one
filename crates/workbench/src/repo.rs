use crate::agents::AgentSettings;
use aio_agent::AgentKind;
use aio_platform::{Database, ExecutionEnv};
use anyhow::Result;
use rusqlite::params;
use std::collections::BTreeSet;

use crate::models::{ProjectRecord, SessionRecord, SessionStatus, TimelineItem, UiPrefs};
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
                "SELECT id, name, root_path, env_json, created_at, updated_at
                 FROM projects ORDER BY updated_at DESC",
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
                    created_at: row.get(4)?,
                    updated_at: row.get(5)?,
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
                "INSERT INTO projects (id, name, root_path, env_json, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   root_path = excluded.root_path,
                   env_json = excluded.env_json,
                   updated_at = excluded.updated_at",
                params![
                    project.id,
                    project.name,
                    project.root_path,
                    env_json,
                    project.created_at,
                    project.updated_at
                ],
            )?;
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
            created_at, updated_at, agent_kind";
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
            created_at, updated_at, agent_kind
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)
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
            agent_kind = excluded.agent_kind",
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
}
