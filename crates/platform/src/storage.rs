use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

const SCHEMA_VERSION: i32 = 12;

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
        let mut conn = Connection::open(path)
            .with_context(|| format!("failed to open sqlite db '{}'", path.display()))?;
        configure_and_migrate(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            path: path.to_path_buf(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let mut conn =
            Connection::open_in_memory().context("failed to open in-memory sqlite db")?;
        configure_and_migrate(&mut conn)?;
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

fn configure_and_migrate(conn: &mut Connection) -> Result<()> {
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

    if current < 6 {
        migrate_v5_to_v6(conn)?;
    }

    if current < 7 {
        migrate_v6_to_v7(conn)?;
    }

    if current < 8 {
        migrate_v7_to_v8(conn)?;
    }

    if current < 9 {
        migrate_v8_to_v9(conn)?;
    }

    if current < 10 {
        migrate_v9_to_v10(conn)?;
    }

    if current < 11 {
        migrate_v10_to_v11(conn)?;
    }

    if current < 12 {
        migrate_v11_to_v12(conn)?;
    }

    let final_version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    anyhow::ensure!(
        final_version == SCHEMA_VERSION,
        "unexpected SQLite schema version {final_version}, expected {SCHEMA_VERSION}"
    );
    Ok(())
}

/// v12 migration:
/// Adds nullable `default_workflow_id` to `projects` so each project can bind a default
/// multi-role workflow template inherited automatically by newly created sessions.
fn migrate_v11_to_v12(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ver: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if ver >= 12 {
        return Ok(());
    }
    let existing_cols: Vec<String> = {
        let mut stmt = tx.prepare("PRAGMA table_info(projects)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .collect();
        cols
    };
    if !existing_cols.is_empty() && !existing_cols.iter().any(|c| c == "default_workflow_id") {
        tx.execute(
            "ALTER TABLE projects ADD COLUMN default_workflow_id TEXT",
            [],
        )?;
    }
    tx.pragma_update(None, "user_version", 12)?;
    tx.commit()?;
    Ok(())
}

/// v11 migration:
/// Adds `role_id` and `parent_iteration_session_id` to `sessions`, and creates the `iterations`
/// table for session-level multi-role orchestration (resumable across app restarts).
fn migrate_v10_to_v11(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ver: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if ver >= 11 {
        return Ok(());
    }
    let existing_cols: Vec<String> = {
        let mut stmt = tx.prepare("PRAGMA table_info(sessions)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .collect();
        cols
    };
    if !existing_cols.is_empty() {
        if !existing_cols.iter().any(|c| c == "role_id") {
            tx.execute("ALTER TABLE sessions ADD COLUMN role_id TEXT", [])?;
        }
        if !existing_cols
            .iter()
            .any(|c| c == "parent_iteration_session_id")
        {
            tx.execute(
                "ALTER TABLE sessions ADD COLUMN parent_iteration_session_id TEXT",
                [],
            )?;
        }
        tx.execute(
            "CREATE INDEX IF NOT EXISTS idx_sessions_parent_iter
             ON sessions(parent_iteration_session_id)",
            [],
        )?;
    }
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS iterations (
            session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
            template_id TEXT NOT NULL,
            goal TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'active',
            active_stage_index INTEGER NOT NULL DEFAULT 0,
            stages_json TEXT NOT NULL,
            artifacts_dir TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        ",
    )?;
    tx.pragma_update(None, "user_version", 11)?;
    tx.commit()?;
    Ok(())
}

/// v10 migration:
/// Retires the redundant `pinned` column on `projects` now that workspaces support free manual
/// ordering (`sort_order`). Preserves any previously pinned projects at the top by normalizing
/// `sort_order` in `pinned DESC, sort_order ASC, updated_at DESC` order before dropping `pinned`.
fn migrate_v9_to_v10(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ver: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if ver >= 10 {
        return Ok(());
    }
    let has_pinned = {
        let mut stmt = tx.prepare("PRAGMA table_info(projects)")?;
        let found = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "pinned");
        drop(stmt);
        found
    };
    if has_pinned {
        let ordered_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM projects
                 ORDER BY pinned DESC, sort_order ASC, updated_at DESC, id ASC",
            )?;
            let ids = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            ids
        };
        {
            let mut update = tx.prepare("UPDATE projects SET sort_order = ?1 WHERE id = ?2")?;
            for (idx, id) in ordered_ids.iter().enumerate() {
                update.execute(params![idx as i64, id])?;
            }
        }
        tx.execute("ALTER TABLE projects DROP COLUMN pinned", [])?;
    }
    tx.pragma_update(None, "user_version", 10)?;
    tx.commit()?;
    Ok(())
}

/// v9 migration:
/// Adds `sort_order` to `projects` so users can manually reorder workspaces while preserving
/// pinned-first grouping. Backfills existing rows in their previous visual order (`pinned DESC,
/// updated_at DESC`) so upgrading never shuffles existing sidebar layouts.
fn migrate_v8_to_v9(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ver: i32 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if ver >= 9 {
        return Ok(());
    }
    let has_sort_order = {
        let mut stmt = tx.prepare("PRAGMA table_info(projects)")?;
        let found = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "sort_order");
        drop(stmt);
        found
    };
    if !has_sort_order {
        tx.execute(
            "ALTER TABLE projects ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
        let existing_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT id FROM projects
                 ORDER BY pinned DESC, updated_at DESC, created_at DESC, id ASC",
            )?;
            let ids = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(stmt);
            ids
        };
        let mut update = tx.prepare("UPDATE projects SET sort_order = ?1 WHERE id = ?2")?;
        for (idx, id) in existing_ids.iter().enumerate() {
            update.execute(params![idx as i64, id])?;
        }
    }
    tx.pragma_update(None, "user_version", 9)?;
    tx.commit()?;
    Ok(())
}

