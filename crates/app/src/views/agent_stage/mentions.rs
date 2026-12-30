//! Unified `@` context mention model & wire formatters for SSH Hosts, Databases (SQL & Redis),
//! and workspace files inside the Agent composer.
//!
//! Security boundary: neither visible chat bubbles nor LLM wire prompts ever contain plaintext
//! passwords or key passphrases. `@主机` / `@数据库` / `@密钥库` only pass non-sensitive metadata
//! plus opaque resource IDs (`host_id` / `db_id` / `vault_id`); actual authentication is performed
//! strictly on the local machine via AIO's session-scoped MCP broker tools.

use aio_platform::ExecutionEnv;
use aio_platform::ssh::Host;
use aio_workbench::{
    CredentialBindingRef, SessionMentionInfo, TOOL_DB_QUERY, TOOL_EXEC_WITH_SECRETS, TOOL_SSH_EXEC,
    TodoItem, VaultEntry, build_todos_session_prompt,
};
use uuid::Uuid;

use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG,
    ACCENT_BLUE_BORDER, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_GREEN_BORDER, ACCENT_PURPLE,
    ACCENT_PURPLE_BG, ACCENT_PURPLE_BORDER, IconName,
};

/// Closed taxonomy of `@` context badges shared by composer chips, persisted timeline badges,
/// and sent-badge click-to-preview resolution (single source of truth for prefixes & styling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextBadgeKind {
    Todo,
    Session,
    Host,
    Database,
    Terminal,
    Vault,
}

#[derive(Debug, Clone, Copy)]
pub struct ContextBadgeVisual {
    pub icon: IconName,
    pub fg: u32,
    pub bg: u32,
    pub border: u32,
}

impl ContextBadgeKind {
    pub const fn storage_prefix(self) -> Option<&'static str> {
        match self {
            Self::Todo => Some("需求: "),
            Self::Session => Some("会话: "),
            Self::Host => Some("主机: "),
            Self::Database => Some("数据库: "),
            Self::Terminal => Some("终端: "),
            Self::Vault => None,
        }
    }

    pub const fn display_prefix(self) -> &'static str {
        match self {
            Self::Todo => "需求 · ",
            Self::Session => "会话 · ",
            Self::Host => "主机 · ",
            Self::Database => "数据库 · ",
            Self::Terminal => "终端 · ",
            Self::Vault => "已引用凭证 · ",
        }
    }

    pub const fn is_previewable(self) -> bool {
        !matches!(self, Self::Terminal)
    }

    pub const fn visual(self) -> ContextBadgeVisual {
        match self {
            Self::Todo => ContextBadgeVisual {
                icon: IconName::Inbox,
                fg: ACCENT_BLUE,
                bg: ACCENT_BLUE_BG,
                border: ACCENT_BLUE_BORDER,
            },
            Self::Session => ContextBadgeVisual {
                icon: IconName::MessagesSquare,
                fg: ACCENT_PURPLE,
                bg: ACCENT_PURPLE_BG,
                border: ACCENT_PURPLE_BORDER,
            },
            Self::Host => ContextBadgeVisual {
                icon: IconName::Server,
                fg: ACCENT_GREEN,
                bg: ACCENT_GREEN_BG,
                border: ACCENT_GREEN_BORDER,
            },
            Self::Database => ContextBadgeVisual {
                icon: IconName::Database,
                fg: ACCENT_BLUE,
                bg: ACCENT_BLUE_BG,
                border: ACCENT_BLUE_BORDER,
            },
            Self::Terminal => ContextBadgeVisual {
                icon: IconName::Terminal,
                fg: ACCENT_BLUE,
                bg: ACCENT_BLUE_BG,
                border: ACCENT_BLUE_BORDER,
            },
            Self::Vault => ContextBadgeVisual {
                icon: IconName::Lock,
                fg: ACCENT_AMBER,
                bg: ACCENT_AMBER_BG,
                border: ACCENT_AMBER_BORDER,
            },
        }
    }
}

/// Parses a persisted masked timeline context badge into its strongly-typed [`ContextBadgeKind`]
/// and stripped payload text.
pub fn parse_context_badge(raw: &str) -> (ContextBadgeKind, &str) {
    for kind in [
        ContextBadgeKind::Todo,
        ContextBadgeKind::Session,
        ContextBadgeKind::Host,
        ContextBadgeKind::Database,
        ContextBadgeKind::Terminal,
    ] {
        if let Some(prefix) = kind.storage_prefix()
            && let Some(rest) = raw.strip_prefix(prefix)
        {
            return (kind, rest);
        }
    }
    (ContextBadgeKind::Vault, raw)
}

/// Read-only snapshot of a configured SQL or Redis data source for `@数据库` completion & AI context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbMentionTarget {
    pub id: String,
    pub name: String,
    pub engine_label: String,
    pub endpoint: String,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    pub username: String,
    pub file_path: String,
    pub url: String,
    pub socket_path: String,
    pub cluster_nodes: String,
    pub is_redis: bool,
    pub redis_cluster: bool,
    pub read_only: bool,
    pub tls: bool,
    pub tags: Vec<String>,
    pub ssh_host_id: Option<Uuid>,
    pub custom_ssh_endpoint: Option<String>,
}

