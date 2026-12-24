pub mod client;
pub mod discovery;
pub mod protocol;
pub use aio_agent::types;
pub use aio_platform::worktree;
mod adapter;
pub use adapter::Agy;

pub use client::{AgyAcpClient, InitializeInfo, PromptOutcome, SessionStartResult};
pub use discovery::{fetch_quota, parse_usage_json, probe_cli_health};
pub use types::*;
pub use worktree::{ChangedFile, RepoKind, WorktreeInfo};