/// v8 migration:
/// Introduces the `token_usage_daily` append-only daily ledger keyed by `(local_date, agent_kind)`
/// so cross-day long sessions, session deletions, and mid-session Agent switches never distort
/// historical 7-day / 51-week token activity charts. Performs a one-time lossless backfill from
/// existing `sessions` rows when the table is newly created.
fn migrate_v7_to_v8(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS token_usage_daily (
            local_date TEXT NOT NULL CHECK (length(local_date) = 10),
            agent_kind TEXT NOT NULL CHECK (length(trim(agent_kind)) > 0),
            input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
            output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
            thought_tokens INTEGER NOT NULL DEFAULT 0 CHECK (thought_tokens >= 0),
            cached_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cached_tokens >= 0),
            turns INTEGER NOT NULL DEFAULT 0 CHECK (turns >= 0),
            updated_at TEXT NOT NULL,
            PRIMARY KEY (local_date, agent_kind)
        );

        CREATE INDEX IF NOT EXISTS idx_token_usage_daily_agent_date
            ON token_usage_daily(agent_kind, local_date DESC);
        ",
    )?;

    let already_populated: i64 =
        tx.query_row("SELECT COUNT(*) FROM token_usage_daily", [], |r| r.get(0))?;
    let has_full_sessions: bool = {
        let mut stmt = tx.prepare("PRAGMA table_info(sessions)")?;
        let found = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "total_input_tokens");
        drop(stmt);
        found
    };

    if already_populated == 0 && has_full_sessions {
        struct BackfillRow {
            agent_kind: String,
            updated_at: String,
            created_at: String,
            input_tokens: i64,
            output_tokens: i64,
            thought_tokens: i64,
            cached_tokens: i64,
        }
        let mut rows_to_backfill: Vec<BackfillRow> = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT agent_kind, updated_at, created_at,
                        total_input_tokens, total_output_tokens,
                        total_thought_tokens, total_cached_tokens
                 FROM sessions
                 WHERE total_input_tokens > 0
                    OR total_output_tokens > 0
                    OR total_thought_tokens > 0
                    OR total_cached_tokens > 0",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok(BackfillRow {
                    agent_kind: row.get(0)?,
                    updated_at: row.get(1)?,
                    created_at: row.get(2)?,
                    input_tokens: row.get::<_, i64>(3)?.max(0),
                    output_tokens: row.get::<_, i64>(4)?.max(0),
                    thought_tokens: row.get::<_, i64>(5)?.max(0),
                    cached_tokens: row.get::<_, i64>(6)?.max(0),
                })
            })?;
            for item in mapped.flatten() {
                rows_to_backfill.push(item);
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let mut upsert = tx.prepare(
            "INSERT INTO token_usage_daily (
                local_date, agent_kind, input_tokens, output_tokens, thought_tokens,
                cached_tokens, turns, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)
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
                turns = turns + excluded.turns,
                updated_at = excluded.updated_at",
        )?;
        for row in rows_to_backfill {
            let kind = row.agent_kind.trim();
            if kind.is_empty() {
                continue;
            }
            let local_date = chrono::DateTime::parse_from_rfc3339(&row.updated_at)
                .or_else(|_| chrono::DateTime::parse_from_rfc3339(&row.created_at))
                .ok()
                .map(|dt| {
                    dt.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d")
                        .to_string()
                })
                .filter(|s| s.len() == 10);
            let Some(date_str) = local_date else {
                continue;
            };
            upsert.execute(params![
                date_str,
                kind,
                row.input_tokens,
                row.output_tokens,
                row.thought_tokens,
                row.cached_tokens,
                now
            ])?;
        }
    }

    tx.pragma_update(None, "user_version", 8)?;
    tx.commit()?;
    Ok(())
}

