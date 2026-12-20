//! `aio-db`: Database workbench engine wrapping OpenIDEA's `ide-db` (MySQL, TiDB, PostgreSQL,
//! ClickHouse, SQLite, SQL Server, Oracle) with AIO SSH Host tunnel reuse, production write
//! safety guards, and result export helpers.

pub mod export;
pub mod kernel;
pub mod safety;
pub mod ssh_bridge;
pub mod state;

pub use ide_core;
pub use ide_db;
pub use ide_ssh;

pub use kernel::{DbKernel, DbPreset};
pub use safety::{SqlRisk, classify_sql_risk};
pub use ssh_bridge::{MappedSshTunnel, map_aio_host_to_ssh};
pub use state::{DEFAULT_PAGE_SIZE, SQL_WORKBENCH_KV_KEY, SavedConsoleTab, SqlWorkbenchStoreState};
