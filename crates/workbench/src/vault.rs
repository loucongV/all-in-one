//! Developer Knowledge Base & Vault domain models.
//!
//! Stores 4 strongly typed entry kinds (`Secret`, `Command`, `Note`, `Link`).
//! Metadata lives in SQLite (`workbench.vault_entries`), while sensitive secret values
//! are stored exclusively in `aio_platform::OsSecretStore` (OS keyring / Windows DPAPI).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultEntryKind {
    Secret,
    Command,
    Note,
    Link,
}

impl VaultEntryKind {
    pub const ALL: [Self; 4] = [Self::Secret, Self::Command, Self::Note, Self::Link];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Secret => "凭证密码",
            Self::Command => "常用命令",
            Self::Note => "笔记片段",
            Self::Link => "常用链接",
        }
    }

    pub fn short_label_zh(self) -> &'static str {
        match self {
            Self::Secret => "凭证",
            Self::Command => "命令",
            Self::Note => "笔记",
            Self::Link => "链接",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultEnv {
    Local,
    Dev,
    Test,
    Staging,
    Prod,
}

impl VaultEnv {
    pub const ALL: [Self; 5] = [
        Self::Local,
        Self::Dev,
        Self::Test,
        Self::Staging,
        Self::Prod,
    ];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Local => "本地",
            Self::Dev => "开发",
            Self::Test => "测试",
            Self::Staging => "预发",
            Self::Prod => "生产",
        }
    }

    pub fn badge_text(self) -> &'static str {
        match self {
            Self::Local => "LOCAL",
            Self::Dev => "DEV",
            Self::Test => "TEST",
            Self::Staging => "STAGING",
            Self::Prod => "PROD",
        }
    }

    /// Production secrets always require explicit user confirmation before being sent to AI.
    pub fn requires_ai_confirm(self) -> bool {
        matches!(self, Self::Prod)
    }
}

/// Binds a `Secret` entry as the preferred password (e.g. `sudo` / login) for a terminal target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum VaultTerminalBinding {
    All,
    Local,
    Wsl {
        #[serde(default)]
        distro: String,
    },
    SshHost {
        host_id: String,
        #[serde(default)]
        label: String,
    },
}

impl VaultTerminalBinding {
    pub fn display_label(&self) -> String {
        match self {
            Self::All => "全部终端默认密码".to_owned(),
            Self::Local => "本地终端 (PowerShell / Shell)".to_owned(),
            Self::Wsl { distro } if distro.trim().is_empty() => "WSL 终端 (全部发行版)".to_owned(),
            Self::Wsl { distro } => format!("WSL · {distro}"),
            Self::SshHost { label, host_id } if !label.trim().is_empty() => {
                format!("SSH · {label}")
            }
            Self::SshHost { host_id, .. } => format!("SSH · {host_id}"),
        }
    }
}

/// Active terminal context used to rank matching `sudo` / login credentials first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultTerminalContext {
    Local,
    Wsl { distro: Option<String> },
    SshHost { host_id: String },
}

/// Non-sensitive metadata persisted in SQLite (`workbench.vault_entries`).
/// Plaintext passwords/tokens MUST NEVER be stored on this struct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEntry {
    pub id: String,
    pub kind: VaultEntryKind,
    pub title: String,
    #[serde(default)]
    pub env: Option<VaultEnv>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    /// Login account / username (for `Secret`).
    #[serde(default)]
    pub username: String,
    /// Endpoint, host, service URL, or link URL (for `Secret` / `Link`).
    #[serde(default)]
    pub target: String,
    /// Command template (supports `{{var}}`) or Markdown note body.
    #[serde(default)]
    pub content: String,
    /// Additional non-sensitive remarks.
    #[serde(default)]
    pub notes: String,
    /// Indicates whether a primary secret value is persisted in `OsSecretStore`.
    #[serde(default)]
    pub has_secret: bool,
    /// Labels of any extra secret fields stored in `OsSecretStore` (e.g. `["AK", "SK"]`).
    #[serde(default)]
    pub extra_secret_labels: Vec<String>,
    /// Optional terminal binding for one-click `sudo` / `Password:` auto-suggestion.
    #[serde(default)]
    pub terminal_binding: Option<VaultTerminalBinding>,
    #[serde(default)]
    pub use_count: u64,
    #[serde(default)]
    pub last_used_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSecretField {
    pub label: String,
    pub value: String,
}

/// Sensitive payload serialized exclusively into `OsSecretStore` (never SQLite).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultSecretPayload {
    #[serde(default)]
    pub primary: String,
    #[serde(default)]
    pub extras: Vec<VaultSecretField>,
}