/// Unified autocomplete item shown in the composer `@` popup.
#[derive(Debug, Clone)]
pub enum AtMentionSuggestion {
    Todo(TodoItem),
    Session(SessionMentionInfo),
    Host(Host),
    Database(DbMentionTarget),
    Secret(VaultEntry),
    File(String),
}

/// Attached To-Do, Session, SSH Host, Database, or Terminal output chip held in the composer
/// above the text input until prompt dispatch.
#[derive(Debug, Clone)]
pub enum PendingContextRef {
    Todo(TodoItem),
    Session(SessionMentionInfo),
    Host(Host),
    Database(DbMentionTarget),
    Terminal(crate::views::terminal::TerminalSelectionPayload),
}

impl PendingContextRef {
    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Todo(a), Self::Todo(b)) => a.id == b.id,
            (Self::Session(a), Self::Session(b)) => a.id == b.id,
            (Self::Host(a), Self::Host(b)) => a.id == b.id,
            (Self::Database(a), Self::Database(b)) => a.id == b.id,
            (Self::Terminal(a), Self::Terminal(b)) => {
                a.environment == b.environment && a.cwd == b.cwd && a.text == b.text
            }
            _ => false,
        }
    }

    pub fn chip_label(&self) -> String {
        match self {
            Self::Todo(t) => format!("[{}] {}", t.priority.label(), t.title),
            Self::Session(s) => format!("{} · {}轮", s.title, s.turn_count),
            Self::Host(h) => format!("{} · {}", h.name, h.endpoint()),
            Self::Database(d) => {
                if d.endpoint.is_empty() {
                    format!("{} · {}", d.engine_label, d.name)
                } else {
                    format!("{} · {} ({})", d.engine_label, d.name, d.endpoint)
                }
            }
            Self::Terminal(t) => t.chip_label(),
        }
    }

    pub fn tooltip_text(&self) -> String {
        match self {
            Self::Todo(_) => "点击预览需求详情 · 发送时自动注入完整需求上下文".to_owned(),
            Self::Session(_) => "点击预览会话记录 · 发送时自动带入历史上下文".to_owned(),
            Self::Host(_) => "点击预览主机信息 · 发送时仅传元数据，凭据由本地 MCP 托管执行".to_owned(),
            Self::Database(_) => "点击预览数据库信息 · 发送时仅传元数据，凭据由本地 MCP 托管执行".to_owned(),
            Self::Terminal(t) => format!(
                "点击预览终端片段 · {} ({} 行)",
                t.environment,
                t.line_count()
            ),
        }
    }

    pub const fn badge_kind(&self) -> ContextBadgeKind {
        match self {
            Self::Todo(_) => ContextBadgeKind::Todo,
            Self::Session(_) => ContextBadgeKind::Session,
            Self::Host(_) => ContextBadgeKind::Host,
            Self::Database(_) => ContextBadgeKind::Database,
            Self::Terminal(_) => ContextBadgeKind::Terminal,
        }
    }

    /// Safe masked badge persisted into the visible timeline (never includes passwords/keys).
    pub fn masked_badge(&self) -> String {
        let prefix = self.badge_kind().storage_prefix().unwrap_or_default();
        match self {
            Self::Todo(t) => format!("{prefix}[{}] {}", t.priority.label(), t.title),
            Self::Session(s) => {
                if s.project_name.is_empty() {
                    format!("{prefix}{} ({}轮)", s.title, s.turn_count)
                } else {
                    format!("{prefix}{} [{} · {}轮]", s.title, s.project_name, s.turn_count)
                }
            }
            Self::Host(h) => format!("{prefix}{} ({})", h.name, h.endpoint()),
            Self::Database(d) => {
                let safe_ep = aio_db::sanitize_connection_url(&d.endpoint);
                if safe_ep.is_empty() {
                    format!("{prefix}[{}] {}", d.engine_label, d.name)
                } else {
                    format!("{prefix}[{}] {} ({safe_ep})", d.engine_label, d.name)
                }
            }
            Self::Terminal(t) => format!("{prefix}{} ({}行)", t.environment, t.line_count()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MentionFilterScope<'a> {
    TodosOnly(&'a str),
    SessionsOnly(&'a str),
    HostsOnly(&'a str),
    DatabasesOnly(&'a str),
    SecretsOnly(&'a str),
    All(&'a str),
}

fn parse_mention_scope(raw_query: &str) -> MentionFilterScope<'_> {
    let trimmed = raw_query.trim();
    for prefix in ["需求", "待办", "todo", "backlog", "task"] {
        if let Some(rest) = strip_prefix_case_insensitive(trimmed, prefix) {
            let sub = rest.trim_start_matches([':', '：', '/', '-']).trim();
            return MentionFilterScope::TodosOnly(sub);
        }
    }
    for prefix in ["会话", "对话", "session", "chat"] {
        if let Some(rest) = strip_prefix_case_insensitive(trimmed, prefix) {
            let sub = rest.trim_start_matches([':', '：', '/', '-']).trim();
            return MentionFilterScope::SessionsOnly(sub);
        }
    }
    for prefix in ["主机", "host", "ssh"] {
        if let Some(rest) = strip_prefix_case_insensitive(trimmed, prefix) {
            let sub = rest.trim_start_matches([':', '：', '/', '-']).trim();
            return MentionFilterScope::HostsOnly(sub);
        }
    }
    for prefix in ["数据库", "database", "db", "sql", "redis", "库"] {
        if let Some(rest) = strip_prefix_case_insensitive(trimmed, prefix) {
            let sub = rest.trim_start_matches([':', '：', '/', '-']).trim();
            return MentionFilterScope::DatabasesOnly(sub);
        }
    }
    for prefix in [
        "凭据", "凭证", "密钥", "密码", "片段", "命令", "secret", "vault", "token", "snippet",
        "cmd",
    ] {
        if let Some(rest) = strip_prefix_case_insensitive(trimmed, prefix) {
            let sub = rest.trim_start_matches([':', '：', '/', '-']).trim();
            return MentionFilterScope::SecretsOnly(sub);
        }
    }
    MentionFilterScope::All(trimmed)
}

fn strip_prefix_case_insensitive<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if text.is_ascii() && prefix.is_ascii() {
        let len = prefix.len();
        if text.len() >= len && text[..len].eq_ignore_ascii_case(prefix) {
            return Some(&text[len..]);
        }
        return None;
    }
    text.strip_prefix(prefix)
}

fn score_host(host: &Host, q_lower: &str) -> Option<u8> {
    if q_lower.is_empty() {
        return Some(if host.favorite { 0 } else { 1 });
    }
    let name = host.name.to_lowercase();
    let addr = host.address.to_lowercase();
    let user = host.user.to_lowercase();
    let group = host.group.to_lowercase();
    if name.starts_with(q_lower) || addr.starts_with(q_lower) {
        Some(0)
    } else if name.contains(q_lower) || addr.contains(q_lower) || user.contains(q_lower) {
        Some(1)
    } else if group.contains(q_lower)
        || host.tags.iter().any(|t| t.to_lowercase().contains(q_lower))
        || host.notes.to_lowercase().contains(q_lower)
    {
        Some(2)
    } else {
        None
    }
}

fn score_database(db: &DbMentionTarget, q_lower: &str) -> Option<u8> {
    if q_lower.is_empty() {
        return Some(0);
    }
    let name = db.name.to_lowercase();
    let engine = db.engine_label.to_lowercase();
    let host = db.host.to_lowercase();
    let database = db.database.to_lowercase();
    let endpoint = db.endpoint.to_lowercase();
    if name.starts_with(q_lower) || engine.starts_with(q_lower) {
        Some(0)
    } else if name.contains(q_lower)
        || endpoint.contains(q_lower)
        || host.contains(q_lower)
        || database.contains(q_lower)
        || engine.contains(q_lower)
    {
        Some(1)
    } else if db.tags.iter().any(|t| t.to_lowercase().contains(q_lower)) {
        Some(2)
    } else {
        None
    }
}

fn score_secret(entry: &VaultEntry, q_lower: &str) -> Option<u8> {
    if q_lower.is_empty() {
        return Some(if entry.pinned { 0 } else { 1 });
    }
    let title = entry.title.to_lowercase();
    let user = entry.username.to_lowercase();
    let target = entry.target.to_lowercase();
    if title.starts_with(q_lower) {
        Some(0)
    } else if title.contains(q_lower) || user.contains(q_lower) || target.contains(q_lower) {
        Some(1)
    } else if entry.tags.iter().any(|t| t.to_lowercase().contains(q_lower))
        || entry
            .env
            .is_some_and(|e| e.label_zh().to_lowercase().contains(q_lower))
        || entry.content.to_lowercase().contains(q_lower)
    {
        Some(2)
    } else {
        None
    }
}

fn score_session(
    sess: &SessionMentionInfo,
    current_project_id: Option<&str>,
    q_lower: &str,
) -> Option<(u8, u8)> {
    let project_tier = if current_project_id == Some(sess.project_id.as_str()) {
        0
    } else {
        1
    };
    if q_lower.is_empty() {
        return Some((project_tier, if sess.pinned { 0 } else { 1 }));
    }
    let title = sess.title.to_lowercase();
    let project = sess.project_name.to_lowercase();
    let branch = sess
        .worktree_branch
        .as_deref()
        .unwrap_or_default()
        .to_lowercase();
    let match_tier = if title.starts_with(q_lower) {
        0
    } else if title.contains(q_lower) || branch.contains(q_lower) {
        1
    } else if project.contains(q_lower) {
        2
    } else {
        return None;
    };
    Some((project_tier, match_tier))
}

type TodoMentionRank = (u8, u8, u8, u8);

fn score_todo(
    todo: &TodoItem,
    current_project_id: Option<&str>,
    q_lower: &str,
    include_closed: bool,
) -> Option<TodoMentionRank> {
    if !include_closed && !todo.status.is_open() {
        return None;
    }
    let open_tier = if todo.status.is_open() { 0 } else { 1 };
    let project_tier = match (current_project_id, todo.project_id.as_deref()) {
        (Some(cur), Some(pid)) if cur == pid => 0,
        (_, None) => 1,
        _ => 2,
    };
    if q_lower.is_empty() {
        return Some((open_tier, project_tier, todo.priority.rank(), 0));
    }
    let title = todo.title.to_lowercase();
    let match_tier = if title.starts_with(q_lower) {
        0
    } else if title.contains(q_lower) {
        1
    } else if todo.tags.iter().any(|t| t.to_lowercase().contains(q_lower))
        || todo.detail.to_lowercase().contains(q_lower)
        || todo
            .related_files
            .iter()
            .any(|f| f.to_lowercase().contains(q_lower))
    {
        2
    } else {
        return None;
    };
    Some((open_tier, project_tier, match_tier, todo.priority.rank()))
}

/// Builds ranked unified `@` completion items across To-Do items, Sessions, SSH Hosts,
/// Databases, Secrets, and workspace files.
#[allow(clippy::too_many_arguments)]
pub fn build_at_mention_suggestions(
    query: &str,
    todos: &[TodoItem],
    hosts: &[Host],
    dbs: &[DbMentionTarget],
    secrets: &[VaultEntry],
    sessions: &[SessionMentionInfo],
    current_project_id: Option<&str>,
    files: &[String],
) -> Vec<AtMentionSuggestion> {
    let sort_todos = |matched: &mut Vec<(TodoMentionRank, &TodoItem)>| {
        matched.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
    };
    let sort_sessions = |matched: &mut Vec<((u8, u8), &SessionMentionInfo)>| {
        matched.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.pinned.cmp(&a.1.pinned))
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
    };

    match parse_mention_scope(query) {
        MentionFilterScope::TodosOnly(sub) => {
            let q = sub.to_lowercase();
            let mut matched: Vec<(TodoMentionRank, &TodoItem)> = todos
                .iter()
                .filter_map(|t| score_todo(t, current_project_id, &q, true).map(|rank| (rank, t)))
                .collect();
            sort_todos(&mut matched);
            matched
                .into_iter()
                .take(30)
                .map(|(_, t)| AtMentionSuggestion::Todo(t.clone()))
                .collect()
        }
        MentionFilterScope::SessionsOnly(sub) => {
            let q = sub.to_lowercase();
            let mut matched: Vec<((u8, u8), &SessionMentionInfo)> = sessions
                .iter()
                .filter_map(|s| score_session(s, current_project_id, &q).map(|rank| (rank, s)))
                .collect();
            sort_sessions(&mut matched);
            matched
                .into_iter()
                .take(30)
                .map(|(_, s)| AtMentionSuggestion::Session(s.clone()))
                .collect()
        }
        MentionFilterScope::HostsOnly(sub) => {
            let q = sub.to_lowercase();
            let mut matched: Vec<(u8, &Host)> = hosts
                .iter()
                .filter_map(|h| score_host(h, &q).map(|rank| (rank, h)))
                .collect();
            matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
            matched
                .into_iter()
                .take(30)
                .map(|(_, h)| AtMentionSuggestion::Host(h.clone()))
                .collect()
        }
        MentionFilterScope::DatabasesOnly(sub) => {
            let q = sub.to_lowercase();
            let mut matched: Vec<(u8, &DbMentionTarget)> = dbs
                .iter()
                .filter_map(|d| score_database(d, &q).map(|rank| (rank, d)))
                .collect();
            matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
            matched
                .into_iter()
                .take(30)
                .map(|(_, d)| AtMentionSuggestion::Database(d.clone()))
                .collect()
        }
        MentionFilterScope::SecretsOnly(sub) => {
            let q = sub.to_lowercase();
            let mut matched: Vec<(u8, &VaultEntry)> = secrets
                .iter()
                .filter_map(|e| score_secret(e, &q).map(|rank| (rank, e)))
                .collect();
            matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)));
            matched
                .into_iter()
                .take(30)
                .map(|(_, e)| AtMentionSuggestion::Secret(e.clone()))
                .collect()
        }
        MentionFilterScope::All(sub) => {
            let q = sub.to_lowercase();
            let mut out = Vec::new();

            let mut matched_todos: Vec<(TodoMentionRank, &TodoItem)> = todos
                .iter()
                .filter_map(|t| {
                    score_todo(t, current_project_id, &q, !q.is_empty()).map(|rank| (rank, t))
                })
                .collect();
            sort_todos(&mut matched_todos);
            let todo_limit = if q.is_empty() { 4 } else { 8 };
            for (_, t) in matched_todos.into_iter().take(todo_limit) {
                out.push(AtMentionSuggestion::Todo(t.clone()));
            }

            let mut matched_sessions: Vec<((u8, u8), &SessionMentionInfo)> = sessions
                .iter()
                .filter_map(|s| score_session(s, current_project_id, &q).map(|rank| (rank, s)))
                .collect();
            sort_sessions(&mut matched_sessions);
            let session_limit = if q.is_empty() { 4 } else { 8 };
            for (_, s) in matched_sessions.into_iter().take(session_limit) {
                out.push(AtMentionSuggestion::Session(s.clone()));
            }

            let mut matched_hosts: Vec<(u8, &Host)> = hosts
                .iter()
                .filter_map(|h| score_host(h, &q).map(|rank| (rank, h)))
                .collect();
            matched_hosts.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
            let host_limit = if q.is_empty() { 5 } else { 10 };
            for (_, h) in matched_hosts.into_iter().take(host_limit) {
                out.push(AtMentionSuggestion::Host(h.clone()));
            }

            let mut matched_dbs: Vec<(u8, &DbMentionTarget)> = dbs
                .iter()
                .filter_map(|d| score_database(d, &q).map(|rank| (rank, d)))
                .collect();
            matched_dbs.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
            let db_limit = if q.is_empty() { 5 } else { 10 };
            for (_, d) in matched_dbs.into_iter().take(db_limit) {
                out.push(AtMentionSuggestion::Database(d.clone()));
            }

            let mut matched_secrets: Vec<(u8, &VaultEntry)> = secrets
                .iter()
                .filter_map(|e| score_secret(e, &q).map(|rank| (rank, e)))
                .collect();
            matched_secrets.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.title.cmp(&b.1.title)));
            let secret_limit = if q.is_empty() { 5 } else { 10 };
            for (_, e) in matched_secrets.into_iter().take(secret_limit) {
                out.push(AtMentionSuggestion::Secret(e.clone()));
            }

            let mut matched_files: Vec<(u8, &String)> = files
                .iter()
                .filter_map(|rel| {
                    let lower = rel.to_lowercase();
                    let fname = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
                    if q.is_empty() || fname.starts_with(&q) {
                        Some((0, rel))
                    } else if lower.starts_with(&q) {
                        Some((1, rel))
                    } else if lower.contains(&q) {
                        Some((2, rel))
                    } else {
                        None
                    }
                })
                .collect();
            matched_files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            let remaining = 40usize.saturating_sub(out.len());
            for (_, f) in matched_files.into_iter().take(remaining) {
                out.push(AtMentionSuggestion::File(f.clone()));
            }

            out
        }
    }
}

