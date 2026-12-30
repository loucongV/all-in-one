//! Persistence for SQL Workbench UI state (`aio.db` `app_kv` key `"sql.workbench.v1"`).
//!
//! Data source definitions themselves live in AIO's private database directory via `ide-db`;
//! this state stores AIO-specific metadata: SSH host links, open SQL console tabs, and
//! production safety preferences.

use std::collections::{HashMap, HashSet};

use aio_platform::Database;
use anyhow::Result;
use ide_db::DbDriver;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::redis_engine::RedisSource;

pub const SQL_WORKBENCH_KV_KEY: &str = "sql.workbench.v1";
pub const DEFAULT_PAGE_SIZE: usize = 200;
pub const DEFAULT_RESULT_HEIGHT: f32 = 280.0;
pub const DEFAULT_RESULT_WIDTH: f32 = 520.0;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ResultPaneDock {
    #[default]
    Bottom,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedConsoleTab {
    pub id: String,
    pub title: String,
    pub source_id: Option<String>,
    pub database: Option<String>,
    pub sql: String,
}

/// Persisted per-source database/schema visibility rule (IDEA / DataGrip "Schemas" selector).
///
/// When absent for a data source, [`resolve_visible_databases`] applies the smart default:
/// show only the configured default database if present, otherwise hide built-in system schemas.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DatabaseVisibility {
    /// Explicitly display every database reported by the server (including system schemas).
    All,
    /// Display strictly the user-selected databases (empty hides all until re-selected).
    Selected { names: Vec<String> },
}

/// Returns `true` when `name` is a built-in system database/schema for `driver` that is noisy
/// in day-to-day exploration unless explicitly selected by the user.
pub fn is_system_database(driver: DbDriver, name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    match driver {
        DbDriver::Mysql => matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "information_schema"
                | "performance_schema"
                | "mysql"
                | "sys"
                | "metrics_schema"
                | "ndbinfo"
        ),
        DbDriver::Postgres => {
            let lower = trimmed.to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "template0" | "template1" | "information_schema" | "pg_catalog"
            ) || lower.starts_with("pg_toast")
        }
        DbDriver::Clickhouse => {
            matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "information_schema" | "system"
            )
        }
        DbDriver::SqlServer => matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "master" | "tempdb" | "model" | "msdb"
        ),
        DbDriver::Oracle => matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "sys"
                | "system"
                | "sysaux"
                | "outln"
                | "xdb"
                | "ctxsys"
                | "mdsys"
                | "ordsys"
                | "anonymous"
                | "dbsnmp"
                | "wmsys"
                | "appqossys"
                | "audsys"
                | "gsmadmin_internal"
                | "oracle_ocm"
                | "orddata"
                | "ordplugins"
                | "si_informtn_schema"
                | "xs$null"
        ),
        DbDriver::Snowflake => matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "information_schema" | "snowflake"
        ),
        DbDriver::Sqlite | DbDriver::Jdbc => false,
    }
}

