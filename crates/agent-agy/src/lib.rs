mod adapter;
mod discovery;

pub use adapter::Agy;
pub use aio_agent_acp::{
    AcpClient as AgyAcpClient, AcpSpawn, InitializeInfo, PromptOutcome, SessionStartResult,
};
pub use aio_agent::types;
pub use aio_platform::worktree;

pub use discovery::{fetch_quota, parse_usage_json, probe_cli_health};
pub use types::*;
pub use worktree::{ChangedFile, RepoKind, WorktreeInfo};
