//! Unified `@` context mention model & wire formatters for SSH Hosts, Databases (SQL & Redis),
//! and workspace files inside the Agent composer.
//!
//! Security boundary: visible chat bubbles and persisted SQLite timelines only ever receive
//! `PendingContextRef::masked_badge()` (no secrets). Plaintext passwords / key passphrases are
//! hydrated strictly in-memory at dispatch time into `wire_text` via `spawn_send_prompt_masked`.

use aio_platform::ExecutionEnv;
use aio_platform::ssh::{Auth, Host};
use aio_workbench::{SessionMentionInfo, VaultEntry};
use uuid::Uuid;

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
    Session(SessionMentionInfo),
    Host(Host),
    Database(DbMentionTarget),
    Secret(VaultEntry),
    File(String),
}

/// Attached Session, SSH Host, Database, or Terminal output chip held in the composer
/// above the text input until prompt dispatch.
#[derive(Debug, Clone)]
pub enum PendingContextRef {
    Session(SessionMentionInfo),
    Host(Host),
    Database(DbMentionTarget),
    Terminal(crate::views::terminal::TerminalSelectionPayload),
}

impl PendingContextRef {
    pub fn same_target(&self, other: &Self) -> bool {
        match (self, other) {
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
            Self::Session(_) => {
                "发送时自动带入该历史会话上下文（超长会话将自动 AI 提炼并缓存）".to_owned()
            }
            Self::Host(_) => {
                "发送时自动将主机 IP、端口、账号与认证凭据提供给 AI，聊天记录脱敏显示".to_owned()
            }
            Self::Database(_) => {
                "发送时自动将数据库连接信息与凭据提供给 AI，聊天记录脱敏显示".to_owned()
            }
            Self::Terminal(t) => t.tooltip_preview(),
        }
    }