/// Computes the ordered list of databases visible in the explorer tree & console switcher for
/// one data source, preserving server ordering.
pub fn resolve_visible_databases(
    all_names: &[String],
    configured_default: &str,
    driver: DbDriver,
    rule: Option<&DatabaseVisibility>,
) -> Vec<String> {
    if all_names.is_empty() {
        return Vec::new();
    }
    match rule {
        Some(DatabaseVisibility::All) => all_names.to_vec(),
        Some(DatabaseVisibility::Selected { names }) => {
            let selected: HashSet<&str> = names.iter().map(String::as_str).collect();
            all_names
                .iter()
                .filter(|db| selected.contains(db.as_str()))
                .cloned()
                .collect()
        }
        None => {
            let def = configured_default.trim();
            if !def.is_empty() && all_names.iter().any(|db| db == def) {
                return vec![def.to_owned()];
            }
            let business: Vec<String> = all_names
                .iter()
                .filter(|db| !is_system_database(driver, db))
                .cloned()
                .collect();
            if business.is_empty() {
                all_names.to_vec()
            } else {
                business
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SqlWorkbenchStoreState {
    /// Maps `DataSource.id` -> AIO SSH `Host.id` for one-click SSH tunnel reuse.
    pub ssh_host_links: HashMap<String, Uuid>,
    /// Freeform tags per SQL data source ID (matches AIO SSH Hosts tag model).
    pub tags_by_source: HashMap<String, Vec<String>>,
    /// Per-source visible database/schema selection (IDEA-style "Schemas" filter).
    pub visible_databases_by_source: HashMap<String, DatabaseVisibility>,
    /// Source IDs whose passwords are saved in AIO's `DbSecretStore` (WSL DPAPI / OS keyring).
    pub saved_password_ids: HashSet<String>,
    /// Redis connections (Standalone & Cluster) managed in the same Database workbench.
    pub redis_sources: Vec<RedisSource>,
    /// Require confirmation before running mutating/DDL statements on production-tagged sources.
    pub confirm_prod_writes: bool,
    pub console_tabs: Vec<SavedConsoleTab>,
    pub active_tab_id: Option<String>,
    pub page_size: usize,
    /// Docking position of the SQL Console result pane (`Bottom` or `Right`).
    pub result_dock: ResultPaneDock,
    /// Height in px when docked at the bottom.
    pub result_height: f32,
    /// Width in px when docked on the right.
    pub result_width: f32,
    /// Whether the SQL Console result pane is collapsed.
    pub result_collapsed: bool,
}

impl Default for SqlWorkbenchStoreState {
    fn default() -> Self {
        Self {
            ssh_host_links: HashMap::new(),
            tags_by_source: HashMap::new(),
            visible_databases_by_source: HashMap::new(),
            saved_password_ids: HashSet::new(),
            redis_sources: Vec::new(),
            confirm_prod_writes: true,
            console_tabs: Vec::new(),
            active_tab_id: None,
            page_size: DEFAULT_PAGE_SIZE,
            result_dock: ResultPaneDock::Bottom,
            result_height: DEFAULT_RESULT_HEIGHT,
            result_width: DEFAULT_RESULT_WIDTH,
            result_collapsed: false,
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

    /// Returns all unique tag names across SQL and Redis sources, sorted alphabetically.
    pub fn all_known_tags(&self) -> Vec<String> {
        let mut set: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for tags in self.tags_by_source.values() {
            for t in tags {
                set.insert(t.clone());
            }
        }
        for r in &self.redis_sources {
            for t in &r.tags {
                set.insert(t.clone());
            }
        }
        set.into_iter().collect()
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
        state.visible_databases_by_source.insert(
            "src-1".into(),
            DatabaseVisibility::Selected {
                names: vec!["erp".into(), "authcenter".into()],
            },
        );
        state.result_dock = ResultPaneDock::Right;
        state.result_width = 560.0;
        state.result_collapsed = true;
        state.save(&db).unwrap();

        let loaded = SqlWorkbenchStoreState::load(&db);
        assert_eq!(loaded.ssh_host_links.get("src-1"), Some(&host_id));
        assert_eq!(
            loaded.visible_databases_by_source.get("src-1"),
            Some(&DatabaseVisibility::Selected {
                names: vec!["erp".into(), "authcenter".into()]
            })
        );
        assert_eq!(loaded.console_tabs.len(), 1);
        assert_eq!(loaded.console_tabs[0].sql, "SELECT 1;");
        assert!(loaded.confirm_prod_writes);
        assert_eq!(loaded.result_dock, ResultPaneDock::Right);
        assert_eq!(loaded.result_width, 560.0);
        assert!(loaded.result_collapsed);
    }

    #[test]
    fn resolves_database_visibility_defaults_and_explicit_rules() {
        let all: Vec<String> = [
            "INFORMATION_SCHEMA",
            "METRICS_SCHEMA",
            "PERFORMANCE_SCHEMA",
            "mysql",
            "sys",
            "ai_detector",
            "finance-platform",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();

        // Smart default without configured default DB hides TiDB/MySQL system schemas.
        assert_eq!(
            resolve_visible_databases(&all, "", DbDriver::Mysql, None),
            vec!["ai_detector".to_owned(), "finance-platform".to_owned()]
        );

        // Smart default with configured default DB displays only that database.
        assert_eq!(
            resolve_visible_databases(&all, "finance-platform", DbDriver::Mysql, None),
            vec!["finance-platform".to_owned()]
        );

        // Explicit Selected intersects with live server list and preserves server order.
        let rule = DatabaseVisibility::Selected {
            names: vec![
                "finance-platform".into(),
                "deleted_db".into(),
                "INFORMATION_SCHEMA".into(),
            ],
        };
        assert_eq!(
            resolve_visible_databases(&all, "", DbDriver::Mysql, Some(&rule)),
            vec!["INFORMATION_SCHEMA".to_owned(), "finance-platform".to_owned()]
        );

        // Explicit All includes system schemas too.
        assert_eq!(
            resolve_visible_databases(&all, "finance-platform", DbDriver::Mysql, Some(&DatabaseVisibility::All)),
            all
        );

        // Fallback when only system schemas exist never yields an empty default list.
        let sys_only = vec!["INFORMATION_SCHEMA".to_owned(), "mysql".to_owned()];
        assert_eq!(
            resolve_visible_databases(&sys_only, "", DbDriver::Mysql, None),
            sys_only
        );
    }
}