/// Formats one or multiple attached To-Do items into the Agent wire payload.
///
/// When the user sends attached requirements without extra text, reuses the direct
/// implementation prompt (`build_todos_session_prompt`); when paired with custom user
/// instructions, frames them as reference context blocks so the user's intent drives action.
pub fn format_todos_for_agent(todos: &[TodoItem], has_user_text: bool) -> String {
    if todos.is_empty() {
        return String::new();
    }
    if !has_user_text {
        return build_todos_session_prompt(todos);
    }
    let mut blocks = Vec::with_capacity(todos.len());
    for item in todos {
        let mut lines = vec![
            "[引用需求池待办]".to_owned(),
            format!("- 标题: {}", item.title),
            format!(
                "- 状态: {} · {}优先级",
                item.status.label(),
                item.priority.label()
            ),
        ];
        if !item.tags.is_empty() {
            lines.push(format!("- 标签: {}", item.tags.join(", ")));
        }
        if !item.detail.trim().is_empty() {
            lines.push("- 需求描述:".to_owned());
            lines.push(item.detail.trim().to_owned());
        }
        if !item.related_files.is_empty() {
            lines.push("- 关联文件:".to_owned());
            for f in &item.related_files {
                lines.push(format!("  - {f}"));
            }
        }
        blocks.push(lines.join("\n"));
    }
    blocks.join("\n\n")
}