/// v7 migration:
/// Adds `pinned` flag to `projects` so pinned workspaces stay at the top of project lists.
fn migrate_v6_to_v7(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    let has_pinned = {
        let mut stmt = tx.prepare("PRAGMA table_info(projects)")?;
        let found = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .flatten()
            .any(|c| c == "pinned");
        drop(stmt);
        found
    };
    if !has_pinned {
        tx.execute(
            "ALTER TABLE projects ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    tx.pragma_update(None, "user_version", 7)?;
    tx.commit()?;
    Ok(())
}

/// v6 migration:
/// Introduces the `todo_items` backlog table backing the To-Do pool drawer and
/// per-session `aio_todo_*` MCP tools. Foreign keys use `ON DELETE SET NULL` so
/// deleting a project or session preserves the user's backlog items.
fn migrate_v5_to_v6(conn: &Connection) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS todo_items (
            id TEXT PRIMARY KEY,
            project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
            title TEXT NOT NULL,
            detail TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'backlog'
                CHECK (status IN ('backlog', 'in_progress', 'done', 'archived')),
            priority TEXT NOT NULL DEFAULT 'medium'
                CHECK (priority IN ('low', 'medium', 'high')),
            tags_json TEXT NOT NULL DEFAULT '[]',
            source_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
            linked_session_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
            related_files_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_todo_items_project_status
            ON todo_items(project_id, status, updated_at DESC);
        CREATE INDEX IF NOT EXISTS idx_todo_items_updated
            ON todo_items(updated_at DESC);
        ",
    )?;
    tx.pragma_update(None, "user_version", 6)?;
    tx.commit()?;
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

        tx.pragma_update(None, "user_version", 5)?;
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
        let mut conn = Connection::open_in_memory()?;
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

        configure_and_migrate(&mut conn)?;
        // Idempotent second run
        configure_and_migrate(&mut conn)?;

        let version: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(version, SCHEMA_VERSION);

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

    #[test]
    fn v6_todo_items_enforces_closed_enums_and_preserves_items_on_session_delete() -> Result<()> {
        let db = Database::open_in_memory()?;
        db.with_conn(|conn| {
            let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            assert_eq!(ver, SCHEMA_VERSION);

            conn.execute(
                "INSERT INTO projects (id, name, root_path, env_json, created_at, updated_at)
                 VALUES ('p1', 'demo', '/tmp/demo', '{\"kind\":\"local\"}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            conn.execute(
                "INSERT INTO todo_items (id, project_id, title, detail, status, priority, created_at, updated_at)
                 VALUES ('t1', 'p1', 'Fix login retry', '', 'backlog', 'high', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            assert!(
                conn.execute(
                    "UPDATE todo_items SET status = 'invalid' WHERE id = 't1'",
                    [],
                )
                .is_err()
            );
            assert!(
                conn.execute(
                    "UPDATE todo_items SET priority = 'urgent' WHERE id = 't1'",
                    [],
                )
                .is_err()
            );

            // Deleting the parent project sets project_id to NULL rather than deleting the backlog item.
            conn.execute("DELETE FROM projects WHERE id = 'p1'", [])?;
            let proj: Option<String> = conn.query_row(
                "SELECT project_id FROM todo_items WHERE id = 't1'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(proj, None);
            Ok(())
        })
    }

    #[test]
    fn v10_projects_retires_pinned_column_and_preserves_order_in_sort_order() -> Result<()> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                env_json TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            PRAGMA user_version = 9;
            INSERT INTO projects (id, name, root_path, env_json, pinned, sort_order, created_at, updated_at) VALUES
                ('p_unpin', 'unpin', '/tmp/u', '{\"kind\":\"local\"}', 0, 0, '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z'),
                ('p_pin', 'pin', '/tmp/p', '{\"kind\":\"local\"}', 1, 5, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )?;

        configure_and_migrate(&mut conn)?;
        configure_and_migrate(&mut conn)?;

        let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, SCHEMA_VERSION);

        let cols: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA table_info(projects)")?;
            stmt.query_map([], |r| r.get::<_, String>(1))?
                .flatten()
                .collect()
        };
        assert!(!cols.iter().any(|c| c == "pinned"));
        assert!(cols.iter().any(|c| c == "sort_order"));

        let mut stmt = conn.prepare("SELECT id, sort_order FROM projects ORDER BY sort_order ASC")?;
        let rows: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(rows, vec![("p_pin".to_string(), 0), ("p_unpin".to_string(), 1)]);
        Ok(())
    }

    #[test]
    fn migrate_v5_to_v6_stamps_exact_version_6_not_latest() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE projects (id TEXT PRIMARY KEY);
             CREATE TABLE sessions (id TEXT PRIMARY KEY);
             PRAGMA user_version = 5;",
        )?;
        migrate_v5_to_v6(&conn)?;
        let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, 6);
        Ok(())
    }

    #[test]
    fn v8_token_usage_daily_backfills_and_survives_session_deletion() -> Result<()> {
        let mut conn = Connection::open_in_memory()?;
        configure_and_migrate(&mut conn)?;
        // Reset to v7 without the v8 table to verify upgrade + one-time backfill.
        conn.execute_batch(
            "DROP TABLE token_usage_daily;
             PRAGMA user_version = 7;
             INSERT INTO projects (id, name, root_path, env_json, created_at, updated_at)
                 VALUES ('p1', 'demo', '/tmp/demo', '{\"kind\":\"local\"}', '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z');
             INSERT INTO sessions (
                 id, project_id, title, cwd, status,
                 total_input_tokens, total_output_tokens, total_thought_tokens, total_cached_tokens,
                 created_at, updated_at, agent_kind
             ) VALUES
                 ('s1', 'p1', 'c1', '/tmp/demo', 'idle', 1000, 200, 50, 300, '2026-12-25T08:00:00+08:00', '2026-12-25T10:00:00+08:00', 'agy'),
                 ('s2', 'p1', 'c2', '/tmp/demo', 'idle', 500, 100, 0, 0, '2026-12-25T11:00:00+08:00', '2026-12-25T12:00:00+08:00', 'agy'),
                 ('s3', 'p1', 'c3', '/tmp/demo', 'idle', 800, 400, 0, 100, '2026-12-26T09:00:00+08:00', '2026-12-26T09:30:00+08:00', 'codex');",
        )?;

        configure_and_migrate(&mut conn)?;
        // Idempotent second run must not double-count.
        configure_and_migrate(&mut conn)?;

        let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, SCHEMA_VERSION);

        let (in_t, out_t, th_t, turns): (i64, i64, i64, i64) = conn.query_row(
            "SELECT SUM(input_tokens), SUM(output_tokens), SUM(thought_tokens), SUM(turns)
             FROM token_usage_daily WHERE agent_kind = 'agy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        assert_eq!((in_t, out_t, th_t, turns), (1500, 300, 50, 0));

        // Deleting sessions must NOT erase daily token usage history.
        conn.execute("DELETE FROM sessions", [])?;
        let remaining: i64 = conn.query_row(
            "SELECT SUM(input_tokens) FROM token_usage_daily",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(remaining, 2300);

        // CHECK constraints reject negative token counts or empty agent_kind.
        assert!(
            conn.execute(
                "INSERT INTO token_usage_daily (local_date, agent_kind, input_tokens, updated_at)
                 VALUES ('2026-12-28', 'agy', -1, '2026-12-28T00:00:00Z')",
                [],
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn v9_projects_adds_sort_order_and_backfills_preserving_order() -> Result<()> {
        let mut conn = Connection::open_in_memory()?;
        // Build a v8 schema snapshot (without `sort_order` on `projects`) to verify upgrade backfill.
        conn.execute_batch(
            "CREATE TABLE projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                env_json TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            PRAGMA user_version = 8;
            INSERT INTO projects (id, name, root_path, env_json, pinned, created_at, updated_at) VALUES
                ('p_old', 'old', '/tmp/old', '{\"kind\":\"local\"}', 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                ('p_new', 'new', '/tmp/new', '{\"kind\":\"local\"}', 0, '2026-01-02T00:00:00Z', '2026-01-03T00:00:00Z'),
                ('p_pin', 'pin', '/tmp/pin', '{\"kind\":\"local\"}', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )?;

        configure_and_migrate(&mut conn)?;
        // Second run must be an idempotent no-op and preserve existing sort_order values.
        conn.execute("UPDATE projects SET sort_order = 99 WHERE id = 'p_old'", [])?;
        configure_and_migrate(&mut conn)?;

        let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, SCHEMA_VERSION);

        let mut stmt = conn.prepare(
            "SELECT id, sort_order FROM projects ORDER BY sort_order ASC, id ASC",
        )?;
        let rows: Vec<(String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        assert_eq!(
            rows,
            vec![
                ("p_pin".to_string(), 0),
                ("p_new".to_string(), 1),
                ("p_old".to_string(), 99),
            ]
        );
        Ok(())
    }

    #[test]
    fn v11_roles_and_iterations_migration_is_idempotent() -> Result<()> {
        let mut conn = Connection::open_in_memory()?;
        // Build a minimal v10 schema with projects + sessions lacking role/iteration columns.
        conn.execute_batch(
            "CREATE TABLE projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                root_path TEXT NOT NULL,
                env_json TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
                agent_kind TEXT NOT NULL,
                title TEXT NOT NULL,
                cwd TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            PRAGMA user_version = 10;
            INSERT INTO projects (id, name, root_path, env_json, created_at, updated_at)
                VALUES ('p1', 'demo', '/tmp/demo', '{\"kind\":\"local\"}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
            INSERT INTO sessions (id, project_id, agent_kind, title, cwd, status, created_at, updated_at)
                VALUES ('s1', 'p1', 'codex', 'chat', '/tmp/demo', 'idle', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )?;

        configure_and_migrate(&mut conn)?;
        // Second migration pass must be a safe no-op.
        configure_and_migrate(&mut conn)?;

        let ver: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, SCHEMA_VERSION);

        conn.execute(
            "UPDATE sessions SET role_id = 'implementer', parent_iteration_session_id = NULL WHERE id = 's1'",
            [],
        )?;
        conn.execute(
            "INSERT INTO iterations (
                session_id, template_id, goal, status, active_stage_index, stages_json, artifacts_dir, created_at, updated_at
             ) VALUES ('s1', 'standard_dev', 'ship feature', 'active', 0, '[]', '/tmp/iter', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )?;
        let (role_id, iter_status): (Option<String>, String) = conn.query_row(
            "SELECT s.role_id, i.status FROM sessions s JOIN iterations i ON i.session_id = s.id WHERE s.id = 's1'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!(role_id.as_deref(), Some("implementer"));
        assert_eq!(iter_status, "active");

        // Verify v12 column `projects.default_workflow_id` is available and nullable.
        conn.execute(
            "UPDATE projects SET default_workflow_id = 'standard_dev' WHERE id = 'p1'",
            [],
        )?;
        let wf_id: Option<String> = conn.query_row(
            "SELECT default_workflow_id FROM projects WHERE id = 'p1'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(wf_id.as_deref(), Some("standard_dev"));
        Ok(())
    }
}
