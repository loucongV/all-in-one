//! `aio-db`: Unified Database Workbench engine combining OpenIDEA's `ide-db` (MySQL, TiDB,
//! PostgreSQL, ClickHouse, SQLite, SQL Server, Oracle) and a native Rust `RedisEngine`
//! (Standalone & Cluster), backed by WSL-safe DPAPI/keyring credential storage and AIO SSH
//! Host tunnel reuse.

pub mod export;
pub mod kernel;
pub mod redis_engine;
pub mod safety;
pub mod secrets;
pub mod ssh_bridge;
pub mod state;

pub use ide_core;
pub use ide_db;
pub use ide_ssh;

pub use kernel::{DbKernel, DbPreset};
pub use redis_engine::{
    ConnectionType, RedisCommandOutput, RedisDeployMode, RedisEngine, RedisKeyDetail,
    RedisKeySummary, RedisKeyTreeNode, RedisScanPage, RedisSource, RedisValue, build_key_tree,
    is_mutating_redis_command, tokenize_redis_command,
};
pub use safety::{SqlRisk, classify_sql_risk};
pub use secrets::DbSecretStore;
pub use ssh_bridge::{MappedSshTunnel, map_aio_host_to_ssh};
pub use state::{
    DEFAULT_PAGE_SIZE, DEFAULT_RESULT_HEIGHT, DEFAULT_RESULT_WIDTH, ResultPaneDock,
    SQL_WORKBENCH_KV_KEY, SavedConsoleTab, SqlWorkbenchStoreState,
};