/// Formats an SSH Host into a zero-plaintext Agent wire block containing non-sensitive
/// metadata, its `host_id`, and local MCP broker execution instructions.
pub fn format_host_for_agent(host: &Host) -> String {
    let mut lines = vec![
        "[引用 SSH 主机上下文]".to_owned(),
        format!("- host_id: {}", host.id),
        format!("- 名称: {}", host.name),
        format!("- 地址 (IP/Host): {}", host.address),
        format!("- 端口: {}", host.port),
    ];
    if !host.user.trim().is_empty() {
        lines.push(format!("- 用户名: {}", host.user.trim()));
    }
    lines.push(format!("- 认证方式: {}", host.auth.label()));
    if !host.identity.trim().is_empty() {
        lines.push(format!("- 私钥路径: {}", host.identity.trim()));
    }
    match &host.env {
        ExecutionEnv::Local => {}
        ExecutionEnv::Wsl { distro } => {
            lines.push(format!("- 连接环境: WSL ({distro})"));
        }
    }
    if !host.group.trim().is_empty() {
        lines.push(format!("- 分组: {}", host.group.trim()));
    }
    if !host.tags.is_empty() {
        lines.push(format!("- 标签: {}", host.tags.join(", ")));
    }
    if !host.notes.trim().is_empty() {
        lines.push(format!("- 备注: {}", host.notes.trim()));
    }
    let cred_state = if host.credential.is_some() {
        "已保存安全凭据（本地托管，不传明文）"
    } else if host.supports_noninteractive_auth() {
        "使用免密私钥或 SSH Agent"
    } else {
        "未保存密码"
    };
    let host_ref = CredentialBindingRef::Host(host.id).to_wire_ref();
    lines.push(format!("- 凭据状态: {cred_state}"));
    lines.push(format!(
        "- 安全执行说明: 远端执行命令请调用 MCP 工具 `{TOOL_SSH_EXEC}(host_id=\"{}\", command=\"...\")`；如需在本地脚本中使用主机密码，请调用 `{TOOL_EXEC_WITH_SECRETS}(command=\"...\", env_bindings={{\"SSH_PASS\": \"{host_ref}\"}})`（由 AIO 通过内存环境变量注入，严禁要求用户粘贴明文密码）。",
        host.id
    ));
    lines.join("\n")
}

