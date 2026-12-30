pub mod agents;
pub use agents::{
    AgentConfig, AgentProxyOverride, AgentProxyPolicy, AgentProxySettings, AgentRegistry,
    AgentSettings, ProxyMode, QUOTA_POLL_INTERVAL_SECS, QuotaState, ResolvedAgentProxy,
    redact_proxy_url, validate_proxy_url,
};
pub mod choices;
pub use choices::{
    ChoiceOption, ChoiceQuestion, InteractiveChoicePrompt, last_assistant_reply_awaits_choice,
    parse_interactive_choices,
};
pub mod extensions;
pub use extensions::{
    ExtensionScope, ExtensionsSnapshot, McpServerDraft, McpServerEntry, McpTransport,
    ProjectMcpLoadResult, SkillDraft, SkillEntry, delete_mcp_server, delete_skill,
    format_args_text, format_env_lines, format_header_lines, load_extensions_snapshot,
    parse_args_text, parse_env_lines, parse_header_lines, parse_mcp_json_snippet,
    save_mcp_server, save_skill,
};
pub mod handoff;
pub mod installer;
pub mod iteration;
pub mod mcp_oauth;
pub use mcp_oauth::{
    EnvProxyCache, McpHttpProbeResult, McpHttpProbeStatus, McpOAuthMeta, ResolveTokenError,
    canonical_mcp_url,
};
pub mod models;
pub mod remote;
pub mod repo;
pub mod roles;
pub mod service;
pub mod terminal;
pub mod todo;
pub mod vault;
pub mod wiki;
pub mod workflows;

pub use aio_agent::AgentKind;
pub use installer::{
    AgentInstallEvent, AgentInstallOutcome, AgentInstallSpec, AgentLoginEvent, AgentQuickProbe,
    MAX_INSTALL_LOG_LINES, extract_first_https_url, format_login_command,
    format_login_command_with_proxy, install_spec_for, install_spec_for_platform,
    push_install_log_line, quick_probe_agent, run_agent_install, run_agent_login,
    sanitize_install_log_line, should_auto_show_onboarding,
};
pub use handoff::{
    AUTO_SUMMARIZE_TURN_THRESHOLD_DEFAULT, AUTO_SUMMARIZE_TURN_THRESHOLD_MAX,
    AUTO_SUMMARIZE_TURN_THRESHOLD_MIN, AgentThreadState, CachedSessionSummary, HandoffMode,
    SessionMentionInfo, build_handoff_context, build_handoff_summary_prompt,
    build_referenced_session_context, build_session_distill_prompt, clamp_handoff_threshold,
    count_handoff_turns,
};
pub use iteration::{
    GateMode, IterationRoundSummary, IterationStageSpec, IterationStageState, IterationState,
    IterationStatus, IterationTemplate, StageAdvanceOutcome, StageStatus, StageVerdict,
    TEMPLATE_FOCUSED_REVIEW, TEMPLATE_QUICK_DEV_REVIEW, TEMPLATE_STANDARD_DEV,
    build_iteration_orchestrator_context, builtin_iteration_templates, iteration_template_by_id,
    list_iteration_artifacts, read_iteration_artifact, sanitize_artifact_name,
    write_iteration_artifact,
};
pub use models::*;
pub use roles::{
    BUILTIN_ROLE_ANALYST, BUILTIN_ROLE_COORDINATOR, BUILTIN_ROLE_IDS, BUILTIN_ROLE_IMPLEMENTER,
    BUILTIN_ROLE_REVIEWER, BUILTIN_ROLE_TESTER, RoleColor, RoleDefinition, RoleImportReport,
    RoleKind, RoleMeta, RoleScope, build_role_prompt_block, builtin_role_seed, delete_role,
    delete_role_topic_memory, ensure_builtin_roles_seeded, forget_role_memory,
    import_claude_agents, import_orca_bots, is_builtin_role_id, list_roles, list_roles_in_scope,
    load_role, read_role_memory, reset_builtin_role, resolve_role_mode_for_agent,
    role_injection_fingerprint, sanitize_role_id, sanitize_topic_slug, save_role, save_role_memory,
    write_role_topic_memory,
};
pub use remote::{
    AuthorizedCredentialRef, BOT_PROJECT_ID, CredentialBindingRef, DEFAULT_ILINK_BASE_URL,
    QrMatrix, RemoteActivityEntry, RemoteConnectionState, RemoteDirection, TOOL_DB_QUERY,
    TOOL_EXEC_WITH_SECRETS, TOOL_SSH_EXEC, WeixinRemoteConfig, WeixinRemoteIndicator,
    WeixinRemoteSnapshot, is_internal_project_id,
};
pub use service::{
    CommandOutcome, ExistingWorktreeInfo, PromptDelivery, PromptDispatchOutcome, PromptRequest,
    RemoveSessionReport, SessionCommand, SessionWorkdirSpec, SetSessionRoleOutcome,
    SwitchAgentOutcome, WorkbenchService, is_image_path, list_workspace_files,
    normalize_image_payload,
};
pub use todo::{
    NewTodoInput, TodoItem, TodoPatch, TodoPriority, TodoStatus, build_todo_session_prompt,
    build_todos_session_prompt,
};
pub use vault::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, VaultTerminalContext, extract_command_variables,
    format_vault_entry_for_agent, format_vault_ref_badge, parse_tags,
    rank_terminal_secret_candidates, render_command_template, score_vault_entry,
};
pub use workflows::{
    BUILTIN_WORKFLOW_IDS, WorkflowDefinition, WorkflowMeta, WorkflowStageDef,
    builtin_workflow_seed, delete_workflow, ensure_builtin_workflows_seeded,
    is_builtin_workflow_id, list_workflows, list_workflows_in_scope, load_workflow,
    reset_builtin_workflow, sanitize_workflow_id, save_workflow,
};
pub use wiki::{
    WIKI_PROJECT_ID, WikiAiTaskKind, WikiDocument, WikiDocumentSummary, WikiLinkRef, WikiSearchHit,
    WikiSection, build_wiki_ai_prompt, build_wiki_auto_cluster_prompt,
    compose_wiki_document_with_title, create_raw_capture, decode_wiki_href_display,
    delete_wiki_document, ensure_wiki_layout, extract_secret_refs, extract_wiki_body_without_title,
    extract_wikilinks, list_wiki_documents, normalize_wiki_rel_path, parse_frontmatter,
    parse_secret_href, read_wiki_document, render_wiki_markdown_links, resolve_wiki_href,
    resolve_wikilink_path, sanitize_wiki_title, scan_plaintext_secrets, search_wiki,
    write_wiki_document,
};