impl VaultSecretPayload {
    pub fn is_empty(&self) -> bool {
        self.primary.is_empty() && self.extras.iter().all(|f| f.value.is_empty())
    }
}

/// Input payload for creating or updating a vault entry.
#[derive(Debug, Clone)]
pub struct VaultEntryDraft {
    pub id: Option<String>,
    pub kind: VaultEntryKind,
    pub title: String,
    pub env: Option<VaultEnv>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub username: String,
    pub target: String,
    pub content: String,
    pub notes: String,
    pub terminal_binding: Option<VaultTerminalBinding>,
    /// `Some(payload)` replaces/clears the stored secret; `None` preserves existing secret on edit.
    pub secret_update: Option<VaultSecretPayload>,
}

/// Extracts unique `{{variable}}` names from a command template in first-appearance order.
pub fn extract_command_variables(template: &str) -> Vec<String> {
    let mut vars = Vec::new();
    let mut seen = HashSet::new();
    let bytes = template.as_bytes();
    let mut i = 0;
    while i + 3 < bytes.len() {
        if bytes[i] == b'{'
            && bytes[i + 1] == b'{'
            && let Some(rel_end) = template[i + 2..].find("}}")
        {
            let raw = template[i + 2..i + 2 + rel_end].trim();
            if !raw.is_empty()
                && raw.len() <= 48
                && !raw.contains(['{', '}', '\n', '\r'])
                && seen.insert(raw.to_owned())
            {
                vars.push(raw.to_owned());
            }
            i += 2 + rel_end + 2;
            continue;
        }
        i += 1;
    }
    vars
}

