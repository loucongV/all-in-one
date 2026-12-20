//! `DbKernel`: AIO's防腐层 over OpenIDEA's `ide-db` and `ide-ssh`.
//!
//! All data source configs, secrets, query history, and introspected catalogs live under
//! AIO's private data directory (`<data_local_dir>/all-in-one/database/`) so target projects
//! are never polluted.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ide_db::split::SqlStatement;
use ide_db::{DataSource, DbDriver, DbManager};
use ide_ssh::SshManager;

use crate::redis_engine::RedisEngine;
use crate::secrets::DbSecretStore;

/// Closed, user-facing engine presets supported in AIO's unified Database Workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DbPreset {
    Mysql,
    Tidb,
    Postgres,
    Clickhouse,
    Redis,
    Sqlite,
    SqlServer,
    Oracle,
}

impl DbPreset {
    pub const ALL: [Self; 8] = [
        Self::Mysql,
        Self::Tidb,
        Self::Postgres,
        Self::Clickhouse,
        Self::Redis,
        Self::Sqlite,
        Self::SqlServer,
        Self::Oracle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Tidb => "TiDB",
            Self::Postgres => "PostgreSQL",
            Self::Clickhouse => "ClickHouse",
            Self::Redis => "Redis",
            Self::Sqlite => "SQLite",
            Self::SqlServer => "SQL Server",
            Self::Oracle => "Oracle",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Mysql => "关系型数据库 · 默认端口 3306",
            Self::Tidb => "分布式 MySQL 兼容库 · 默认端口 4000",
            Self::Postgres => "关系型数据库 · 默认端口 5432",
            Self::Clickhouse => "列式分析数据库 · 默认端口 8123",
            Self::Redis => "键值数据库（支持单机与 Cluster 集群）· 6379",
            Self::Sqlite => "本地单文件关系型数据库",
            Self::SqlServer => "Microsoft SQL Server · 默认端口 1433",
            Self::Oracle => "Oracle Thin Driver · 默认端口 1521",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Mysql => "MySQL",
            Self::Tidb => "TiDB",
            Self::Postgres => "PG",
            Self::Clickhouse => "CH",
            Self::Redis => "Redis",
            Self::Sqlite => "SQLite",
            Self::SqlServer => "MSSQL",
            Self::Oracle => "Oracle",
        }
    }

    pub fn is_redis(self) -> bool {
        matches!(self, Self::Redis)
    }

    pub fn driver(self) -> DbDriver {
        match self {
            Self::Mysql | Self::Tidb => DbDriver::Mysql,
            Self::Postgres => DbDriver::Postgres,
            Self::Clickhouse => DbDriver::Clickhouse,
            Self::Redis | Self::Sqlite => DbDriver::Sqlite,
            Self::SqlServer => DbDriver::SqlServer,
            Self::Oracle => DbDriver::Oracle,
        }
    }

    pub fn vendor(self) -> &'static str {
        match self {
            Self::Tidb => "tidb",
            _ => "",
        }
    }

    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Mysql => Some(3306),
            Self::Tidb => Some(4000),
            Self::Postgres => Some(5432),
            Self::Clickhouse => Some(8123),
            Self::Redis => Some(6379),
            Self::Sqlite => None,
            Self::SqlServer => Some(1433),
            Self::Oracle => Some(1521),
        }
    }

    pub fn is_file_based(self) -> bool {
        matches!(self, Self::Sqlite)
    }

    pub fn from_source(source: &DataSource) -> Option<Self> {
        match source.driver {
            DbDriver::Mysql if source.vendor.eq_ignore_ascii_case("tidb") => Some(Self::Tidb),
            DbDriver::Mysql => Some(Self::Mysql),
            DbDriver::Postgres => Some(Self::Postgres),
            DbDriver::Clickhouse => Some(Self::Clickhouse),
            DbDriver::Sqlite => Some(Self::Sqlite),
            DbDriver::SqlServer => Some(Self::SqlServer),
            DbDriver::Oracle => Some(Self::Oracle),
            DbDriver::Snowflake | DbDriver::Jdbc => None,
        }
    }

    pub fn badge_for_source(source: &DataSource) -> &'static str {
        Self::from_source(source)
            .map(Self::short_tag)
            .unwrap_or_else(|| source.driver.display_name())
    }
}