/// Formats a SQL / Redis database connection (plus optional linked SSH tunnel metadata)
/// into a zero-plaintext Agent wire block with `db_id` and local MCP broker instructions.
pub fn format_database_for_agent(
    db: &DbMentionTarget,
    linked_ssh: Option<&Host>,
) -> String {
    let mut lines = vec![
        "[引用数据库上下文]".to_owned(),
        format!("- db_id: {}", db.id),
        format!("- 名称: {}", db.name),
        format!("- 引擎类型: {}", db.engine_label),
    ];
    if !db.file_path.trim().is_empty() {
        lines.push(format!("- 数据库文件: {}", db.file_path.trim()));
    } else if !db.url.trim().is_empty() {
        lines.push(format!(
            "- 连接 URL: {}",
            aio_db::sanitize_connection_url(&db.url)
        ));
    } else if !db.socket_path.trim().is_empty() {
        lines.push(format!("- Unix Socket: {}", db.socket_path.trim()));
    } else if db.redis_cluster && !db.cluster_nodes.trim().is_empty() {
        lines.push(format!("- Cluster 节点: {}", db.cluster_nodes.trim()));
    } else {
        if !db.host.trim().is_empty() {
            lines.push(format!("- 主机地址: {}", db.host.trim()));
        }
        if let Some(port) = db.port {
            lines.push(format!("- 端口: {port}"));
        }
    }
    if !db.database.trim().is_empty() {
        let label = if db.is_redis { "Redis DB" } else { "默认数据库" };
        lines.push(format!("- {label}: {}", db.database.trim()));
    }
    if !db.username.trim().is_empty() {
        lines.push(format!("- 用户名: {}", db.username.trim()));
    }
    if db.tls {
        lines.push("- TLS: 已启用".to_owned());
    }
    if db.read_only {
        lines.push("- 模式: 只读（请勿执行写入/DDL 变更）".to_owned());
    }
    if !db.tags.is_empty() {
        lines.push(format!("- 标签: {}", db.tags.join(", ")));
    }
    if let Some(ssh_host) = linked_ssh {
        lines.push("- 关联 SSH 跳板机:".to_owned());
        lines.push(format!("  - host_id: {}", ssh_host.id));
        lines.push(format!("  - 主机: {} ({})", ssh_host.name, ssh_host.endpoint()));
        lines.push(format!("  - 认证方式: {}", ssh_host.auth.label()));
        if !ssh_host.identity.trim().is_empty() {
            lines.push(format!("  - 私钥路径: {}", ssh_host.identity.trim()));
        }
    } else if let Some(custom) = db.custom_ssh_endpoint.as_deref() {
        lines.push(format!("- SSH 隧道: {custom}"));
    }
    let db_ref = CredentialBindingRef::Database(db.id.clone()).to_wire_ref();
    lines.push(format!(
        "- 安全执行说明: 数据库与跳板机凭据由 AIO 本地托管且不向模型暴露明文；执行 SQL/Redis 查询请优先调用 MCP 工具 `{TOOL_DB_QUERY}(db_id=\"{}\", query=\"...\")`；如需在本地 Python/Shell 脚本中直连，请调用 `{TOOL_EXEC_WITH_SECRETS}(command=\"...\", env_bindings={{\"DB_PASS\": \"{db_ref}\"}})`（由 AIO 通过内存环境变量注入）。",
        db.id
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_platform::ssh::Auth;
    use aio_workbench::VaultEntryKind;

    fn sample_host() -> Host {
        Host {
            name: "prod-gateway".into(),
            address: "10.0.1.8".into(),
            port: 22,
            user: "ops".into(),
            auth: Auth::Password,
            group: "生产集群".into(),
            tags: vec!["prod".into(), "k8s".into()],
            ..Host::default()
        }
    }

    fn sample_db() -> DbMentionTarget {
        DbMentionTarget {
            id: "db-1".into(),
            name: "订单主库".into(),
            engine_label: "MySQL".into(),
            endpoint: "10.0.2.9:3306/orders".into(),
            host: "10.0.2.9".into(),
            port: Some(3306),
            database: "orders".into(),
            username: "app_ro".into(),
            file_path: String::new(),
            url: String::new(),
            socket_path: String::new(),
            cluster_nodes: String::new(),
            is_redis: false,
            redis_cluster: false,
            read_only: true,
            tls: false,
            tags: vec!["prod".into()],
            ssh_host_id: None,
            custom_ssh_endpoint: None,
        }
    }

    #[test]
    fn filters_hosts_and_databases_by_chinese_and_english_prefixes() {
        let hosts = vec![sample_host()];
        let dbs = vec![sample_db()];
        let secrets = vec![
            VaultEntry {
                id: "sec-1".into(),
                kind: VaultEntryKind::Secret,
                title: "服务器密码".into(),
                env: None,
                tags: vec!["sudo".into()],
                pinned: false,
                username: "root".into(),
                target: "10.0.1.8".into(),
                content: String::new(),
                notes: String::new(),
                terminal_binding: None,
                has_secret: true,
                extra_secret_labels: Vec::new(),
                use_count: 0,
                last_used_at: None,
                created_at: String::new(),
                updated_at: String::new(),
            },
            VaultEntry {
                id: "cmd-1".into(),
                kind: VaultEntryKind::Command,
                title: "重启网关".into(),
                env: None,
                tags: vec!["ops".into()],
                pinned: false,
                username: String::new(),
                target: String::new(),
                content: "systemctl restart gateway".into(),
                notes: String::new(),
                terminal_binding: None,
                has_secret: false,
                extra_secret_labels: Vec::new(),
                use_count: 0,
                last_used_at: None,
                created_at: String::new(),
                updated_at: String::new(),
            },
        ];
        let sessions = vec![
            SessionMentionInfo {
                id: "s-other".into(),
                title: "其他项目架构".into(),
                project_id: "p2".into(),
                project_name: "支付系统".into(),
                agent_kind: aio_workbench::AgentKind::Codex,
                worktree_branch: Some("feat/pay".into()),
                turn_count: 14,
                pinned: true,
                updated_at: "2026-12-22T10:00:00Z".into(),
            },
            SessionMentionInfo {
                id: "s-cur".into(),
                title: "订单重构方案".into(),
                project_id: "p1".into(),
                project_name: "金融".into(),
                agent_kind: aio_workbench::AgentKind::Agy,
                worktree_branch: None,
                turn_count: 6,
                pinned: false,
                updated_at: "2026-12-22T09:00:00Z".into(),
            },
        ];
        let files = vec!["src/main.rs".into(), "README.md".into()];
        let todos = vec![
            TodoItem {
                id: "t-open".into(),
                project_id: Some("p1".into()),
                title: "重构工作负载协议".into(),
                detail: "移除控制面业务语义".into(),
                status: aio_workbench::TodoStatus::Backlog,
                priority: aio_workbench::TodoPriority::High,
                tags: vec!["architecture".into()],
                source_session_id: None,
                linked_session_id: None,
                related_files: vec!["workhub-agent/workload.go".into()],
                created_at: "2026-12-27T01:00:00Z".into(),
                updated_at: "2026-12-27T02:00:00Z".into(),
            },
            TodoItem {
                id: "t-done".into(),
                project_id: Some("p2".into()),
                title: "历史已完成需求".into(),
                detail: String::new(),
                status: aio_workbench::TodoStatus::Done,
                priority: aio_workbench::TodoPriority::Low,
                tags: Vec::new(),
                source_session_id: None,
                linked_session_id: None,
                related_files: Vec::new(),
                created_at: "2026-12-20T01:00:00Z".into(),
                updated_at: "2026-12-20T02:00:00Z".into(),
            },
        ];

        let only_todos = build_at_mention_suggestions(
            "需求",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(only_todos.len(), 2);
        assert!(matches!(&only_todos[0], AtMentionSuggestion::Todo(t) if t.id == "t-open"));

        let filtered_todo = build_at_mention_suggestions(
            "todo:工作负载",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_todo.len(), 1);
        assert!(matches!(&filtered_todo[0], AtMentionSuggestion::Todo(t) if t.id == "t-open"));

        let only_sessions = build_at_mention_suggestions(
            "会话",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(only_sessions.len(), 2);
        // Current project session ranks ahead of cross-project session even if cross-project is pinned
        assert!(
            matches!(&only_sessions[0], AtMentionSuggestion::Session(s) if s.id == "s-cur")
        );
        assert!(
            matches!(&only_sessions[1], AtMentionSuggestion::Session(s) if s.id == "s-other")
        );

        let only_hosts = build_at_mention_suggestions(
            "主机",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(only_hosts.len(), 1);
        assert!(matches!(only_hosts[0], AtMentionSuggestion::Host(_)));

        let filtered_host = build_at_mention_suggestions(
            "host:10.0.1",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_host.len(), 1);
        assert!(matches!(filtered_host[0], AtMentionSuggestion::Host(_)));

        let only_dbs = build_at_mention_suggestions(
            "数据库",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(only_dbs.len(), 1);
        assert!(matches!(only_dbs[0], AtMentionSuggestion::Database(_)));

        let filtered_db = build_at_mention_suggestions(
            "db:orders",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_db.len(), 1);
        assert!(matches!(filtered_db[0], AtMentionSuggestion::Database(_)));

        let only_secrets = build_at_mention_suggestions(
            "凭据",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(only_secrets.len(), 2);
        assert!(matches!(only_secrets[0], AtMentionSuggestion::Secret(_)));

        let filtered_secret = build_at_mention_suggestions(
            "secret:服务器",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_secret.len(), 1);
        assert!(matches!(filtered_secret[0], AtMentionSuggestion::Secret(_)));

        let filtered_cmd = build_at_mention_suggestions(
            "命令:systemctl",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_cmd.len(), 1);
        assert!(matches!(filtered_cmd[0], AtMentionSuggestion::Secret(_)));

        // Empty query includes only open todos (1) + 2 sessions + 1 host + 1 db + 2 secrets + 2 files = 9
        let empty_all = build_at_mention_suggestions(
            "",
            &todos,
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(empty_all.len(), 9);
        assert!(matches!(&empty_all[0], AtMentionSuggestion::Todo(t) if t.id == "t-open"));

        let todo_ref = PendingContextRef::Todo(todos[0].clone());
        assert_eq!(todo_ref.chip_label(), "[高] 重构工作负载协议");
        assert_eq!(todo_ref.masked_badge(), "需求: [高] 重构工作负载协议");
        assert!(format_todos_for_agent(&todos[..1], false).contains("请协助实现以下需求池待办"));
        assert!(format_todos_for_agent(&todos[..1], true).contains("[引用需求池待办]"));
    }

    #[test]
    fn formats_host_and_database_wire_payload_without_plaintext_secrets() {
        let host = sample_host();
        let db = sample_db();

        let host_badge = PendingContextRef::Host(host.clone()).masked_badge();
        assert!(host_badge.contains("prod-gateway"));
        assert!(!host_badge.contains("SuperSecret#1"));

        let host_wire = format_host_for_agent(&host);
        assert!(host_wire.contains(&host.id.to_string()));
        assert!(host_wire.contains("10.0.1.8"));
        assert!(host_wire.contains("ops"));
        assert!(host_wire.contains("aio_ssh_exec"));
        assert!(host_wire.contains("aio_exec_with_secrets"));

        let db_badge = PendingContextRef::Database(db.clone()).masked_badge();
        assert!(db_badge.contains("MySQL"));
        assert!(!db_badge.contains("DbPass#2"));

        let db_wire = format_database_for_agent(&db, Some(&host));
        assert!(db_wire.contains(&db.id));
        assert!(db_wire.contains(&host.id.to_string()));
        assert!(db_wire.contains("10.0.2.9"));
        assert!(db_wire.contains("orders"));
        assert!(db_wire.contains("只读"));
        assert!(db_wire.contains("aio_db_query"));
        assert!(db_wire.contains("aio_exec_with_secrets"));

        // UrlOnly DB with embedded credentials MUST strip password & query from badge and wire text.
        let mut url_db = db.clone();
        url_db.url = "postgres://admin:S3cr3tPass!@prod-db.internal:5432/orders?password=leak".into();
        url_db.endpoint = url_db.url.clone();
        let url_badge = PendingContextRef::Database(url_db.clone()).masked_badge();
        assert!(!url_badge.contains("S3cr3tPass!"));
        assert!(!url_badge.contains("password=leak"));
        assert!(url_badge.contains("postgres://prod-db.internal:5432/orders"));

        let url_wire = format_database_for_agent(&url_db, None);
        assert!(!url_wire.contains("S3cr3tPass!"));
        assert!(!url_wire.contains("password=leak"));
        assert!(url_wire.contains("postgres://prod-db.internal:5432/orders"));

        let term_ref = PendingContextRef::Terminal(
            crate::views::terminal::TerminalSelectionPayload {
                text: "error[E0382]: borrow of moved value\n  --> src/main.rs:12:5".to_owned(),
                environment: "WSL · Ubuntu-24.04".to_owned(),
                cwd: Some("/home/dev/project".to_owned()),
                ssh_host: None,
            },
        );
        assert_eq!(term_ref.chip_label(), "WSL · Ubuntu-24.04 · 2行");
        assert_eq!(term_ref.masked_badge(), "终端: WSL · Ubuntu-24.04 (2行)");
        assert!(term_ref.tooltip_text().contains("点击预览终端片段"));
        assert!(term_ref.same_target(&term_ref.clone()));

        // Round-trip contract: every PendingContextRef masked_badge parses back to its exact kind.
        let todo_item = TodoItem {
            id: "t1".into(),
            project_id: None,
            title: "支持批量派发".into(),
            detail: String::new(),
            status: aio_workbench::TodoStatus::Backlog,
            priority: aio_workbench::TodoPriority::High,
            tags: Vec::new(),
            source_session_id: None,
            linked_session_id: None,
            related_files: Vec::new(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        let session_info = SessionMentionInfo {
            id: "s1".into(),
            project_id: "p1".into(),
            project_name: "aio".into(),
            title: "性能优化".into(),
            agent_kind: aio_agent::AgentKind::Codex,
            worktree_branch: None,
            turn_count: 4,
            pinned: false,
            updated_at: String::new(),
        };
        for (ctx_ref, expected_kind) in [
            (PendingContextRef::Todo(todo_item), ContextBadgeKind::Todo),
            (
                PendingContextRef::Session(session_info),
                ContextBadgeKind::Session,
            ),
            (PendingContextRef::Host(host), ContextBadgeKind::Host),
            (PendingContextRef::Database(db), ContextBadgeKind::Database),
            (term_ref, ContextBadgeKind::Terminal),
        ] {
            let badge = ctx_ref.masked_badge();
            let (parsed_kind, payload) = parse_context_badge(&badge);
            assert_eq!(parsed_kind, expected_kind);
            assert!(!payload.is_empty());
        }
        assert_eq!(
            parse_context_badge("生产 Redis Token"),
            (ContextBadgeKind::Vault, "生产 Redis Token")
        );
    }
}
