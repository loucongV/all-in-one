pub mod agents;
pub use agents::{AgentConfig, AgentRegistry, AgentSettings};
pub mod models;
pub mod repo;
pub mod service;
pub mod terminal;
pub mod vault;

pub use aio_agent::AgentKind;
pub use models::*;
pub use service::{
    CommandOutcome, PromptDelivery, PromptDispatchOutcome, SessionCommand, WorkbenchService,
    is_image_path, list_workspace_files, normalize_image_payload,
};
pub use vault::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, VaultTerminalContext, extract_command_variables,
    format_vault_entry_for_agent, format_vault_ref_badge, parse_tags,
    rank_terminal_secret_candidates, render_command_template, score_vault_entry,
};