/// Substitutes `{{variable}}` placeholders in a command template with user-provided values.
pub fn render_command_template(template: &str, values: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    let bytes = template.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if i + 3 < bytes.len()
            && bytes[i] == b'{'
            && bytes[i + 1] == b'{'
            && let Some(rel_end) = template[i + 2..].find("}}")
        {
            let raw = template[i + 2..i + 2 + rel_end].trim();
            if let Some(val) = values.get(raw) {
                out.push_str(val);
            } else {
                out.push_str(&template[i..i + 2 + rel_end + 2]);
            }
            i += 2 + rel_end + 2;
            continue;
        }
        let ch = template[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Scores a `VaultEntry` against a user search query (multi-token case-insensitive match).
/// Returns `None` when the entry does not match all query tokens.
pub fn score_vault_entry(entry: &VaultEntry, query: &str) -> Option<i32> {
    let trimmed = query.trim().to_lowercase();
    let base_boost = if entry.pinned { 50 } else { 0 } + (entry.use_count.min(40) as i32);
    if trimmed.is_empty() {
        return Some(base_boost);
    }

    let title_l = entry.title.to_lowercase();
    let target_l = entry.target.to_lowercase();
    let user_l = entry.username.to_lowercase();
    let content_l = entry.content.to_lowercase();
    let notes_l = entry.notes.to_lowercase();
    let kind_l = entry.kind.label_zh().to_lowercase();
    let env_l = entry
        .env
        .map(|e| format!("{} {}", e.label_zh(), e.badge_text()).to_lowercase())
        .unwrap_or_default();
    let tags_l: Vec<String> = entry.tags.iter().map(|t| t.to_lowercase()).collect();

    let mut score = base_boost;
    for token in trimmed.split_whitespace() {
        let mut token_score = None;
        if title_l == token {
            token_score = Some(200);
        } else if title_l.starts_with(token) {
            token_score = Some(140);
        } else if title_l.contains(token) {
            token_score = Some(100);
        } else if tags_l.iter().any(|t| t == token) {
            token_score = Some(95);
        } else if tags_l.iter().any(|t| t.contains(token)) {
            token_score = Some(75);
        } else if target_l.contains(token) || user_l.contains(token) {
            token_score = Some(65);
        } else if env_l.contains(token) || kind_l.contains(token) {
            token_score = Some(55);
        } else if content_l.contains(token) || notes_l.contains(token) {
            token_score = Some(35);
        }
        score += token_score?;
    }
    Some(score)
}

/// Ranks `Secret` entries that have a saved password for one-click terminal password insertion.
pub fn rank_terminal_secret_candidates<'a>(
    entries: &'a [VaultEntry],
    ctx: &VaultTerminalContext,
) -> Vec<&'a VaultEntry> {
    let mut scored: Vec<(i32, &'a VaultEntry)> = entries
        .iter()
        .filter(|e| e.kind == VaultEntryKind::Secret && e.has_secret)
        .map(|e| {
            let mut score = (e.use_count.min(30) as i32) + if e.pinned { 20 } else { 0 };
            if let Some(binding) = &e.terminal_binding {
                score += match (binding, ctx) {
                    (
                        VaultTerminalBinding::SshHost { host_id: a, .. },
                        VaultTerminalContext::SshHost { host_id: b },
                    ) if a == b => 500,
                    (
                        VaultTerminalBinding::Wsl { distro: a },
                        VaultTerminalContext::Wsl { distro: Some(b) },
                    ) if !a.is_empty() && a.eq_ignore_ascii_case(b) => 500,
                    (
                        VaultTerminalBinding::Wsl { distro: a },
                        VaultTerminalContext::Wsl { .. },
                    ) if a.is_empty() => 380,
                    (VaultTerminalBinding::Local, VaultTerminalContext::Local) => 420,
                    (VaultTerminalBinding::All, _) => 260,
                    _ => -20,
                };
            }
            let title_l = e.title.to_lowercase();
            if title_l.contains("sudo")
                || e.tags.iter().any(|t| t.eq_ignore_ascii_case("sudo"))
            {
                score += 60;
            }
            (score, e)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
    });
    scored.into_iter().map(|(_, e)| e).collect()
}

/// Human-readable, secret-free badge label shown in Agent composer & chat history bubbles.
pub fn format_vault_ref_badge(entry: &VaultEntry) -> String {
    match entry.env {
        Some(env) => format!("{} · {}", entry.title, env.badge_text()),
        None => entry.title.clone(),
    }
}

use crate::remote::{CredentialBindingRef, TOOL_EXEC_WITH_SECRETS};

/// Formats a Vault entry into a zero-plaintext Agent wire context block.
///
/// For `VaultEntryKind::Secret`, plaintext passwords and extra field values are NEVER placed into
/// the prompt; instead, opaque `vault_id` / field label references and local MCP broker usage
/// instructions (`aio_exec_with_secrets`) are provided so secrets stay strictly on the local machine.
pub fn format_vault_entry_for_agent(entry: &VaultEntry) -> String {
    let mut lines = Vec::new();
    let env_part = entry
        .env
        .map(|e| format!(" [{}]", e.label_zh()))
        .unwrap_or_default();
    lines.push(format!(
        "[知识库引用 · {}] {}{}",
        entry.kind.short_label_zh(),
        entry.title,
        env_part
    ));
    if entry.kind == VaultEntryKind::Secret {
        lines.push(format!("vault_id: {}", entry.id));
    }
    if !entry.target.trim().is_empty() {
        let label = match entry.kind {
            VaultEntryKind::Link => "URL",
            _ => "地址/主机",
        };
        lines.push(format!("{label}: {}", entry.target.trim()));
    }
    if !entry.username.trim().is_empty() {
        lines.push(format!("账号: {}", entry.username.trim()));
    }
    if entry.kind == VaultEntryKind::Secret {
        let mut refs = Vec::new();
        let mut example_ref: Option<String> = None;
        if entry.has_secret {
            let wire = CredentialBindingRef::VaultPrimary(entry.id.clone()).to_wire_ref();
            refs.push(format!("主密文 -> `{wire}`"));
            example_ref = Some(wire);
        }
        for label in &entry.extra_secret_labels {
            let trimmed = label.trim();
            if !trimmed.is_empty() {
                let wire = CredentialBindingRef::VaultField {
                    id: entry.id.clone(),
                    field: trimmed.to_owned(),
                }
                .to_wire_ref();
                refs.push(format!("附加字段 {trimmed} -> `{wire}`"));
                if example_ref.is_none() {
                    example_ref = Some(wire);
                }
            }
        }
        if let Some(ex) = example_ref {
            lines.push(format!("可用托管密文引用: {}", refs.join("；")));
            lines.push(format!(
                "安全执行说明: 密文由 AIO 本地托管且不向模型暴露明文；如需在命令或脚本中使用，请调用 MCP 工具 `{TOOL_EXEC_WITH_SECRETS}(command=\"...\", env_bindings={{\"SECRET_VAL\": \"{ex}\"}})` 通过子进程内存环境变量注入。"
            ));
        } else {
            lines.push("托管密文状态: 当前条目未保存密文".to_owned());
        }
    }
    if !entry.content.trim().is_empty() {
        if entry.kind == VaultEntryKind::Command {
            lines.push(format!("命令:\n```sh\n{}\n```", entry.content.trim()));
        } else {
            lines.push(entry.content.trim().to_owned());
        }
    }
    if !entry.notes.trim().is_empty() {
        lines.push(format!("备注: {}", entry.notes.trim()));
    }
    lines.join("\n")
}

/// Parses comma/space separated tag input into a deduplicated, trimmed tag list.
pub fn parse_tags(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in raw.split([',', '，', ' ', '\t', ';', '；']) {
        let tag = part.trim().trim_start_matches('#');
        if !tag.is_empty() && seen.insert(tag.to_lowercase()) {
            out.push(tag.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_secret(id: &str, title: &str, binding: Option<VaultTerminalBinding>) -> VaultEntry {
        VaultEntry {
            id: id.to_owned(),
            kind: VaultEntryKind::Secret,
            title: title.to_owned(),
            env: Some(VaultEnv::Dev),
            tags: vec!["sudo".to_owned()],
            pinned: false,
            username: "alice".to_owned(),
            target: "localhost".to_owned(),
            content: String::new(),
            notes: String::new(),
            has_secret: true,
            extra_secret_labels: Vec::new(),
            terminal_binding: binding,
            use_count: 0,
            last_used_at: None,
            created_at: "2026-12-21T00:00:00Z".to_owned(),
            updated_at: "2026-12-21T00:00:00Z".to_owned(),
        }
    }

    #[test]
    fn extracts_and_renders_command_variables_preserving_order() {
        let cmd = "kubectl logs -n {{namespace}} {{pod}} --tail={{lines}} && echo {{namespace}}";
        assert_eq!(
            extract_command_variables(cmd),
            vec!["namespace", "pod", "lines"]
        );
        let mut values = HashMap::new();
        values.insert("namespace".to_owned(), "prod-core".to_owned());
        values.insert("pod".to_owned(), "api-7f8b".to_owned());
        values.insert("lines".to_owned(), "200".to_owned());
        assert_eq!(
            render_command_template(cmd, &values),
            "kubectl logs -n prod-core api-7f8b --tail=200 && echo prod-core"
        );
    }

    #[test]
    fn ranks_exact_terminal_binding_first_for_sudo_prompt() {
        let entries = vec![
            sample_secret("generic", "通用密码", Some(VaultTerminalBinding::All)),
            sample_secret(
                "wsl-ubuntu",
                "WSL Ubuntu sudo",
                Some(VaultTerminalBinding::Wsl {
                    distro: "Ubuntu".to_owned(),
                }),
            ),
            sample_secret("local", "本机密码", Some(VaultTerminalBinding::Local)),
        ];
        let ranked = rank_terminal_secret_candidates(
            &entries,
            &VaultTerminalContext::Wsl {
                distro: Some("Ubuntu".to_owned()),
            },
        );
        assert_eq!(ranked[0].id, "wsl-ubuntu");
        assert_eq!(ranked[1].id, "generic");
    }

    #[test]
    fn badge_and_agent_payload_never_leak_plaintext_secrets_and_handle_extras_only_and_empty() {
        let mut entry = sample_secret("s1", "测试库 MySQL", None);
        entry.extra_secret_labels = vec!["Token".to_owned()];
        let badge = format_vault_ref_badge(&entry);
        assert!(!badge.contains("MySuperSecret"));
        let agent_text = format_vault_entry_for_agent(&entry);
        assert!(agent_text.contains("vault_id: s1"));
        assert!(agent_text.contains("vault:s1"));
        assert!(agent_text.contains("vault:s1:Token"));
        assert!(agent_text.contains("aio_exec_with_secrets"));
        assert!(!agent_text.contains("密码/密钥:"));

        // Extras-only secret (no primary) must point example at the first extra field.
        let mut extras_only = sample_secret("s2", "阿里云 OSS", None);
        extras_only.has_secret = false;
        extras_only.extra_secret_labels = vec!["AK".into(), "SK".into()];
        let extras_text = format_vault_entry_for_agent(&extras_only);
        assert!(extras_text.contains("\"vault:s2:AK\""));
        assert!(!extras_text.contains("\"vault:s2\""));

        // Empty secret (neither primary nor extras) omits broker example cleanly.
        let mut empty = sample_secret("s3", "待填凭据", None);
        empty.has_secret = false;
        empty.extra_secret_labels.clear();
        let empty_text = format_vault_entry_for_agent(&empty);
        assert!(empty_text.contains("当前条目未保存密文"));
        assert!(!empty_text.contains("aio_exec_with_secrets"));

        // Non-secret Command entry includes command text and no vault_id / broker note.
        let mut cmd_entry = sample_secret("c1", "查看日志", None);
        cmd_entry.kind = VaultEntryKind::Command;
        cmd_entry.content = "kubectl logs -f app".into();
        let cmd_text = format_vault_entry_for_agent(&cmd_entry);
        assert!(cmd_text.contains("kubectl logs -f app"));
        assert!(!cmd_text.contains("vault_id:"));
    }
}