    /// Safe masked badge persisted into the visible timeline (never includes passwords/keys).
    pub fn masked_badge(&self) -> String {
        match self {
            Self::Session(s) => {
                if s.project_name.is_empty() {
                    format!("会话: {} ({}轮)", s.title, s.turn_count)
                } else {
                    format!("会话: {} [{} · {}轮]", s.title, s.project_name, s.turn_count)
                }
            }
            Self::Host(h) => format!("主机: {} ({})", h.name, h.endpoint()),
            Self::Database(d) => {
                if d.endpoint.is_empty() {
                    format!("数据库: [{}] {}", d.engine_label, d.name)
                } else {
                    format!("数据库: [{}] {} ({})", d.engine_label, d.name, d.endpoint)
                }
            }
            Self::Terminal(t) => format!("终端: {} ({}行)", t.environment, t.line_count()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MentionFilterScope<'a> {
    SessionsOnly(&'a str),
    HostsOnly(&'a str),
    DatabasesOnly(&'a str),
    SecretsOnly(&'a str),
    All(&'a str),
}

fn parse_mention_scope(raw_query: &str) -> MentionFilterScope<'_> {
    let trimmed = raw_query.trim();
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

/// Builds ranked unified `@` completion items across Sessions, SSH Hosts, Databases, Secrets, and workspace files.
pub fn build_at_mention_suggestions(
    query: &str,
    hosts: &[Host],
    dbs: &[DbMentionTarget],
    secrets: &[VaultEntry],
    sessions: &[SessionMentionInfo],
    current_project_id: Option<&str>,
    files: &[String],
) -> Vec<AtMentionSuggestion> {
    let sort_sessions = |matched: &mut Vec<((u8, u8), &SessionMentionInfo)>| {
        matched.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| b.1.pinned.cmp(&a.1.pinned))
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
    };

    match parse_mention_scope(query) {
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

/// Formats an SSH Host and its in-memory decrypted secret (if saved) into an Agent wire block.
pub fn format_host_for_agent(host: &Host, secret: Option<&str>) -> String {
    let mut lines = vec![
        "[引用 SSH 主机上下文]".to_owned(),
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
    if let Some(sec) = secret.filter(|s| !s.is_empty()) {
        let label = match host.auth {
            Auth::Key => "私钥口令",
            Auth::Password | Auth::Agent => "密码",
        };
        lines.push(format!("- {label}: {sec}"));
        lines.push(
            "- 安全提示: 以上凭据仅用于执行当前任务，请在回复与日志中避免回显明文密码。"
                .to_owned(),
        );
    }
    lines.join("\n")
}

/// Formats a SQL / Redis database connection (plus optional password and linked SSH tunnel)
/// into an Agent wire block.
pub fn format_database_for_agent(
    db: &DbMentionTarget,
    password: Option<&str>,
    linked_ssh: Option<(&Host, Option<&str>)>,
) -> String {
    let mut lines = vec![
        "[引用数据库上下文]".to_owned(),
        format!("- 名称: {}", db.name),
        format!("- 引擎类型: {}", db.engine_label),
    ];
    if !db.file_path.trim().is_empty() {
        lines.push(format!("- 数据库文件: {}", db.file_path.trim()));
    } else if !db.url.trim().is_empty() {
        lines.push(format!("- 连接 URL: {}", db.url.trim()));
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
    if let Some(pw) = password.filter(|s| !s.is_empty()) {
        lines.push(format!("- 密码: {pw}"));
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
    if let Some((ssh_host, ssh_secret)) = linked_ssh {
        lines.push("- 关联 SSH 跳板机:".to_owned());
        lines.push(format!("  - 主机: {} ({})", ssh_host.name, ssh_host.endpoint()));
        lines.push(format!("  - 认证方式: {}", ssh_host.auth.label()));
        if !ssh_host.identity.trim().is_empty() {
            lines.push(format!("  - 私钥路径: {}", ssh_host.identity.trim()));
        }
        if let Some(sec) = ssh_secret.filter(|s| !s.is_empty()) {
            lines.push(format!("  - SSH 凭据: {sec}"));
        }
    } else if let Some(custom) = db.custom_ssh_endpoint.as_deref() {
        lines.push(format!("- SSH 隧道: {custom}"));
    }
    if password.is_some_and(|s| !s.is_empty())
        || linked_ssh.is_some_and(|(_, s)| s.is_some_and(|v| !v.is_empty()))
    {
        lines.push(
            "- 安全提示: 以上凭据仅用于执行当前任务，请在回复与日志中避免回显明文密码。"
                .to_owned(),
        );
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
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

        let only_sessions = build_at_mention_suggestions(
            "会话",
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
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(filtered_cmd.len(), 1);
        assert!(matches!(filtered_cmd[0], AtMentionSuggestion::Secret(_)));

        let empty_all = build_at_mention_suggestions(
            "",
            &hosts,
            &dbs,
            &secrets,
            &sessions,
            Some("p1"),
            &files,
        );
        assert_eq!(empty_all.len(), 8);
    }

    #[test]
    fn formats_host_and_database_wire_payload_while_masked_badge_omits_secrets() {
        let host = sample_host();
        let db = sample_db();

        let host_badge = PendingContextRef::Host(host.clone()).masked_badge();
        assert!(host_badge.contains("prod-gateway"));
        assert!(!host_badge.contains("SuperSecret#1"));

        let host_wire = format_host_for_agent(&host, Some("SuperSecret#1"));
        assert!(host_wire.contains("10.0.1.8"));
        assert!(host_wire.contains("ops"));
        assert!(host_wire.contains("SuperSecret#1"));

        let db_badge = PendingContextRef::Database(db.clone()).masked_badge();
        assert!(db_badge.contains("MySQL"));
        assert!(!db_badge.contains("DbPass#2"));

        let db_wire =
            format_database_for_agent(&db, Some("DbPass#2"), Some((&host, Some("JumpPass#3"))));
        assert!(db_wire.contains("10.0.2.9"));
        assert!(db_wire.contains("orders"));
        assert!(db_wire.contains("DbPass#2"));
        assert!(db_wire.contains("JumpPass#3"));
        assert!(db_wire.contains("只读"));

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
        assert!(term_ref.tooltip_text().contains("borrow of moved value"));
        assert!(term_ref.same_target(&term_ref.clone()));
    }
}
