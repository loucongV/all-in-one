pub mod agents;
pub use agents::{
    AgentConfig, AgentRegistry, AgentSettings, QUOTA_POLL_INTERVAL_SECS, QuotaState,
};
pub mod handoff;
pub mod installer;
pub mod models;
pub mod remote;
pub mod repo;
pub mod service;
pub mod terminal;
pub mod vault;
pub mod wiki;

pub use aio_agent::AgentKind;
pub use installer::{
    AgentInstallEvent, AgentInstallOutcome, AgentInstallSpec, AgentQuickProbe,
    MAX_INSTALL_LOG_LINES, format_login_command, install_spec_for, install_spec_for_platform,
    push_install_log_line, quick_probe_agent, run_agent_install, sanitize_install_log_line,
    should_auto_show_onboarding,
};
pub use handoff::{
    AUTO_SUMMARIZE_TURN_THRESHOLD_DEFAULT, AUTO_SUMMARIZE_TURN_THRESHOLD_MAX,
    AUTO_SUMMARIZE_TURN_THRESHOLD_MIN, AgentThreadState, CachedSessionSummary, HandoffMode,
    SessionMentionInfo, build_handoff_context, build_handoff_summary_prompt,
    build_referenced_session_context, build_session_distill_prompt, clamp_handoff_threshold,
    count_handoff_turns,
};
pub use models::*;
pub use remote::{
    BOT_PROJECT_ID, DEFAULT_ILINK_BASE_URL, QrMatrix, RemoteActivityEntry, RemoteConnectionState,
    RemoteDirection, WeixinRemoteConfig, WeixinRemoteIndicator, WeixinRemoteSnapshot,
    is_internal_project_id,
};
pub use service::{
    CommandOutcome, ExistingWorktreeInfo, PromptDelivery, PromptDispatchOutcome, PromptRequest,
    SessionCommand, SessionWorkdirSpec, SwitchAgentOutcome, WorkbenchService, is_image_path,
    list_workspace_files, normalize_image_payload,
};
pub use vault::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, VaultTerminalContext, extract_command_variables,
    format_vault_entry_for_agent, format_vault_ref_badge, parse_tags,
    rank_terminal_secret_candidates, render_command_template, score_vault_entry,
};
pub use wiki::{
    DiffLineKind, WIKI_PROJECT_ID, WikiAiStreamEvent, WikiAiTaskKind, WikiChangeKind,
    WikiChangeProposal, WikiDiffLine, WikiDocument, WikiDocumentSummary, WikiLinkRef,
    WikiSearchHit, WikiSection, append_log_entry, apply_proposal, build_wiki_ai_prompt,
    collect_staging_proposals, compute_line_diff, create_raw_capture, delete_wiki_document,
    ensure_wiki_layout, extract_secret_refs, extract_wikilinks, list_wiki_documents,
    normalize_wiki_rel_path, parse_frontmatter, prepare_staging_mirror, read_wiki_document,
    resolve_wikilink_path, scan_plaintext_secrets, search_wiki, write_wiki_document,
};
