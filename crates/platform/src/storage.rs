use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const SCHEMA_VERSION: i32 = 5;

/// Single-writer SQLite wrapper (WAL mode) shared across workspace crates.
/// Each domain owns its tables; cross-domain access flows through public APIs.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let dir = crate::profile::app_data_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create data dir '{}'", dir.display()))?;
        Self::open(&dir.join("aio.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create db parent '{}'", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db '{}'", path.display()))?;
        configure_and_migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("failed to open in-memory sqlite db")?;
        configure_and_migrate(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: PathBuf::from(":memory:"),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let guard = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("sqlite mutex poisoned"))?;
        f(&guard)
    }

    pub fn with_conn_mut<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("sqlite mutex poisoned"))?;
        f(&mut guard)
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<String>> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT value_json FROM app_kv WHERE key = ?1")?;
            let mut rows = stmt.query(params![key])?;
            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
    }

    pub fn set_kv(&self, key: &str, value_json: &str) -> Result<()> {
        self.set_kvs(&[(key, value_json)])
    }

    pub fn set_kvs(&self, entries: &[(&str, &str)]) -> Result<()> {
        let now = chrono::Utc::now().to_rfc3339();
        self.with_conn_mut(|conn| {
            let tx = conn.transaction()?;
            for (key, json) in entries {
                tx.execute(
                    "INSERT INTO app_kv (key, value_json, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at",
                    params![key, json, now],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }
}

fn configure_and_migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        ",
    )?;

    let current: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current < 1 {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                env_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                native_session_id TEXT,
                title TEXT NOT NULL,
                cwd TEXT NOT NULL,
                worktree_branch TEXT,
                status TEXT NOT NULL,
                model_id TEXT,
                thought_level TEXT,
                mode_id TEXT,
                context_used INTEGER NOT NULL DEFAULT 0,
                context_size INTEGER NOT NULL DEFAULT 0,
                total_input_tokens INTEGER NOT NULL DEFAULT 0,
                total_output_tokens INTEGER NOT NULL DEFAULT 0,
                total_thought_tokens INTEGER NOT NULL DEFAULT 0,
                total_cached_tokens INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_sessions_project ON sessions(project_id, updated_at DESC);

            CREATE TABLE IF NOT EXISTS session_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                kind TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_session_events_sid ON session_events(session_id, seq ASC);

            CREATE TABLE IF NOT EXISTS app_kv (
                key TEXT PRIMARY KEY,
                value_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            ",
        )?;
        conn.pragma_update(None, "user_version", 1)?;
    }

    if current < 2 {
        let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .collect();
        if !cols.iter().any(|c| c == "pinned") {
            conn.execute(
                "ALTER TABLE sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !cols.iter().any(|c| c == "archived") {
            conn.execute(
                "ALTER TABLE sessions ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        conn.pragma_update(None, "user_version", 2)?;
    }

    if current < 3 {
        let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .collect();
        if !cols.iter().any(|c| c == "title_locked") {
            conn.execute(
                "ALTER TABLE sessions ADD COLUMN title_locked INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        conn.pragma_update(None, "user_version", 3)?;
    }

    if current < 4 {
        let tx = conn.unchecked_transaction()?;
        tx.execute_batch(
            "ALTER TABLE sessions ADD COLUMN agent_kind TEXT NOT NULL DEFAULT 'agy'
                 CHECK (agent_kind IN ('agy', 'codex'));",
        )?;
        tx.pragma_update(None, "user_version", 4)?;
        tx.commit()?;
    }

    if current < 5 {
        migrate_v4_to_v5(conn)?;
    }

    Ok(())
}

/// v5 migration:
/// 1. Replaces the hardcoded `CHECK (agent_kind IN ('agy', 'codex'))` on `sessions` with
///    a non-empty text check so future Agent backends never break SQLite inserts.
/// 2. Introduces indexed `session_agent_threads` and `session_ref_summaries` tables with
///    `ON DELETE CASCADE` and losslessly backfills any legacy `app_kv` JSON blobs.
fn migrate_v4_to_v5(conn: &Connection) -> Result<()> {
    // SQLite requires `foreign_keys = OFF` outside the transaction when rebuilding a parent
    // table, otherwise `DROP TABLE sessions` would cascade-delete `session_events`.
    conn.pragma_update(None, "foreign_keys", "OFF")?;
    let migrate_result = (|| -> Result<()> {
        let tx = conn.unchecked_transaction()?;

        let session_cols: Vec<String> = {
            let mut stmt = tx.prepare("PRAGMA table_info(sessions)")?;
            stmt.query_map([], |row| row.get::<_, String>(1))?
                .flatten()
                .collect()
        };
        let has_full_sessions_table = session_cols.iter().any(|c| c == "project_id");
        if has_full_sessions_table {
            tx.execute_batch(
                "
                CREATE TABLE sessions_v5 (
                    id TEXT PRIMARY KEY,
                    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                    native_session_id TEXT,
                    title TEXT NOT NULL,
                    cwd TEXT NOT NULL,
                    worktree_branch TEXT,
                    status TEXT NOT NULL,
                    model_id TEXT,
                    thought_level TEXT,
                    mode_id TEXT,
                    context_used INTEGER NOT NULL DEFAULT 0,
                    context_size INTEGER NOT NULL DEFAULT 0,
                    total_input_tokens INTEGER NOT NULL DEFAULT 0,
                    total_output_tokens INTEGER NOT NULL DEFAULT 0,
                    total_thought_tokens INTEGER NOT NULL DEFAULT 0,
                    total_cached_tokens INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT,
                    pinned INTEGER NOT NULL DEFAULT 0,
                    archived INTEGER NOT NULL DEFAULT 0,
                    title_locked INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    agent_kind TEXT NOT NULL DEFAULT 'agy'
                        CHECK (length(trim(agent_kind)) > 0)
                );

                INSERT INTO sessions_v5 (
                    id, project_id, native_session_id, title, cwd, worktree_branch, status,
                    model_id, thought_level, mode_id, context_used, context_size,
                    total_input_tokens, total_output_tokens, total_thought_tokens,
                    total_cached_tokens, last_error, pinned, archived, title_locked,
                    created_at, updated_at, agent_kind
                )
                SELECT
                    id, project_id, native_session_id, title, cwd, worktree_branch, status,
                    model_id, thought_level, mode_id, context_used, context_size,
                    total_input_tokens, total_output_tokens, total_thought_tokens,
                    total_cached_tokens, last_error, pinned, archived, title_locked,
                    created_at, updated_at, agent_kind
                FROM sessions;

                DROP TABLE sessions;
                ALTER TABLE sessions_v5 RENAME TO sessions;
                CREATE INDEX IF NOT EXISTS idx_sessions_project
                    ON sessions(project_id, updated_at DESC);
                ",
            )?;
        }

        tx.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS session_agent_threads (
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                agent_kind TEXT NOT NULL CHECK (length(trim(agent_kind)) > 0),
                native_session_id TEXT,
                synced_timeline_len INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session_id, agent_kind)
            );

            CREATE TABLE IF NOT EXISTS session_ref_summaries (
                session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
                timeline_len INTEGER NOT NULL DEFAULT 0,
                summary TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            ",
        )?;

        let has_app_kv: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'app_kv')",
            [],
            |r| r.get::<_, i64>(0),
        )? != 0;

        if has_app_kv {
            backfill_legacy_kv_tables(&tx)?;
        }

        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    })();

    // Always restore foreign-key enforcement even if migration fails.
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    migrate_result?;

    let fk_violations: i64 =
        conn.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })?;
    anyhow::ensure!(
        fk_violations == 0,
        "foreign key integrity check failed after v5 migration ({fk_violations} violation(s))"
    );
    Ok(())
}

fn backfill_legacy_kv_tables(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let existing_sessions: std::collections::HashSet<String> = {
        let mut stmt = tx.prepare("SELECT id FROM sessions")?;
        stmt.query_map([], |row| row.get::<_, String>(0))?
            .flatten()
            .collect()
    };

    if let Some(raw_threads) = query_kv_in_tx(tx, "workbench.session_agent_threads")? {
        match serde_json::from_str::<serde_json::Value>(&raw_threads) {
            Ok(serde_json::Value::Object(by_session)) => {
                let mut stmt = tx.prepare(
                    "INSERT OR REPLACE INTO session_agent_threads
                        (session_id, agent_kind, native_session_id, synced_timeline_len)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                for (sid, agents_val) in by_session {
                    if !existing_sessions.contains(&sid) {
                        continue;
                    }
                    if let serde_json::Value::Object(by_agent) = agents_val {
                        for (kind, state) in by_agent {
                            if kind.trim().is_empty() {
                                continue;
                            }
                            let native_id = state
                                .get("native_session_id")
                                .and_then(serde_json::Value::as_str);
                            let synced_len = state
                                .get("synced_timeline_len")
                                .and_then(serde_json::Value::as_i64)
                                .unwrap_or(0)
                                .max(0);
                            stmt.execute(params![sid, kind, native_id, synced_len])?;
                        }
                    }
                }
                tx.execute(
                    "DELETE FROM app_kv WHERE key = 'workbench.session_agent_threads'",
                    [],
                )?;
            }
            Ok(_) | Err(_) => {
                tracing::warn!(
                    "skipping malformed legacy app_kv workbench.session_agent_threads during v5 migration"
                );
            }
        }
    }

    if let Some(raw_summaries) = query_kv_in_tx(tx, "workbench.session_ref_summaries")? {
        match serde_json::from_str::<serde_json::Value>(&raw_summaries) {
            Ok(serde_json::Value::Object(by_session)) => {
                let mut stmt = tx.prepare(
                    "INSERT OR REPLACE INTO session_ref_summaries
                        (session_id, timeline_len, summary, updated_at)
                     VALUES (?1, ?2, ?3, ?4)",
                )?;
                let now = chrono::Utc::now().to_rfc3339();
                for (sid, entry) in by_session {
                    if !existing_sessions.contains(&sid) {
                        continue;
                    }
                    let Some(summary) = entry
                        .get("summary")
                        .and_then(serde_json::Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                    else {
                        continue;
                    };
                    let timeline_len = entry
                        .get("timeline_len")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0)
                        .max(0);
                    let updated_at = entry
                        .get("updated_at")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(now.as_str());
                    stmt.execute(params![sid, timeline_len, summary, updated_at])?;
                }
                tx.execute(
                    "DELETE FROM app_kv WHERE key = 'workbench.session_ref_summaries'",
                    [],
                )?;
            }
            Ok(_) | Err(_) => {
                tracing::warn!(
                    "skipping malformed legacy app_kv workbench.session_ref_summaries during v5 migration"
                );
            }
        }
    }
    Ok(())
}

fn query_kv_in_tx(tx: &rusqlite::Transaction<'_>, key: &str) -> Result<Option<String>> {
    let mut stmt = tx.prepare("SELECT value_json FROM app_kv WHERE key = ?1")?;
    let mut rows = stmt.query(params![key])?;
    if let Some(row) = rows.next()? {
        Ok(Some(row.get(0)?))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_v4_to_v5_preserving_events_backfilling_kv_and_allowing_future_agents() -> Result<()>
    {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "
            PRAGMA foreign_keys = ON;
            CREATE TABLE projects (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, root_path TEXT NOT NULL,
                env_json TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                native_session_id TEXT, title TEXT NOT NULL, cwd TEXT NOT NULL,
                worktree_branch TEXT, status TEXT NOT NULL, model_id TEXT,
                thought_level TEXT, mode_id TEXT,
                context_used INTEGER NOT NULL DEFAULT 0, context_size INTEGER NOT NULL DEFAULT 0,
                total_input_tokens INTEGER NOT NULL DEFAULT 0, total_output_tokens INTEGER NOT NULL DEFAULT 0,
                total_thought_tokens INTEGER NOT NULL DEFAULT 0, total_cached_tokens INTEGER NOT NULL DEFAULT 0,
                last_error TEXT, pinned INTEGER NOT NULL DEFAULT 0, archived INTEGER NOT NULL DEFAULT 0,
                title_locked INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                agent_kind TEXT NOT NULL DEFAULT 'agy' CHECK (agent_kind IN ('agy', 'codex'))
            );
            CREATE TABLE session_events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                kind TEXT NOT NULL, payload_json TEXT NOT NULL, created_at TEXT NOT NULL
            );
            CREATE TABLE app_kv (
                key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            INSERT INTO projects VALUES ('p1', 'demo', '/tmp/demo', '\"local\"', 't0', 't0');
            INSERT INTO sessions (id, project_id, title, cwd, status, created_at, updated_at, agent_kind)
                VALUES ('s1', 'p1', 'chat', '/tmp/demo', 'idle', 't0', 't0', 'agy');
            INSERT INTO session_events (session_id, kind, payload_json, created_at)
                VALUES ('s1', 'timeline_item', '{\"type\":\"user_message\"}', 't0');
            INSERT INTO app_kv VALUES (
                'workbench.session_agent_threads',
                '{\"s1\":{\"agy\":{\"native_session_id\":\"t1\",\"synced_timeline_len\":4}},\"orphan\":{\"agy\":{\"native_session_id\":\"x\",\"synced_timeline_len\":1}}}',
                't0'
            );
            INSERT INTO app_kv VALUES (
                'workbench.session_ref_summaries',
                '{\"s1\":{\"timeline_len\":4,\"summary\":\"key decision\",\"updated_at\":\"t1\"}}',
                't0'
            );
            PRAGMA user_version = 4;
            ",
        )?;

        configure_and_migrate(&conn)?;
        // Idempotent second run
        configure_and_migrate(&conn)?;

        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(version, 5);

        // Existing session_events were NOT cascade-deleted during table rebuild!
        let event_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM session_events WHERE session_id = 's1'", [], |r| r.get(0))?;
        assert_eq!(event_count, 1);

        // Legacy app_kv blobs were migrated into indexed tables (orphans skipped) and cleaned up.
        let (native_id, synced): (Option<String>, i64) = conn.query_row(
            "SELECT native_session_id, synced_timeline_len FROM session_agent_threads WHERE session_id = 's1' AND agent_kind = 'agy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(native_id.as_deref(), Some("t1"));
        assert_eq!(synced, 4);

        let summary: String = conn.query_row(
            "SELECT summary FROM session_ref_summaries WHERE session_id = 's1'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(summary, "key decision");

        let legacy_left: i64 = conn.query_row(
            "SELECT COUNT(*) FROM app_kv WHERE key IN ('workbench.session_agent_threads', 'workbench.session_ref_summaries')",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(legacy_left, 0);

        // Future agent kinds are accepted, while empty/whitespace agent kinds are rejected.
        conn.execute("UPDATE sessions SET agent_kind = 'claude' WHERE id = 's1'", [])?;
        assert!(conn.execute("UPDATE sessions SET agent_kind = '   ' WHERE id = 's1'", []).is_err());

        // ON DELETE CASCADE cleans up both new tables when session is deleted.
        conn.execute("DELETE FROM sessions WHERE id = 's1'", [])?;
        let threads_after: i64 = conn.query_row("SELECT COUNT(*) FROM session_agent_threads", [], |r| r.get(0))?;
        let summaries_after: i64 = conn.query_row("SELECT COUNT(*) FROM session_ref_summaries", [], |r| r.get(0))?;
        assert_eq!(threads_after, 0);
        assert_eq!(summaries_after, 0);
        Ok(())
    }

    #[test]
    fn migrates_and_persists_kv_values() {
        let db = Database::open_in_memory().expect("open db");
        assert_eq!(db.get_kv("theme").expect("get missing"), None);
        db.set_kv("theme", "\"dark\"").expect("set");
        assert_eq!(
            db.get_kv("theme").expect("get existing"),
            Some("\"dark\"".to_string())
        );
        db.set_kv("theme", "\"void\"").expect("upsert");
        assert_eq!(
            db.get_kv("theme").expect("get updated"),
            Some("\"void\"".to_string())
        );
    }
}
