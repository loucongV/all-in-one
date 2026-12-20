//! Persistence for SQL Workbench UI state (`aio.db` `app_kv` key `"sql.workbench.v1"`).
//!
//! Data source definitions themselves live in AIO's private database directory via `ide-db`;
//! this state stores AIO-specific metadata: SSH host links, open SQL console tabs, and
//! production safety preferences.

use std::collections::HashMap;

use aio_platform::Database;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const SQL_WORKBENCH_KV_KEY: &str = "sql.workbench.v1";
pub const DEFAULT_PAGE_SIZE: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedConsoleTab {
    pub id: String,
    pub title: String,
    pub source_id: Option<String>,
    pub database: Option<String>,
    pub sql: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SqlWorkbenchStoreState {
    /// Maps `DataSource.id` -> AIO SSH `Host.id` for one-click SSH tunnel reuse.
    pub ssh_host_links: HashMap<String, Uuid>,
    /// Require confirmation before running mutating/DDL statements on production (red/orange) sources.
    pub confirm_prod_writes: bool,
    pub console_tabs: Vec<SavedConsoleTab>,
    pub active_tab_id: Option<String>,
    pub page_size: usize,
}

impl Default for SqlWorkbenchStoreState {
    fn default() -> Self {
        Self {
            ssh_host_links: HashMap::new(),
            confirm_prod_writes: true,
            console_tabs: Vec::new(),
            active_tab_id: None,
            page_size: DEFAULT_PAGE_SIZE,
        }
    }
}

impl SqlWorkbenchStoreState {
    pub fn load(db: &Database) -> Self {
        db.get_kv(SQL_WORKBENCH_KV_KEY)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, db: &Database) -> Result<()> {
        let json = serde_json::to_string(self)?;
        db.set_kv(SQL_WORKBENCH_KV_KEY, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_sql_workbench_state_in_sqlite() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Database::open(&tmp.path().join("aio.db")).unwrap();

        let host_id = Uuid::new_v4();
        let mut state = SqlWorkbenchStoreState::default();
        state.ssh_host_links.insert("src-1".into(), host_id);
        state.console_tabs.push(SavedConsoleTab {
            id: "tab-1".into(),
            title: "console-1.sql".into(),
            source_id: Some("src-1".into()),
            database: Some("erp".into()),
            sql: "SELECT 1;".into(),
        });
        state.active_tab_id = Some("tab-1".into());
        state.save(&db).unwrap();

        let loaded = SqlWorkbenchStoreState::load(&db);
        assert_eq!(loaded.ssh_host_links.get("src-1"), Some(&host_id));
        assert_eq!(loaded.console_tabs.len(), 1);
        assert_eq!(loaded.console_tabs[0].sql, "SELECT 1;");
        assert!(loaded.confirm_prod_writes);
    }
}
