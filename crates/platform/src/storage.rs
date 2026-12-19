use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const SCHEMA_VERSION: i32 = 4;

/// Single-writer SQLite wrapper (WAL mode) shared across workspace crates.
/// Each domain owns its tables; cross-domain access flows through public APIs.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    path: PathBuf,
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let base = dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("all-in-one");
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
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_v3_sessions_once_and_rejects_unknown_agents() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE sessions(id TEXT PRIMARY KEY);
            INSERT INTO sessions VALUES ('old'); PRAGMA user_version = 3;",
        )?;
        configure_and_migrate(&conn)?;
        configure_and_migrate(&conn)?;
        let agent: String = conn.query_row("SELECT agent_kind FROM sessions", [], |r| r.get(0))?;
        assert_eq!(agent, "agy");
        assert!(
            conn.execute("UPDATE sessions SET agent_kind = 'bad'", [])
                .is_err()
        );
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