/// Shared database engine facade owning `ide_db::DbManager`, `ide_ssh::SshManager`,
/// `RedisEngine`, and AIO's WSL-safe `DbSecretStore`.
pub struct DbKernel {
    data_dir: PathBuf,
    ssh: Arc<SshManager>,
    manager: Arc<DbManager>,
    secrets: Arc<DbSecretStore>,
    redis: Arc<RedisEngine>,
}

impl DbKernel {
    pub fn default_data_dir() -> PathBuf {
        dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("all-in-one")
            .join("database")
    }

    pub fn new(data_dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let ssh_secrets = data_dir.join("ssh-secrets.json");
        let ssh = Arc::new(SshManager::new(ssh_secrets));
        let root = data_dir.join("sources");
        let _ = std::fs::create_dir_all(&root);
        let passwords = data_dir.join("db-secrets.json");
        let history = data_dir.join("db-history.json");
        let manager = Arc::new(DbManager::new(root, passwords, history, Arc::clone(&ssh)));
        let secrets = Arc::new(DbSecretStore::new(&data_dir));
        let redis = Arc::new(RedisEngine);
        Self {
            data_dir,
            ssh,
            manager,
            secrets,
            redis,
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn manager(&self) -> &Arc<DbManager> {
        &self.manager
    }

    pub fn ssh(&self) -> &Arc<SshManager> {
        &self.ssh
    }

    pub fn secrets(&self) -> &Arc<DbSecretStore> {
        &self.secrets
    }

    pub fn redis(&self) -> &Arc<RedisEngine> {
        &self.redis
    }

    /// Returns `true` for 3-level engines (`databases() -> schemas() -> tables()`).
    /// 2-level engines (MySQL/TiDB, ClickHouse, SQLite, Oracle) list their databases/schemas
    /// directly via `DbManager::schemas()`.
    pub fn has_database_level(driver: DbDriver) -> bool {
        matches!(
            driver,
            DbDriver::Postgres | DbDriver::SqlServer | DbDriver::Snowflake
        )
    }

    /// Formats the `ide-db` target identifier (`source_id:database`, matching `ide_db::split_target`).
    pub fn target_id(source_id: &str, database: Option<&str>) -> String {
        match database.map(str::trim).filter(|d| !d.is_empty()) {
            Some(db) => format!("{source_id}:{db}"),
            None => source_id.to_owned(),
        }
    }

    /// Splits a SQL script into executable statements using `ide-db`'s dialect-aware splitter.
    pub fn split_statements(sql: &str, driver: DbDriver) -> Vec<SqlStatement> {
        ide_db::split::split(sql, driver)
    }

    /// Picks the statement under `cursor_byte` (UTF-8 byte offset in `sql`), or the nearest
    /// preceding/first statement if the cursor sits on whitespace between statements.
    pub fn statement_at_cursor(
        sql: &str,
        cursor_byte: usize,
        driver: DbDriver,
    ) -> Option<SqlStatement> {
        let statements = Self::split_statements(sql, driver);
        if statements.is_empty() {
            return None;
        }
        let clamped = cursor_byte.min(sql.len());
        let cursor_utf16 = sql[..clamped].encode_utf16().count() as u32;

        // Exact hit inside [from, to] (inclusive so cursor right after statement before `;` matches).
        if let Some(stmt) = statements
            .iter()
            .find(|s| cursor_utf16 >= s.from && cursor_utf16 <= s.to.saturating_add(1))
        {
            return Some(stmt.clone());
        }
        // Otherwise prefer the nearest preceding statement, else the first statement.
        statements
            .iter()
            .rev()
            .find(|s| s.to <= cursor_utf16)
            .or_else(|| statements.first())
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_core::{CancellationToken, IpcPath};
    use ide_db::{CellValue, DbRowEdit};

    #[test]
    fn target_id_matches_ide_db_split_target_and_engine_levels() {
        let target = DbKernel::target_id("src-1", Some("erp_db"));
        assert_eq!(ide_db::split_target(&target), ("src-1", Some("erp_db")));
        assert_eq!(
            ide_db::split_target(&DbKernel::target_id("src-1", None)),
            ("src-1", None)
        );
        assert!(DbKernel::has_database_level(DbDriver::Postgres));
        assert!(DbKernel::has_database_level(DbDriver::SqlServer));
        assert!(!DbKernel::has_database_level(DbDriver::Mysql));
        assert!(!DbKernel::has_database_level(DbDriver::Clickhouse));
        assert!(!DbKernel::has_database_level(DbDriver::Sqlite));
    }

    #[test]
    fn splits_and_picks_statement_at_utf8_cursor() {
        let sql = "SELECT '你好';\nSELECT * FROM orders WHERE id = 1;\nSELECT 3;";
        let stmts = DbKernel::split_statements(sql, DbDriver::Mysql);
        assert_eq!(stmts.len(), 3);

        let mid_second = sql.find("orders").unwrap();
        let picked = DbKernel::statement_at_cursor(sql, mid_second, DbDriver::Mysql).unwrap();
        assert_eq!(picked.text, "SELECT * FROM orders WHERE id = 1");
    }

    #[tokio::test]
    async fn end_to_end_sqlite_introspection_query_paging_edit_ddl_and_explain() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("aio-db-data");
        let db_file = tmp.path().join("sample.sqlite");
        std::fs::File::create(&db_file).unwrap();
        let kernel = DbKernel::new(data_dir);

        let source = DataSource {
            id: "test-sqlite".into(),
            name: "Local Test SQLite".into(),
            driver: DbDriver::Sqlite,
            file: Some(IpcPath::from(db_file.as_path())),
            ..DataSource::default()
        };
        kernel.manager().save_sources(vec![source.clone()]).await.unwrap();

        let version = kernel
            .manager()
            .test(&source, None, None)
            .await
            .unwrap();
        assert!(!version.is_empty(), "expected SQLite version string");

        let cancel = CancellationToken::new();
        kernel
            .manager()
            .execute(
                "test-sqlite",
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL, role TEXT)",
                100,
                &cancel,
            )
            .await
            .unwrap();
        kernel
            .manager()
            .execute(
                "test-sqlite",
                "INSERT INTO users (id, name, role) VALUES (1, 'Alice', 'admin'), (2, 'Bob', 'dev')",
                100,
                &cancel,
            )
            .await
            .unwrap();

        let tables = kernel.manager().tables("test-sqlite", "main").await.unwrap();
        assert!(tables.iter().any(|t| t.name == "users"));

        let details = kernel
            .manager()
            .table_details("test-sqlite", "main", "users")
            .await
            .unwrap();
        assert_eq!(details.columns.len(), 3);
        assert!(details.columns[0].primary_key);

        let ddl = kernel
            .manager()
            .ddl("test-sqlite", "main", "users")
            .await
            .unwrap();
        assert!(ddl.contains("CREATE TABLE"));

        let page = kernel
            .manager()
            .table_page("test-sqlite", "main", "users", None, &[], 0, 50, &cancel)
            .await
            .unwrap();
        assert_eq!(page.result.rows.len(), 2);

        let completion = kernel.manager().completion("test-sqlite").await.unwrap();
        assert!(completion.tables.iter().any(|t| t.name == "users"));

        let edits = vec![DbRowEdit::Update {
            key: vec![CellValue {
                column: "id".into(),
                value: Some("2".into()),
            }],
            values: vec![CellValue {
                column: "role".into(),
                value: Some("lead".into()),
            }],
        }];
        let affected = kernel
            .manager()
            .apply_edits("test-sqlite", "main", "users", &edits)
            .await
            .unwrap();
        assert_eq!(affected, 1);

        let check = kernel
            .manager()
            .execute(
                "test-sqlite",
                "SELECT role FROM users WHERE id = 2",
                10,
                &cancel,
            )
            .await
            .unwrap();
        assert_eq!(check.rows[0][0].as_deref(), Some("lead"));

        let plan = kernel
            .manager()
            .explain("test-sqlite", "SELECT * FROM users WHERE id = 1", &cancel, None)
            .await
            .unwrap();
        assert!(!plan.is_empty());
    }
}
