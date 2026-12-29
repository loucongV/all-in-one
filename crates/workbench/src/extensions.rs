//! Native MCP server & Skill (`SKILL.md`) configuration management for every supported
//! agent (Agy, Codex, Claude Code, Kimi Code) across Local and WSL execution environments,
//! supporting both Global and Project scopes plus one-click multi-Agent synchronization.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, RwLock};

use aio_agent::{
    AgentKind, McpServerInjection, McpServerInjectionTransport, is_reserved_builtin_mcp_name,
    is_valid_http_header, normalize_mcp_server_name, validate_safe_env_var_name,
};
use aio_platform::ExecutionEnv;
use aio_platform::env::join_env_path;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue};

static EXTENSIONS_IO_LOCK: LazyLock<RwLock<()>> = LazyLock::new(|| RwLock::new(()));
static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);
const MAX_SKILL_WALK_DEPTH: usize = 16;

fn ensure_supported_fs_access(env: &ExecutionEnv) -> Result<()> {
    if env.is_wsl() && !cfg!(windows) {
        bail!("当前宿主环境暂不支持直接读写其他 WSL 发行版的扩展配置");
    }
    Ok(())
}

struct TempFileGuard(Option<PathBuf>);
impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn write_file_atomic(host_path: &Path, content: &[u8]) -> Result<()> {
    let parent = host_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("无法确定目标父目录: {}", host_path.display()))?;
    std::fs::create_dir_all(parent)
        .with_context(|| format!("创建目录失败: {}", parent.display()))?;
    let file_name = host_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.aio-tmp-{}-{seq}", std::process::id()));
    let mut guard = TempFileGuard(Some(tmp_path.clone()));

    // Create with restrictive 0o600 permissions before writing any secret-bearing config on Unix.
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp_path)
            .with_context(|| format!("创建临时文件失败: {}", tmp_path.display()))?;
        f.write_all(content)
            .with_context(|| format!("写入临时文件失败: {}", tmp_path.display()))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp_path, content)
            .with_context(|| format!("写入临时文件失败: {}", tmp_path.display()))?;
    }

    // Preserve the replaced file's mode when it already exists.
    if let Ok(existing) = std::fs::metadata(host_path) {
        let _ = std::fs::set_permissions(&tmp_path, existing.permissions());
    }
    match std::fs::rename(&tmp_path, host_path) {
        Ok(()) => {
            guard.disarm();
            Ok(())
        }
        Err(first_err) => {
            // On Windows / cross-FS mounts where rename over an existing file may fail,
            // fall back to overwriting after verifying the temp file succeeded.
            let fallback = std::fs::write(host_path, content);
            fallback.with_context(|| {
                format!("原子替换 {} 失败 ({first_err})", host_path.display())
            })
        }
    }
}

/// Where MCP / Skill configurations are read from and written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtensionScope {
    /// Machine/environment user home (`~/.gemini/config`, `~/.codex`).
    Global,
    /// Specific project workspace root (`.gemini` / `.agents` / `.codex`).
    Project {
        project_id: String,
        project_name: String,
        root_path: String,
    },
}

impl ExtensionScope {
    pub fn label(&self) -> String {
        match self {
            Self::Global => "全局配置".to_owned(),
            Self::Project { project_name, .. } => format!("项目 · {project_name}"),
        }
    }
}

/// Transport definition for an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum McpTransport {
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

impl McpTransport {
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "HTTP",
        }
    }

    /// Safe one-line summary for list rows (never exposes env values, header secrets, or secret CLI args).
    pub fn safe_summary(&self) -> String {
        match self {
            Self::Stdio { command, args, env } => {
                let mut base = command.clone();
                if !args.is_empty() {
                    let safe_args: Vec<String> =
                        args.iter().map(|a| sanitize_arg_for_display(a)).collect();
                    base.push(' ');
                    base.push_str(&safe_args.join(" "));
                }
                if !env.is_empty() {
                    base.push_str(&format!(" · {} 个环境变量", env.len()));
                }
                base
            }
            Self::Http { url, headers } => {
                let sanitized = sanitize_url_for_display(url);
                if headers.is_empty() {
                    sanitized
                } else {
                    format!("{sanitized} · {} 个请求头", headers.len())
                }
            }
        }
    }
}

fn sanitize_arg_for_display(arg: &str) -> String {
    if let Some((key, _val)) = arg.split_once('=') {
        let lower = key.to_ascii_lowercase();
        if lower.contains("token")
            || lower.contains("secret")
            || lower.contains("key")
            || lower.contains("pass")
            || lower.contains("auth")
            || lower.contains("pwd")
        {
            return format!("{key}=***");
        }
    }
    if arg.contains("://") && (arg.contains('@') || arg.contains('?')) {
        return sanitize_url_for_display(arg);
    }
    arg.to_owned()
}

fn sanitize_url_for_display(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut parsed) => {
            if parsed.query().is_some() {
                parsed.set_query(None);
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                let _ = parsed.set_username("");
                let _ = parsed.set_password(None);
            }
            parsed.to_string()
        }
        Err(_) => {
            let no_query = url.split('?').next().unwrap_or(url);
            if let Some((scheme, rest)) = no_query.split_once("://")
                && let Some((_, host_part)) = rest.rsplit_once('@')
            {
                return format!("{scheme}://{host_part}");
            }
            no_query.to_owned()
        }
    }
}

/// Discovered MCP server record merged across enabled target agents in a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerEntry {
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub agents: Vec<AgentKind>,
    pub source_paths: Vec<String>,
}

/// Editable draft submitted when adding or updating an MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerDraft {
    /// Original server name when renaming/editing an existing entry.
    pub original_name: Option<String>,
    pub name: String,
    pub transport: McpTransport,
    pub enabled: bool,
    pub targets: Vec<AgentKind>,
}

/// Discovered Skill (`SKILL.md`) record merged across Agy and Codex in a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub body: String,
    pub agents: Vec<AgentKind>,
    pub source_paths: Vec<String>,
    /// Number of accompanying helper files (`scripts/`, `references/`, etc.) alongside `SKILL.md`.
    pub extra_files: usize,
}

/// Editable draft submitted when creating or updating a Skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDraft {
    pub original_slug: Option<String>,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub body: String,
    pub targets: Vec<AgentKind>,
}

/// Snapshot of all MCP servers & Skills discovered for a given `(ExecutionEnv, ExtensionScope)`.
#[derive(Debug, Clone, Default)]
pub struct ExtensionsSnapshot {
    pub mcp_servers: Vec<McpServerEntry>,
    pub skills: Vec<SkillEntry>,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Path Resolution
// ---------------------------------------------------------------------------

fn agy_mcp_read_paths(home: &str, scope: &ExtensionScope) -> Vec<String> {
    match scope {
        ExtensionScope::Global => vec![join_env_path(home, ".gemini/config/mcp_config.json")],
        ExtensionScope::Project { root_path, .. } => vec![
            join_env_path(root_path, ".gemini/mcp_config.json"),
            join_env_path(root_path, ".mcp.json"),
        ],
    }
}

fn agy_mcp_write_path(home: &str, scope: &ExtensionScope) -> String {
    match scope {
        ExtensionScope::Global => join_env_path(home, ".gemini/config/mcp_config.json"),
        ExtensionScope::Project { root_path, .. } => {
            join_env_path(root_path, ".gemini/mcp_config.json")
        }
    }
}

fn codex_config_path(home: &str, scope: &ExtensionScope) -> String {
    match scope {
        ExtensionScope::Global => join_env_path(home, ".codex/config.toml"),
        ExtensionScope::Project { root_path, .. } => join_env_path(root_path, ".codex/config.toml"),
    }
}

fn claude_mcp_read_paths(home: &str, scope: &ExtensionScope) -> Vec<String> {
    match scope {
        ExtensionScope::Global => vec![join_env_path(home, ".claude.json")],
        ExtensionScope::Project { root_path, .. } => vec![join_env_path(root_path, ".mcp.json")],
    }
}

fn kimi_mcp_read_paths(home: &str, scope: &ExtensionScope) -> Vec<String> {
    match scope {
        ExtensionScope::Global => vec![join_env_path(home, ".kimi-code/mcp.json")],
        ExtensionScope::Project { root_path, .. } => vec![
            join_env_path(root_path, ".kimi-code/mcp.json"),
            join_env_path(root_path, ".mcp.json"),
        ],
    }
}

/// On-disk layout of an agent's MCP config, which decides which reader/writer applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum McpFileFormat {
    /// `mcpServers` JSON; disabled entries carry `disabled: true`.
    GeminiJson,
    /// `mcpServers` JSON with an explicit `type` (`stdio` / `http`); no per-entry disable flag.
    ClaudeJson,
    /// `mcpServers` JSON; disabled entries carry `enabled: false`.
    KimiJson,
    /// `config.toml` `[mcp_servers.<name>]` tables.
    Toml,
}

fn mcp_file_format(kind: AgentKind) -> McpFileFormat {
    match kind {
        AgentKind::Agy => McpFileFormat::GeminiJson,
        AgentKind::Codex => McpFileFormat::Toml,
        AgentKind::Claude => McpFileFormat::ClaudeJson,
        AgentKind::Kimi => McpFileFormat::KimiJson,
    }
}

fn mcp_read_paths(kind: AgentKind, home: &str, scope: &ExtensionScope) -> Vec<String> {
    match kind {
        AgentKind::Agy => agy_mcp_read_paths(home, scope),
        AgentKind::Codex => vec![codex_config_path(home, scope)],
        AgentKind::Claude => claude_mcp_read_paths(home, scope),
        AgentKind::Kimi => kimi_mcp_read_paths(home, scope),
    }
}

/// The file `save_mcp_server` writes for `kind`; always the first read path.
fn mcp_write_path(kind: AgentKind, home: &str, scope: &ExtensionScope) -> String {
    match kind {
        AgentKind::Agy => agy_mcp_write_path(home, scope),
        AgentKind::Codex => codex_config_path(home, scope),
        AgentKind::Claude | AgentKind::Kimi => mcp_read_paths(kind, home, scope)
            .into_iter()
            .next()
            .unwrap_or_default(),
    }
}

fn skill_root_for(kind: AgentKind, home: &str, scope: &ExtensionScope) -> String {
    match (kind, scope) {
        (AgentKind::Agy, ExtensionScope::Global) => join_env_path(home, ".gemini/config/skills"),
        (AgentKind::Agy, ExtensionScope::Project { root_path, .. }) => {
            join_env_path(root_path, ".agents/skills")
        }
        (AgentKind::Codex, ExtensionScope::Global) => join_env_path(home, ".codex/skills"),
        (AgentKind::Codex, ExtensionScope::Project { root_path, .. }) => {
            join_env_path(root_path, ".codex/skills")
        }
        (AgentKind::Claude, ExtensionScope::Global) => join_env_path(home, ".claude/skills"),
        (AgentKind::Claude, ExtensionScope::Project { root_path, .. }) => {
            join_env_path(root_path, ".claude/skills")
        }
        (AgentKind::Kimi, ExtensionScope::Global) => join_env_path(home, ".kimi-code/skills"),
        (AgentKind::Kimi, ExtensionScope::Project { root_path, .. }) => {
            join_env_path(root_path, ".kimi-code/skills")
        }
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

pub fn validate_mcp_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    ensure!(!name.is_empty(), "MCP 名称不能为空");
    ensure!(
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')),
        "MCP 名称仅支持字母、数字、-、_ 和 ."
    );
    Ok(name.to_owned())
}

pub fn validate_skill_slug(raw: &str) -> Result<String> {
    let slug = raw.trim();
    ensure!(!slug.is_empty(), "Skill 目录标识不能为空");
    ensure!(
        slug != "."
            && slug != ".."
            && slug
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')),
        "Skill 目录标识仅支持字母、数字、- 和 _"
    );
    Ok(slug.to_owned())
}

pub fn validate_mcp_draft(draft: &McpServerDraft) -> Result<()> {
    let clean_name = validate_mcp_name(&draft.name)?;
    ensure!(
        !is_reserved_builtin_mcp_name(&clean_name),
        "名称「{clean_name}」为 AIO 内置保留服务名，请换用其他名称"
    );
    if let Some(old) = draft.original_name.as_deref() {
        validate_mcp_name(old)?;
    }
    ensure!(!draft.targets.is_empty(), "请至少选择一个生效智能体");
    match &draft.transport {
        McpTransport::Stdio { command, env, .. } => {
            ensure!(!command.trim().is_empty(), "Stdio 启动命令不能为空");
            for key in env.keys() {
                validate_safe_env_var_name(key)?;
            }
        }
        McpTransport::Http { url, headers } => {
            let trimmed = url.trim();
            ensure!(
                trimmed.starts_with("http://") || trimmed.starts_with("https://"),
                "HTTP MCP 地址须以 http:// 或 https:// 开头"
            );
            for (k, v) in headers {
                ensure!(
                    is_valid_http_header(k, v),
                    "无效的 HTTP 请求头 `{k}`（含非法字符或换行）"
                );
            }
        }
    }
    Ok(())
}

pub fn validate_skill_draft(draft: &SkillDraft) -> Result<()> {
    validate_skill_slug(&draft.slug)?;
    if let Some(old) = draft.original_slug.as_deref() {
        validate_skill_slug(old)?;
    }
    ensure!(!draft.name.trim().is_empty(), "Skill 名称不能为空");
    ensure!(!draft.description.trim().is_empty(), "触发描述不能为空");
    ensure!(!draft.targets.is_empty(), "请至少选择一个生效智能体");
    Ok(())
}

/// Parses `KEY=VALUE` lines (for stdio env vars). Ignores blank lines and `#` comments.
pub fn parse_env_lines(raw: &str) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            bail!("第 {} 行环境变量格式错误，请使用 KEY=VALUE", idx + 1);
        };
        let key = k.trim();
        ensure!(
            !key.is_empty() && !key.contains(char::is_whitespace),
            "第 {} 行环境变量名无效",
            idx + 1
        );
        map.insert(key.to_owned(), v.trim().to_owned());
    }
    Ok(map)
}

/// Formats `BTreeMap<String, String>` back into `KEY=VALUE` lines.
pub fn format_env_lines(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Parses `Key: Value` lines (for HTTP headers). Ignores blank lines and `#` comments.
pub fn parse_header_lines(raw: &str) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once(':') else {
            bail!("第 {} 行请求头格式错误，请使用 Key: Value", idx + 1);
        };
        let key = k.trim();
        ensure!(
            !key.is_empty() && !key.contains(char::is_whitespace),
            "第 {} 行请求头名称无效",
            idx + 1
        );
        map.insert(key.to_owned(), v.trim().to_owned());
    }
    Ok(map)
}

/// Formats HTTP headers back into `Key: Value` lines.
pub fn format_header_lines(map: &BTreeMap<String, String>) -> String {
    map.iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Splits CLI arguments respecting single/double quotes, backslash escapes inside double quotes, and newlines.
pub fn parse_args_text(raw: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some('"'), '\\') => {
                if let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\')
                {
                    current.push(chars.next().unwrap());
                } else {
                    current.push('\\');
                }
            }
            (Some(q), c) if c == q => {
                quote = None;
            }
            (Some(_), c) => {
                current.push(c);
            }
            (None, '"' | '\'') => {
                quote = Some(ch);
            }
            (None, c) if c.is_whitespace() => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            (None, c) => {
                current.push(c);
            }
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
}

pub fn format_args_text(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.contains(char::is_whitespace) || arg.contains('"') {
                format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------
// JSON Snippet Importer (MCP)
// ---------------------------------------------------------------------------

/// Parses a pasted JSON snippet (`{"mcpServers": { ... }}` or bare `{"name": { ... }}`) into
/// [`McpServerDraft`] entries ready to be saved to `targets`.
pub fn parse_mcp_json_snippet(raw: &str, targets: Vec<AgentKind>) -> Result<Vec<McpServerDraft>> {
    ensure!(!targets.is_empty(), "请至少选择一个生效智能体");
    let value: JsonValue =
        serde_json::from_str(raw.trim()).context("JSON 解析失败，请检查括号与引号格式")?;
    let servers_obj = value
        .get("mcpServers")
        .and_then(JsonValue::as_object)
        .or_else(|| value.as_object())
        .context("请提供包含 mcpServers 对象的 JSON 配置")?;

    let mut out = Vec::new();
    for (name, spec) in servers_obj {
        let Some(obj) = spec.as_object() else {
            continue;
        };
        let clean_name = validate_mcp_name(name)?;
        let (transport, enabled) = parse_json_mcp_spec(obj)
            .with_context(|| format!("服务 `{clean_name}` 缺少 command 或 url 字段"))?;
        out.push(McpServerDraft {
            original_name: None,
            name: clean_name,
            transport,
            enabled,
            targets: targets.clone(),
        });
    }
    ensure!(!out.is_empty(), "未在 JSON 中找到有效的 MCP 服务定义");
    Ok(out)
}

// ---------------------------------------------------------------------------
// SKILL.md Frontmatter Parser & Formatter
// ---------------------------------------------------------------------------

/// Parses a `SKILL.md` file with YAML frontmatter (`name` + `description`) and Markdown body.
pub fn parse_skill_markdown(raw: &str, fallback_slug: &str) -> (String, String, String) {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed_start = normalized.trim_start_matches('\u{feff}');
    let Some(rest) = trimmed_start
        .strip_prefix("---\n")
        .or_else(|| trimmed_start.strip_prefix("--- "))
    else {
        return (
            fallback_slug.to_owned(),
            String::new(),
            trimmed_start.trim().to_owned(),
        );
    };

    let mut fm_lines = Vec::new();
    let mut body_offset = None;
    let mut cursor = 0;
    for segment in rest.split_inclusive('\n') {
        let line = segment.trim_end_matches('\n');
        cursor += segment.len();
        if line.trim() == "---" {
            body_offset = Some(cursor);
            break;
        }
        fm_lines.push(line);
    }

    let Some(body_idx) = body_offset else {
        return (
            fallback_slug.to_owned(),
            String::new(),
            trimmed_start.trim().to_owned(),
        );
    };

    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut idx = 0;
    while idx < fm_lines.len() {
        let line = fm_lines[idx];
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim();
            let val = val.trim();
            if matches!(key, "name" | "description") {
                let parsed = if matches!(val, ">" | ">-" | "|" | "|-") {
                    let mut block = Vec::new();
                    idx += 1;
                    while idx < fm_lines.len() {
                        let next = fm_lines[idx];
                        if next.starts_with(' ') || next.starts_with('\t') || next.trim().is_empty()
                        {
                            block.push(next.trim());
                            idx += 1;
                        } else {
                            break;
                        }
                    }
                    if val.starts_with('>') {
                        block
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    } else {
                        block.join("\n").trim().to_owned()
                    }
                } else {
                    idx += 1;
                    unquote_yaml_scalar(val)
                };
                if key == "name" {
                    name = Some(parsed);
                } else {
                    description = Some(parsed);
                }
                continue;
            }
        }
        idx += 1;
    }

    let body = rest[body_idx..].trim_start_matches('\n').to_owned();
    (
        name.filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_slug.to_owned()),
        description.unwrap_or_default(),
        body,
    )
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        if let Ok(decoded) = serde_json::from_str::<String>(trimmed) {
            return decoded;
        }
        return trimmed[1..trimmed.len() - 1].to_owned();
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_owned()
}

/// Formats `name`, `description`, and Markdown `body` into a standard `SKILL.md` document.
pub fn format_skill_markdown(name: &str, description: &str, body: &str) -> String {
    let name_clean = name.trim();
    let desc_clean = description.trim();
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("name: {}\n", yaml_quote_if_needed(name_clean)));
    if desc_clean.contains('\n') {
        out.push_str("description: |-\n");
        for line in desc_clean.lines() {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    } else {
        out.push_str(&format!(
            "description: {}\n",
            yaml_quote_if_needed(desc_clean)
        ));
    }
    out.push_str("---\n\n");
    let body_trimmed = body.trim_start_matches('\n');
    out.push_str(body_trimmed);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn yaml_quote_if_needed(val: &str) -> String {
    let needs_quote = val.is_empty()
        || val.contains(':')
        || val.contains('#')
        || val.starts_with(['-', '?', '[', '{', '"', '\'', '&', '*', '!', '|', '>', '%', '@', '`']);
    if needs_quote {
        serde_json::to_string(val).unwrap_or_else(|_| format!("\"{val}\""))
    } else {
        val.to_owned()
    }
}

// ---------------------------------------------------------------------------
// Agy JSON & Codex TOML Read / Write Helpers
// ---------------------------------------------------------------------------

/// Parses one `mcpServers` JSON entry (Gemini / Claude Code / Kimi Code all share this shape).
fn parse_json_mcp_spec(obj: &JsonMap<String, JsonValue>) -> Option<(McpTransport, bool)> {
    let enabled = !obj
        .get("disabled")
        .and_then(JsonValue::as_bool)
        .unwrap_or(false)
        && obj
            .get("enabled")
            .and_then(JsonValue::as_bool)
            .unwrap_or(true);

    if let Some(cmd) = obj.get("command").and_then(JsonValue::as_str) {
        let args = obj
            .get("args")
            .and_then(JsonValue::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(JsonValue::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let env = obj
            .get("env")
            .and_then(JsonValue::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        return Some((
            McpTransport::Stdio {
                command: cmd.to_owned(),
                args,
                env,
            },
            enabled,
        ));
    }

    let url = obj
        .get("url")
        .or_else(|| obj.get("serverUrl"))
        .and_then(JsonValue::as_str)?;
    let headers = obj
        .get("headers")
        .or_else(|| obj.get("http_headers"))
        .and_then(JsonValue::as_object)
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    Some((
        McpTransport::Http {
            url: url.to_owned(),
            headers,
        },
        enabled,
    ))
}

fn apply_json_mcp_fields(obj: &mut JsonMap<String, JsonValue>, transport: &McpTransport) {
    match transport {
        McpTransport::Stdio { command, args, env } => {
            obj.remove("url");
            obj.remove("serverUrl");
            obj.remove("headers");
            obj.insert("command".into(), JsonValue::String(command.trim().to_owned()));
            if args.is_empty() {
                obj.remove("args");
            } else {
                obj.insert(
                    "args".into(),
                    JsonValue::Array(args.iter().cloned().map(JsonValue::String).collect()),
                );
            }
            if env.is_empty() {
                obj.remove("env");
            } else {
                let mut env_obj = JsonMap::new();
                for (k, v) in env {
                    env_obj.insert(k.clone(), JsonValue::String(v.clone()));
                }
                obj.insert("env".into(), JsonValue::Object(env_obj));
            }
        }
        McpTransport::Http { url, headers } => {
            obj.remove("command");
            obj.remove("args");
            obj.remove("env");
            let url_key = if obj.contains_key("serverUrl") && !obj.contains_key("url") {
                "serverUrl"
            } else {
                "url"
            };
            obj.insert(url_key.into(), JsonValue::String(url.trim().to_owned()));
            if headers.is_empty() {
                obj.remove("headers");
            } else {
                let mut hdr_obj = JsonMap::new();
                for (k, v) in headers {
                    hdr_obj.insert(k.clone(), JsonValue::String(v.clone()));
                }
                obj.insert("headers".into(), JsonValue::Object(hdr_obj));
            }
        }
    }
}

/// Writes the per-format enable marker and, for Claude Code, the explicit `type` it persists.
fn apply_json_mcp_flags(
    obj: &mut JsonMap<String, JsonValue>,
    format: McpFileFormat,
    transport: &McpTransport,
    enabled: bool,
) {
    if format == McpFileFormat::ClaudeJson {
        let kind = match transport {
            McpTransport::Stdio { .. } => "stdio",
            // Keep an existing remote flavour (`sse`, `streamable-http`) rather than downgrading it.
            McpTransport::Http { .. } => obj
                .get("type")
                .and_then(JsonValue::as_str)
                .filter(|t| matches!(*t, "sse" | "http" | "streamable-http"))
                .unwrap_or("http"),
        };
        obj.insert("type".into(), JsonValue::String(kind.to_owned()));
        return;
    }
    let (flag, value) = match format {
        McpFileFormat::KimiJson => ("enabled", false),
        _ => ("disabled", true),
    };
    if enabled {
        obj.remove(flag);
    } else {
        obj.insert(flag.into(), JsonValue::Bool(value));
    }
}

fn read_mcp_file(
    kind: AgentKind,
    host_path: &Path,
) -> Result<Vec<(String, McpTransport, bool)>> {
    match mcp_file_format(kind) {
        McpFileFormat::Toml => read_codex_mcp_file(host_path),
        _ => read_json_mcp_file(host_path),
    }
}

fn upsert_mcp_file(
    kind: AgentKind,
    host_path: &Path,
    original_name: Option<&str>,
    name: &str,
    transport: &McpTransport,
    enabled: bool,
) -> Result<()> {
    match mcp_file_format(kind) {
        McpFileFormat::Toml => {
            upsert_codex_mcp_file(host_path, original_name, name, transport, enabled)
        }
        format => upsert_json_mcp_file(host_path, format, original_name, name, transport, enabled),
    }
}

fn remove_mcp_file(kind: AgentKind, host_path: &Path, name: &str) -> Result<()> {
    match mcp_file_format(kind) {
        McpFileFormat::Toml => remove_codex_mcp_file(host_path, name),
        _ => remove_json_mcp_file(host_path, name),
    }
}

fn read_json_mcp_file(host_path: &Path) -> Result<Vec<(String, McpTransport, bool)>> {
    if !host_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(host_path)
        .with_context(|| format!("读取 {} 失败", host_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: JsonValue = serde_json::from_str(&raw)
        .with_context(|| format!("解析 {} 失败", host_path.display()))?;
    let Some(servers) = value.get("mcpServers").and_then(JsonValue::as_object) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (name, spec) in servers {
        if let Some(obj) = spec.as_object()
            && let Some((transport, enabled)) = parse_json_mcp_spec(obj)
        {
            out.push((name.clone(), transport, enabled));
        }
    }
    Ok(out)
}

fn upsert_json_mcp_file(
    host_path: &Path,
    format: McpFileFormat,
    original_name: Option<&str>,
    name: &str,
    transport: &McpTransport,
    enabled: bool,
) -> Result<()> {
    let mut root = if host_path.is_file() {
        let raw = std::fs::read_to_string(host_path)
            .with_context(|| format!("读取 {} 失败", host_path.display()))?;
        if raw.trim().is_empty() {
            JsonValue::Object(JsonMap::new())
        } else {
            serde_json::from_str::<JsonValue>(&raw)
                .with_context(|| format!("解析 {} 失败", host_path.display()))?
        }
    } else {
        JsonValue::Object(JsonMap::new())
    };
    if !root.is_object() {
        root = JsonValue::Object(JsonMap::new());
    }
    let map = root.as_object_mut().unwrap();
    if !map.get("mcpServers").is_some_and(JsonValue::is_object) {
        map.insert("mcpServers".into(), JsonValue::Object(JsonMap::new()));
    }
    let servers = map
        .get_mut("mcpServers")
        .and_then(JsonValue::as_object_mut)
        .unwrap();
    // Preserve unmodeled native keys (e.g. `timeout`, `oauth`, `autoApprove`) in place.
    let mut existing_obj = if let Some(old) = original_name
        && old != name
    {
        servers
            .remove(old)
            .and_then(|v| match v {
                JsonValue::Object(m) => Some(m),
                _ => None,
            })
            .unwrap_or_default()
    } else {
        servers
            .get(name)
            .and_then(JsonValue::as_object)
            .cloned()
            .unwrap_or_default()
    };
    apply_json_mcp_fields(&mut existing_obj, transport);
    apply_json_mcp_flags(&mut existing_obj, format, transport, enabled);
    servers.insert(name.to_owned(), JsonValue::Object(existing_obj));
    let pretty = serde_json::to_string_pretty(&root)?;
    write_file_atomic(host_path, format!("{pretty}\n").as_bytes())
        .with_context(|| format!("写入 {} 失败", host_path.display()))
}

fn remove_json_mcp_file(host_path: &Path, name: &str) -> Result<()> {
    if !host_path.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(host_path)?;
    if raw.trim().is_empty() {
        return Ok(());
    }
    let mut root: JsonValue = serde_json::from_str(&raw)?;
    let Some(servers) = root
        .get_mut("mcpServers")
        .and_then(JsonValue::as_object_mut)
    else {
        return Ok(());
    };
    if servers.remove(name).is_some() {
        let pretty = serde_json::to_string_pretty(&root)?;
        write_file_atomic(host_path, format!("{pretty}\n").as_bytes())?;
    }
    Ok(())
}

fn read_codex_mcp_file(host_path: &Path) -> Result<Vec<(String, McpTransport, bool)>> {
    if !host_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(host_path)
        .with_context(|| format!("读取 {} 失败", host_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("解析 {} 失败", host_path.display()))?;
    let Some(servers) = doc.get("mcp_servers").and_then(toml_edit::Item::as_table_like) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (name, item) in servers.iter() {
        let Some(tbl) = item.as_table_like() else {
            continue;
        };
        let enabled = tbl
            .get("enabled")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(true);
        if let Some(cmd) = tbl.get("command").and_then(toml_edit::Item::as_str) {
            let args = tbl
                .get("args")
                .and_then(toml_edit::Item::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(toml_edit::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let env = tbl
                .get("env")
                .and_then(toml_edit::Item::as_table_like)
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.to_owned(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            out.push((
                name.to_owned(),
                McpTransport::Stdio {
                    command: cmd.to_owned(),
                    args,
                    env,
                },
                enabled,
            ));
        } else if let Some(url) = tbl.get("url").and_then(toml_edit::Item::as_str) {
            let headers = tbl
                .get("http_headers")
                .or_else(|| tbl.get("headers"))
                .and_then(toml_edit::Item::as_table_like)
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.to_owned(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            out.push((
                name.to_owned(),
                McpTransport::Http {
                    url: url.to_owned(),
                    headers,
                },
                enabled,
            ));
        }
    }
    Ok(out)
}

fn upsert_codex_mcp_file(
    host_path: &Path,
    original_name: Option<&str>,
    name: &str,
    transport: &McpTransport,
    enabled: bool,
) -> Result<()> {
    let mut doc: toml_edit::DocumentMut = if host_path.is_file() {
        let raw = std::fs::read_to_string(host_path)
            .with_context(|| format!("读取 {} 失败", host_path.display()))?;
        if raw.trim().is_empty() {
            toml_edit::DocumentMut::new()
        } else {
            raw.parse()
                .with_context(|| format!("解析 {} 失败", host_path.display()))?
        }
    } else {
        toml_edit::DocumentMut::new()
    };

    if !doc.contains_key("mcp_servers") || !doc["mcp_servers"].is_table() {
        let mut tbl = toml_edit::Table::new();
        tbl.set_implicit(true);
        doc["mcp_servers"] = toml_edit::Item::Table(tbl);
    }

    let servers = doc["mcp_servers"].as_table_mut().unwrap();
    // Preserve unmodeled native Codex keys (bearer_token_env_var, startup_timeout_sec, enabled_tools, etc.) in place.
    let mut entry = if let Some(old) = original_name
        && old != name
    {
        servers
            .remove(old)
            .and_then(|item| item.into_table().ok())
            .unwrap_or_default()
    } else {
        servers
            .remove(name)
            .and_then(|item| item.into_table().ok())
            .unwrap_or_default()
    };
    match transport {
        McpTransport::Stdio { command, args, env } => {
            entry.remove("url");
            entry.remove("http_headers");
            entry.remove("headers");
            entry["command"] = toml_edit::value(command.trim());
            if args.is_empty() {
                entry.remove("args");
            } else {
                let mut arr = toml_edit::Array::new();
                for arg in args {
                    arr.push(arg.as_str());
                }
                entry["args"] = toml_edit::value(arr);
            }
            if env.is_empty() {
                entry.remove("env");
            } else {
                let mut env_tbl = toml_edit::Table::new();
                for (k, v) in env {
                    env_tbl[k.as_str()] = toml_edit::value(v.as_str());
                }
                entry["env"] = toml_edit::Item::Table(env_tbl);
            }
        }
        McpTransport::Http { url, headers } => {
            entry.remove("command");
            entry.remove("args");
            entry.remove("env");
            entry["url"] = toml_edit::value(url.trim());
            if headers.is_empty() {
                entry.remove("http_headers");
                entry.remove("headers");
            } else {
                entry.remove("headers");
                let mut hdr_tbl = toml_edit::Table::new();
                for (k, v) in headers {
                    hdr_tbl[k.as_str()] = toml_edit::value(v.as_str());
                }
                entry["http_headers"] = toml_edit::Item::Table(hdr_tbl);
            }
        }
    }
    if enabled {
        entry.remove("enabled");
    } else {
        entry["enabled"] = toml_edit::value(false);
    }
    servers.insert(name, toml_edit::Item::Table(entry));

    write_file_atomic(host_path, doc.to_string().as_bytes())
        .with_context(|| format!("写入 {} 失败", host_path.display()))
}

fn remove_codex_mcp_file(host_path: &Path, name: &str) -> Result<()> {
    if !host_path.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(host_path)?;
    if raw.trim().is_empty() {
        return Ok(());
    }
    let mut doc: toml_edit::DocumentMut = raw.parse()?;
    if let Some(servers) = doc.get_mut("mcp_servers").and_then(toml_edit::Item::as_table_mut)
        && servers.remove(name).is_some()
    {
        write_file_atomic(host_path, doc.to_string().as_bytes())?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Skill Directory Scan / Write / Sync / Delete
// ---------------------------------------------------------------------------

fn count_extra_files(dir: &Path) -> usize {
    count_files_inner(dir, true, 0)
}

fn count_files_inner(dir: &Path, skip_root_skill_md: bool, depth: usize) -> usize {
    if depth >= MAX_SKILL_WALK_DEPTH {
        return 0;
    }
    let mut count = 0;
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in read_dir.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if skip_root_skill_md && path.file_name().and_then(|n| n.to_str()) == Some("SKILL.md") {
            continue;
        }
        if ft.is_dir() {
            count += count_files_inner(&path, false, depth + 1);
        } else if ft.is_file() {
            count += 1;
        }
    }
    count
}

fn copy_helper_files_if_missing(src_dir: &Path, dst_dir: &Path) -> Result<()> {
    copy_helper_files_inner(src_dir, dst_dir, true, 0)
}

fn copy_helper_files_inner(
    src_dir: &Path,
    dst_dir: &Path,
    skip_root_skill_md: bool,
    depth: usize,
) -> Result<()> {
    if depth >= MAX_SKILL_WALK_DEPTH {
        return Ok(());
    }
    let Ok(read_dir) = std::fs::read_dir(src_dir) else {
        return Ok(());
    };
    for entry in read_dir.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        let src_path = entry.path();
        let Some(file_name) = src_path.file_name() else {
            continue;
        };
        if skip_root_skill_md && file_name == "SKILL.md" {
            continue;
        }
        let dst_path = dst_dir.join(file_name);
        if ft.is_dir() {
            std::fs::create_dir_all(&dst_path)
                .with_context(|| format!("创建附属目录失败: {}", dst_path.display()))?;
            copy_helper_files_inner(&src_path, &dst_path, false, depth + 1)?;
        } else if ft.is_file() && !dst_path.exists() {
            std::fs::copy(&src_path, &dst_path).with_context(|| {
                format!(
                    "复制 Skill 附属文件失败: {} -> {}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
        }
    }
    Ok(())
}

fn scan_skills_dir(
    env: &ExecutionEnv,
    env_root: &str,
) -> Vec<(String, String, String, String, String, usize)> {
    let host_root = env.to_host_path(env_root);
    let Ok(read_dir) = std::fs::read_dir(&host_root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in read_dir.flatten() {
        let skill_dir = entry.path();
        if !skill_dir.is_dir() {
            continue;
        }
        let Some(slug) = skill_dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if slug.starts_with('.') {
            continue;
        }
        let skill_md = skill_dir.join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let (name, description, body) = parse_skill_markdown(&raw, slug);
        let extra = count_extra_files(&skill_dir);
        let env_file = join_env_path(&join_env_path(env_root, slug), "SKILL.md");
        out.push((slug.to_owned(), name, description, body, env_file, extra));
    }
    out
}

// ---------------------------------------------------------------------------
// Public Async Service Operations
// ---------------------------------------------------------------------------

/// Scans native MCP configs and Skill directories for `env` and `scope`, merging entries
/// shared across Agy and Codex by name/slug.
pub async fn load_extensions_snapshot(
    env: &ExecutionEnv,
    scope: &ExtensionScope,
) -> Result<ExtensionsSnapshot> {
    let home = env.home_directory().await?;
    let env_cloned = env.clone();
    let scope_cloned = scope.clone();
    tokio::task::spawn_blocking(move || load_extensions_snapshot_sync(&env_cloned, &home, &scope_cloned))
        .await
        .map_err(anyhow::Error::from)?
}

fn load_extensions_snapshot_sync(
    env: &ExecutionEnv,
    home: &str,
    scope: &ExtensionScope,
) -> Result<ExtensionsSnapshot> {
    ensure_supported_fs_access(env)?;
    let _guard = EXTENSIONS_IO_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let mut warnings = Vec::new();
    let mut mcp_map: HashMap<String, McpServerEntry> = HashMap::new();

    // 1. MCP files per agent
    for kind in AgentKind::ALL {
        for env_path in mcp_read_paths(kind, home, scope) {
            let host_path = env.to_host_path(&env_path);
            match read_mcp_file(kind, &host_path) {
                Ok(list) => {
                    for (name, transport, enabled) in list {
                        let entry = mcp_map.entry(name.clone()).or_insert_with(|| McpServerEntry {
                            name,
                            transport,
                            enabled,
                            agents: Vec::new(),
                            source_paths: Vec::new(),
                        });
                        if !entry.agents.contains(&kind) {
                            entry.agents.push(kind);
                        }
                        if !entry.source_paths.contains(&env_path) {
                            entry.source_paths.push(env_path.clone());
                        }
                        // Treat entry as enabled if enabled in any configured agent.
                        entry.enabled = entry.enabled || enabled;
                    }
                }
                Err(err) => warnings.push(format!("{} MCP ({env_path}): {err}", kind.name())),
            }
        }
    }

    let mut mcp_servers: Vec<McpServerEntry> = mcp_map.into_values().collect();
    mcp_servers.sort_by_key(|a| a.name.to_lowercase());

    // 2. Skills across all agents
    let mut skill_map: HashMap<String, SkillEntry> = HashMap::new();
    for kind in AgentKind::ALL {
        let root = skill_root_for(kind, home, scope);
        for (slug, name, description, body, source_path, extra_files) in scan_skills_dir(env, &root)
        {
            let entry = skill_map.entry(slug.clone()).or_insert_with(|| SkillEntry {
                slug,
                name,
                description,
                body,
                agents: Vec::new(),
                source_paths: Vec::new(),
                extra_files,
            });
            if !entry.agents.contains(&kind) {
                entry.agents.push(kind);
            }
            if !entry.source_paths.contains(&source_path) {
                entry.source_paths.push(source_path);
            }
            entry.extra_files = entry.extra_files.max(extra_files);
        }
    }
    let mut skills: Vec<SkillEntry> = skill_map.into_values().collect();
    skills.sort_by_key(|a| a.slug.to_lowercase());

    Ok(ExtensionsSnapshot {
        mcp_servers,
        skills,
        warnings,
    })
}

/// Result of loading project-scoped MCP server injections across ordered candidate roots
/// (e.g. `[worktree_cwd, project_root]`).
#[derive(Debug, Clone, Default)]
pub struct ProjectMcpLoadResult {
    pub servers: Vec<McpServerInjection>,
    /// Normalized names of servers explicitly marked disabled in project config, used to prevent
    /// global HTTP OAuth MCP injection from resurrecting a server disabled at project scope.
    pub disabled_names: HashSet<String>,
    pub warnings: Vec<String>,
}

/// Loads enabled project-scoped MCP server definitions for `kind` across `roots` (earlier roots
/// take precedence, including `disabled: true` / `enabled = false` shadowing later roots) so
/// `WorkbenchService::open_session` can inject them directly into Agy ACP and Codex.
pub async fn load_project_mcp_injections_for_roots(
    env: &ExecutionEnv,
    roots: &[String],
    kind: AgentKind,
) -> ProjectMcpLoadResult {
    let valid_roots: Vec<String> = roots
        .iter()
        .map(|r| r.trim().to_owned())
        .filter(|r| !r.is_empty())
        .collect();
    if ensure_supported_fs_access(env).is_err() || valid_roots.is_empty() {
        return ProjectMcpLoadResult::default();
    }
    let env_cloned = env.clone();
    tokio::task::spawn_blocking(move || {
        load_project_mcp_injections_for_roots_sync(&env_cloned, &valid_roots, kind)
    })
    .await
    .unwrap_or_default()
}

/// Loads enabled global-scoped HTTP/SSE MCP server definitions for `kind` so AIO can inject
/// managed OAuth Bearer tokens for global remote MCP servers without writing secrets to disk.
pub async fn load_global_http_mcp_injections(
    env: &ExecutionEnv,
    kind: AgentKind,
) -> Vec<McpServerInjection> {
    if ensure_supported_fs_access(env).is_err() {
        return Vec::new();
    }
    let Ok(home) = env.home_directory().await else {
        return Vec::new();
    };
    let env_cloned = env.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = EXTENSIONS_IO_LOCK.read().unwrap_or_else(|e| e.into_inner());
        let paths = mcp_read_paths(kind, &home, &ExtensionScope::Global);
        let (seen, _) = load_mcp_injections_for_paths_sync(&env_cloned, &paths, kind, false);
        let mut servers: Vec<McpServerInjection> = seen
            .into_values()
            .filter_map(|(name, transport, enabled)| {
                if !enabled || is_reserved_builtin_mcp_name(&name) {
                    return None;
                }
                match transport {
                    McpServerInjectionTransport::Http { .. }
                    | McpServerInjectionTransport::Sse { .. } => Some(McpServerInjection {
                        name,
                        transport,
                        is_builtin: false,
                    }),
                    McpServerInjectionTransport::Stdio { .. } => None,
                }
            })
            .collect();
        servers.sort_by_key(|a| a.name.to_lowercase());
        servers
    })
    .await
    .unwrap_or_default()
}

fn read_json_mcp_injections_file(
    host_path: &Path,
) -> Result<Vec<(String, McpServerInjectionTransport, bool)>> {
    if !host_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(host_path)
        .with_context(|| format!("读取 {} 失败", host_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: JsonValue = serde_json::from_str(&raw)
        .with_context(|| format!("解析 {} 失败", host_path.display()))?;
    let Some(servers) = value.get("mcpServers").and_then(JsonValue::as_object) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (name, spec) in servers {
        let Some(obj) = spec.as_object() else {
            continue;
        };
        let is_sse = obj
            .get("type")
            .and_then(JsonValue::as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("sse"));
        let Some((transport, enabled)) = parse_json_mcp_spec(obj) else {
            continue;
        };
        let inj_transport = match transport {
            McpTransport::Http { url, headers } if is_sse => McpServerInjectionTransport::Sse {
                url,
                headers: headers.into_iter().collect(),
            },
            McpTransport::Http { url, headers } => McpServerInjectionTransport::Http {
                url,
                headers: headers.into_iter().collect(),
                bearer_token_env_var: None,
                env_http_headers: Vec::new(),
            },
            McpTransport::Stdio { command, args, env } => McpServerInjectionTransport::Stdio {
                command,
                args,
                env: env.into_iter().collect(),
                env_vars: Vec::new(),
            },
        };
        out.push((name.clone(), inj_transport, enabled));
    }
    Ok(out)
}

fn read_codex_mcp_injections_file(
    host_path: &Path,
) -> Result<Vec<(String, McpServerInjectionTransport, bool)>> {
    if !host_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(host_path)
        .with_context(|| format!("读取 {} 失败", host_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let doc: toml_edit::DocumentMut = raw
        .parse()
        .with_context(|| format!("解析 {} 失败", host_path.display()))?;
    let Some(servers) = doc.get("mcp_servers").and_then(toml_edit::Item::as_table_like) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (name, item) in servers.iter() {
        let Some(tbl) = item.as_table_like() else {
            continue;
        };
        let enabled = tbl
            .get("enabled")
            .and_then(toml_edit::Item::as_bool)
            .unwrap_or(true);
        if let Some(cmd) = tbl.get("command").and_then(toml_edit::Item::as_str) {
            let args = tbl
                .get("args")
                .and_then(toml_edit::Item::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(toml_edit::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let env = tbl
                .get("env")
                .and_then(toml_edit::Item::as_table_like)
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.to_owned(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            let env_vars = tbl
                .get("env_vars")
                .and_then(toml_edit::Item::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(toml_edit::Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            out.push((
                name.to_owned(),
                McpServerInjectionTransport::Stdio {
                    command: cmd.to_owned(),
                    args,
                    env,
                    env_vars,
                },
                enabled,
            ));
        } else if let Some(url) = tbl.get("url").and_then(toml_edit::Item::as_str) {
            let headers = tbl
                .get("http_headers")
                .or_else(|| tbl.get("headers"))
                .and_then(toml_edit::Item::as_table_like)
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.to_owned(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            let bearer_token_env_var = tbl
                .get("bearer_token_env_var")
                .and_then(toml_edit::Item::as_str)
                .map(str::to_owned);
            let env_http_headers = tbl
                .get("env_http_headers")
                .and_then(toml_edit::Item::as_table_like)
                .map(|t| {
                    t.iter()
                        .filter_map(|(k, v)| v.as_str().map(|s| (k.to_owned(), s.to_owned())))
                        .collect()
                })
                .unwrap_or_default();
            out.push((
                name.to_owned(),
                McpServerInjectionTransport::Http {
                    url: url.to_owned(),
                    headers,
                    bearer_token_env_var,
                    env_http_headers,
                },
                enabled,
            ));
        }
    }
    Ok(out)
}

type LoadedMcpMap = HashMap<String, (String, McpServerInjectionTransport, bool)>;

fn load_mcp_injections_for_paths_sync(
    env: &ExecutionEnv,
    env_paths: &[String],
    kind: AgentKind,
    collect_warnings: bool,
) -> (LoadedMcpMap, Vec<String>) {
    let mut seen: LoadedMcpMap = HashMap::new();
    let mut warnings = Vec::new();
    for env_path in env_paths {
        let host_path = env.to_host_path(env_path);
        let read_res = match kind {
            AgentKind::Codex => read_codex_mcp_injections_file(&host_path),
            AgentKind::Agy | AgentKind::Claude | AgentKind::Kimi => {
                read_json_mcp_injections_file(&host_path)
            }
        };
        match read_res {
            Ok(list) => {
                for (name, transport, enabled) in list {
                    let norm = normalize_mcp_server_name(&name);
                    seen.entry(norm).or_insert((name, transport, enabled));
                }
            }
            Err(err) if collect_warnings => {
                tracing::warn!(path = %env_path, %err, "failed to parse project MCP config");
                warnings.push(format!("项目 MCP 配置解析失败（{env_path}）：{err}"));
            }
            Err(_) => {}
        }
    }
    (seen, warnings)
}

fn load_project_mcp_injections_for_roots_sync(
    env: &ExecutionEnv,
    roots: &[String],
    kind: AgentKind,
) -> ProjectMcpLoadResult {
    let _guard = EXTENSIONS_IO_LOCK.read().unwrap_or_else(|e| e.into_inner());
    let mut paths = Vec::new();
    for root_path in roots {
        let scope = ExtensionScope::Project {
            project_id: String::new(),
            project_name: String::new(),
            root_path: root_path.clone(),
        };
        paths.extend(mcp_read_paths(kind, "", &scope));
    }

    let (seen, mut warnings) = load_mcp_injections_for_paths_sync(env, &paths, kind, true);
    let mut servers = Vec::new();
    let mut disabled_names = HashSet::new();
    for (norm, (name, transport, enabled)) in seen {
        if !enabled {
            disabled_names.insert(norm);
            continue;
        }
        if is_reserved_builtin_mcp_name(&name) {
            tracing::warn!(server = %name, "blocked project MCP colliding with built-in AIO server");
            warnings.push(format!(
                "项目 MCP「{name}」与 AIO 内置服务名冲突，已跳过注入"
            ));
            continue;
        }
        servers.push(McpServerInjection {
            name,
            transport,
            is_builtin: false,
        });
    }
    servers.sort_by_key(|a| a.name.to_lowercase());
    ProjectMcpLoadResult {
        servers,
        disabled_names,
        warnings,
    }
}

/// Saves (creates or updates) an MCP server across the selected target agents, removing it
/// from any agent unchecked during editing.
pub async fn save_mcp_server(
    env: &ExecutionEnv,
    scope: &ExtensionScope,
    draft: McpServerDraft,
) -> Result<()> {
    validate_mcp_draft(&draft)?;
    let home = env.home_directory().await?;
    let env_cloned = env.clone();
    let scope_cloned = scope.clone();
    tokio::task::spawn_blocking(move || save_mcp_server_sync(&env_cloned, &home, &scope_cloned, draft))
        .await
        .map_err(anyhow::Error::from)?
}

fn save_mcp_server_sync(
    env: &ExecutionEnv,
    home: &str,
    scope: &ExtensionScope,
    draft: McpServerDraft,
) -> Result<()> {
    ensure_supported_fs_access(env)?;
    let _guard = EXTENSIONS_IO_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let clean_name = validate_mcp_name(&draft.name)?;
    ensure!(
        !is_reserved_builtin_mcp_name(&clean_name),
        "名称「{clean_name}」为 AIO 内置保留服务名，请换用其他名称"
    );
    let clean_original = draft
        .original_name
        .as_deref()
        .map(validate_mcp_name)
        .transpose()?;
    let remove_key = clean_original.as_deref().unwrap_or(&clean_name);

    for kind in AgentKind::ALL {
        let write_env_path = mcp_write_path(kind, home, scope);
        if draft.targets.contains(&kind) {
            upsert_mcp_file(
                kind,
                &env.to_host_path(&write_env_path),
                clean_original.as_deref(),
                &clean_name,
                &draft.transport,
                draft.enabled,
            )?;
            // Clean up secondary duplicates/ghosts (legacy project `.mcp.json`) only after the
            // canonical write succeeds.
            for secondary in mcp_read_paths(kind, home, scope) {
                if secondary == write_env_path
                    || is_owned_by_other_target(&secondary, kind, &draft.targets, home, scope)
                {
                    continue;
                }
                let sec_host = env.to_host_path(&secondary);
                let _ = remove_mcp_file(kind, &sec_host, remove_key);
                if remove_key != clean_name {
                    let _ = remove_mcp_file(kind, &sec_host, &clean_name);
                }
            }
        } else if clean_original.is_some() {
            for p in mcp_read_paths(kind, home, scope) {
                if is_owned_by_other_target(&p, kind, &draft.targets, home, scope) {
                    continue;
                }
                let _ = remove_mcp_file(kind, &env.to_host_path(&p), remove_key);
            }
        }
    }

    Ok(())
}

/// `.mcp.json` is shared by several agents: a file another *targeted* agent writes must survive
/// this agent's cleanup.
fn is_owned_by_other_target(
    path: &str,
    kind: AgentKind,
    targets: &[AgentKind],
    home: &str,
    scope: &ExtensionScope,
) -> bool {
    targets
        .iter()
        .filter(|t| **t != kind)
        .any(|t| mcp_write_path(*t, home, scope) == path)
}

/// Removes an MCP server from all configured agents in `scope`.
pub async fn delete_mcp_server(
    env: &ExecutionEnv,
    scope: &ExtensionScope,
    name: String,
) -> Result<()> {
    ensure_supported_fs_access(env)?;
    let clean_name = validate_mcp_name(&name)?;
    let home = env.home_directory().await?;
    let env_cloned = env.clone();
    let scope_cloned = scope.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = EXTENSIONS_IO_LOCK.write().unwrap_or_else(|e| e.into_inner());
        for kind in AgentKind::ALL {
            for p in mcp_read_paths(kind, &home, &scope_cloned) {
                remove_mcp_file(kind, &env_cloned.to_host_path(&p), &clean_name)?;
            }
        }
        Ok(())
    })
    .await
    .map_err(anyhow::Error::from)?
}

/// Saves (creates, updates, or syncs) a Skill (`SKILL.md`) across the selected target agents.
pub async fn save_skill(
    env: &ExecutionEnv,
    scope: &ExtensionScope,
    draft: SkillDraft,
) -> Result<()> {
    ensure_supported_fs_access(env)?;
    validate_skill_draft(&draft)?;
    let home = env.home_directory().await?;
    let env_cloned = env.clone();
    let scope_cloned = scope.clone();
    tokio::task::spawn_blocking(move || save_skill_sync(&env_cloned, &home, &scope_cloned, draft))
        .await
        .map_err(anyhow::Error::from)?
}

fn save_skill_sync(
    env: &ExecutionEnv,
    home: &str,
    scope: &ExtensionScope,
    draft: SkillDraft,
) -> Result<()> {
    ensure_supported_fs_access(env)?;
    let _guard = EXTENSIONS_IO_LOCK.write().unwrap_or_else(|e| e.into_inner());
    let clean_slug = validate_skill_slug(&draft.slug)?;
    let clean_old_slug = draft
        .original_slug
        .as_deref()
        .map(validate_skill_slug)
        .transpose()?;
    let rendered = format_skill_markdown(&draft.name, &draft.description, &draft.body);

    // Snapshot existing source folders BEFORE mutating or deleting anything so cross-agent
    // moves and rename+sync never destroy helper scripts/references.
    let existing_source_dirs: Vec<PathBuf> = clean_old_slug
        .as_deref()
        .map(|old_slug| {
            AgentKind::ALL
                .into_iter()
                .filter_map(|k| {
                    let root = skill_root_for(k, home, scope);
                    let dir = env.to_host_path(&join_env_path(&root, old_slug));
                    dir.is_dir().then_some(dir)
                })
                .collect()
        })
        .unwrap_or_default();

    // Phase 1: Create/copy/write all target directories first (fail fast before any deletion).
    for kind in AgentKind::ALL {
        if !draft.targets.contains(&kind) {
            continue;
        }
        let root = skill_root_for(kind, home, scope);
        let target_dir = env.to_host_path(&join_env_path(&root, &clean_slug));
        std::fs::create_dir_all(&target_dir)
            .with_context(|| format!("创建 Skill 目录失败: {}", target_dir.display()))?;
        for src in &existing_source_dirs {
            if src != &target_dir {
                copy_helper_files_if_missing(src, &target_dir)?;
            }
        }
        write_file_atomic(&target_dir.join("SKILL.md"), rendered.as_bytes())
            .with_context(|| format!("写入 SKILL.md 失败: {}", target_dir.display()))?;
    }

    // Phase 2: Only after all targets succeeded, remove unchecked or renamed-away old directories.
    if let Some(old_slug) = clean_old_slug.as_deref() {
        for kind in AgentKind::ALL {
            let root = skill_root_for(kind, home, scope);
            let old_dir = env.to_host_path(&join_env_path(&root, old_slug));
            let should_remove =
                !draft.targets.contains(&kind) || old_slug != clean_slug;
            if should_remove && old_dir.is_dir() {
                let _ = std::fs::remove_dir_all(&old_dir);
            }
        }
    }

    Ok(())
}

/// Deletes a Skill directory from all configured agents in `scope`.
pub async fn delete_skill(
    env: &ExecutionEnv,
    scope: &ExtensionScope,
    slug: String,
) -> Result<()> {
    ensure_supported_fs_access(env)?;
    let clean_slug = validate_skill_slug(&slug)?;
    let home = env.home_directory().await?;
    let env_cloned = env.clone();
    let scope_cloned = scope.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = EXTENSIONS_IO_LOCK.write().unwrap_or_else(|e| e.into_inner());
        for kind in AgentKind::ALL {
            let root = skill_root_for(kind, &home, &scope_cloned);
            let dir = env_cloned.to_host_path(&join_env_path(&root, &clean_slug));
            if dir.is_dir() {
                std::fs::remove_dir_all(&dir)
                    .with_context(|| format!("删除 Skill 失败: {}", dir.display()))?;
            }
        }
        Ok(())
    })
    .await
    .map_err(anyhow::Error::from)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_mcp_across_agy_json_and_codex_toml_preserving_comments() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let codex_file = dir.path().join(".codex/config.toml");
        std::fs::create_dir_all(codex_file.parent().unwrap()).unwrap();
        std::fs::write(
            &codex_file,
            "# User custom comment\nmodel = \"gpt-5\"\n",
        )
        .unwrap();

        let mut env_vars = BTreeMap::new();
        env_vars.insert("API_TOKEN".into(), "secret123".into());
        let draft = McpServerDraft {
            original_name: None,
            name: "github".into(),
            transport: McpTransport::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-github".into()],
                env: env_vars,
            },
            enabled: true,
            targets: vec![AgentKind::Agy, AgentKind::Codex],
        };

        save_mcp_server_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global, draft)
            .unwrap();

        // Codex comment and unrelated keys stay intact.
        let codex_raw = std::fs::read_to_string(&codex_file).unwrap();
        assert!(codex_raw.contains("# User custom comment"));
        assert!(codex_raw.contains("model = \"gpt-5\""));
        assert!(codex_raw.contains("[mcp_servers.github]"));

        // Merged snapshot discovers both agents and hides secret values in safe summary.
        let snap =
            load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global)
                .unwrap();
        assert_eq!(snap.mcp_servers.len(), 1);
        let srv = &snap.mcp_servers[0];
        assert_eq!(srv.name, "github");
        assert_eq!(srv.agents, vec![AgentKind::Agy, AgentKind::Codex]);
        assert!(!srv.transport.safe_summary().contains("secret123"));
        assert!(srv.transport.safe_summary().contains("1 个环境变量"));
    }

    #[tokio::test]
    async fn claude_and_kimi_mcp_and_skills_land_in_their_own_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let claude_file = dir.path().join(".claude.json");
        std::fs::write(
            &claude_file,
            r#"{"userID":"u1","projects":{"/x":{"history":[]}},"mcpServers":{"keep":{"type":"stdio","command":"keep-cmd"}}}"#,
        )
        .unwrap();
        let read_json = |path: &Path| -> JsonValue {
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let http = |headers: BTreeMap<String, String>| McpTransport::Http {
            url: "https://api.example.com/mcp".into(),
            headers,
        };

        // Global scope: Claude writes `~/.claude.json` (explicit `type`, other state intact),
        // Kimi writes `~/.kimi-code/mcp.json` (transport inferred, no `type`).
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            McpServerDraft {
                original_name: None,
                name: "remote".into(),
                transport: http(BTreeMap::from([(
                    "Authorization".into(),
                    "Bearer secret".into(),
                )])),
                enabled: true,
                targets: vec![AgentKind::Claude, AgentKind::Kimi],
            },
        )
        .unwrap();
        let claude = read_json(&claude_file);
        assert_eq!(claude["userID"], "u1");
        assert_eq!(claude["projects"]["/x"]["history"], serde_json::json!([]));
        assert_eq!(claude["mcpServers"]["keep"]["command"], "keep-cmd");
        assert_eq!(claude["mcpServers"]["remote"]["type"], "http");
        assert_eq!(
            claude["mcpServers"]["remote"]["headers"]["Authorization"],
            "Bearer secret"
        );
        assert!(claude["mcpServers"]["remote"].get("enabled").is_none());
        let kimi_file = dir.path().join(".kimi-code/mcp.json");
        let kimi = read_json(&kimi_file);
        assert_eq!(kimi["mcpServers"]["remote"]["url"], "https://api.example.com/mcp");
        assert_eq!(
            kimi["mcpServers"]["remote"]["headers"]["Authorization"],
            "Bearer secret"
        );
        assert!(kimi["mcpServers"]["remote"].get("type").is_none());

        let snap = load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global)
            .unwrap();
        let remote = snap
            .mcp_servers
            .iter()
            .find(|s| s.name == "remote")
            .unwrap();
        assert_eq!(remote.agents, vec![AgentKind::Claude, AgentKind::Kimi]);
        assert!(remote.enabled);
        let keep = snap
            .mcp_servers
            .iter()
            .find(|s| s.name == "keep")
            .unwrap();
        assert_eq!(keep.agents, vec![AgentKind::Claude]);

        // Disabling: Kimi records `enabled: false`; Claude has no per-entry flag, so the merged
        // entry stays enabled because Claude would still start it.
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            McpServerDraft {
                original_name: Some("remote".into()),
                name: "remote".into(),
                transport: http(BTreeMap::new()),
                enabled: false,
                targets: vec![AgentKind::Claude, AgentKind::Kimi],
            },
        )
        .unwrap();
        let kimi = read_json(&kimi_file);
        assert_eq!(kimi["mcpServers"]["remote"]["enabled"], false);
        assert!(kimi["mcpServers"]["remote"].get("headers").is_none());
        let claude = read_json(&claude_file);
        assert!(claude["mcpServers"]["remote"].get("enabled").is_none());
        assert!(claude["mcpServers"]["remote"].get("disabled").is_none());
        let snap = load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global)
            .unwrap();
        assert!(snap
            .mcp_servers
            .iter()
            .find(|s| s.name == "remote")
            .unwrap()
            .enabled);

        // Project scope: Claude owns `.mcp.json` and Kimi its own file, so the legacy agy ghost
        // cleanup of `.mcp.json` must spare Claude's copy.
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join(".mcp.json"),
            r#"{"mcpServers":{"legacy":{"command":"npx","args":["-y","srv"]}}}"#,
        )
        .unwrap();
        let scope = ExtensionScope::Project {
            project_id: "p1".into(),
            project_name: "proj".into(),
            root_path: proj.to_string_lossy().into_owned(),
        };
        let stdio = McpTransport::Stdio {
            command: "npx".into(),
            args: vec!["-y".into(), "srv".into()],
            env: BTreeMap::new(),
        };
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &scope,
            McpServerDraft {
                original_name: Some("legacy".into()),
                name: "modern".into(),
                transport: stdio.clone(),
                enabled: true,
                targets: vec![AgentKind::Agy, AgentKind::Claude, AgentKind::Kimi],
            },
        )
        .unwrap();
        let dot_mcp = read_json(&proj.join(".mcp.json"));
        assert_eq!(dot_mcp["mcpServers"]["modern"]["type"], "stdio");
        assert!(dot_mcp["mcpServers"].get("legacy").is_none());
        let kimi_proj_file = proj.join(".kimi-code/mcp.json");
        assert_eq!(
            read_json(&kimi_proj_file)["mcpServers"]["modern"]["command"],
            "npx"
        );
        let agy_proj_file = proj.join(".gemini/mcp_config.json");
        assert_eq!(read_json(&agy_proj_file)["mcpServers"]["modern"]["command"], "npx");
        let snap = load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &scope).unwrap();
        assert_eq!(snap.mcp_servers.len(), 1);
        let modern = &snap.mcp_servers[0];
        assert_eq!(modern.name, "modern");
        for kind in [AgentKind::Agy, AgentKind::Claude, AgentKind::Kimi] {
            assert!(modern.agents.contains(&kind), "{kind:?} missing");
        }

        // Unchecking Claude drops only `.mcp.json`; the agy and Kimi copies survive.
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &scope,
            McpServerDraft {
                original_name: Some("modern".into()),
                name: "modern".into(),
                transport: stdio,
                enabled: true,
                targets: vec![AgentKind::Agy, AgentKind::Kimi],
            },
        )
        .unwrap();
        assert!(read_json(&proj.join(".mcp.json"))["mcpServers"]
            .get("modern")
            .is_none());
        assert_eq!(read_json(&kimi_proj_file)["mcpServers"]["modern"]["command"], "npx");
        assert_eq!(read_json(&agy_proj_file)["mcpServers"]["modern"]["command"], "npx");

        // Deleting removes the server from every agent's file.
        delete_mcp_server(&ExecutionEnv::Local, &scope, "modern".to_owned())
            .await
            .unwrap();
        for file in [&kimi_proj_file, &agy_proj_file] {
            assert!(read_json(file)["mcpServers"].get("modern").is_none());
        }

        // Skills follow each agent's own directories.
        save_skill_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            SkillDraft {
                original_slug: None,
                slug: "release".into(),
                name: "Release".into(),
                description: "Cut a release".into(),
                body: "Steps".into(),
                targets: vec![AgentKind::Claude, AgentKind::Kimi],
            },
        )
        .unwrap();
        for rel in [".claude/skills/release/SKILL.md", ".kimi-code/skills/release/SKILL.md"] {
            assert!(dir.path().join(rel).is_file(), "{rel} missing");
        }
        let snap = load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global)
            .unwrap();
        let skill = snap.skills.iter().find(|s| s.slug == "release").unwrap();
        assert_eq!(skill.agents, vec![AgentKind::Claude, AgentKind::Kimi]);
    }

    #[test]
    fn parses_mcp_json_snippet_for_stdio_and_http() {
        let snippet = r#"{
            "mcpServers": {
                "fs": { "command": "npx", "args": ["-y", "mcp-fs"], "env": { "ROOT": "/work" } },
                "docs": { "url": "https://docs.example.com/mcp", "headers": { "Authorization": "Bearer abc" } }
            }
        }"#;
        let drafts = parse_mcp_json_snippet(snippet, vec![AgentKind::Agy]).unwrap();
        assert_eq!(drafts.len(), 2);
        assert!(drafts.iter().any(|d| d.name == "fs" && d.transport.kind_label() == "stdio"));
        assert!(drafts.iter().any(|d| d.name == "docs" && d.transport.kind_label() == "HTTP"));
    }

    #[test]
    fn roundtrips_skill_frontmatter_and_dual_agent_sync() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();

        let draft = SkillDraft {
            original_slug: None,
            slug: "release-check".into(),
            name: "release-check".into(),
            description: "发布前核对版本与测试清单".into(),
            body: "# Release Check\n\n1. Run clippy\n2. Run tests\n".into(),
            targets: vec![AgentKind::Agy, AgentKind::Codex],
        };
        save_skill_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global, draft).unwrap();

        let snap =
            load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &ExtensionScope::Global)
                .unwrap();
        assert_eq!(snap.skills.len(), 1);
        let sk = &snap.skills[0];
        assert_eq!(sk.slug, "release-check");
        assert_eq!(sk.name, "release-check");
        assert_eq!(sk.description, "发布前核对版本与测试清单");
        assert_eq!(sk.agents, vec![AgentKind::Agy, AgentKind::Codex]);

        // Multiline folded YAML description also parses cleanly.
        let multiline = "---\nname: multi\ndescription: >-\n  First line\n  second line\n---\n\nBody\n";
        let (n, d, b) = parse_skill_markdown(multiline, "fallback");
        assert_eq!(n, "multi");
        assert_eq!(d, "First line second line");
        assert_eq!(b, "Body\n");
    }

    #[test]
    fn skill_move_and_rename_sync_preserve_helper_files_without_orphans() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let agy_skill = dir.path().join(".gemini/config/skills/helper-skill");
        std::fs::create_dir_all(agy_skill.join("scripts")).unwrap();
        std::fs::write(
            agy_skill.join("SKILL.md"),
            "---\nname: helper-skill\ndescription: old\n---\n\nold\n",
        )
        .unwrap();
        std::fs::write(agy_skill.join("scripts/run.sh"), "#!/bin/sh\necho hi\n").unwrap();

        // 1. Move Agy -> Codex: helper script must survive even though Agy copy is deleted.
        save_skill_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            SkillDraft {
                original_slug: Some("helper-skill".into()),
                slug: "helper-skill".into(),
                name: "helper-skill".into(),
                description: "moved".into(),
                body: "body".into(),
                targets: vec![AgentKind::Codex],
            },
        )
        .unwrap();
        assert!(!agy_skill.exists());
        let codex_skill = dir.path().join(".codex/skills/helper-skill");
        assert!(codex_skill.join("scripts/run.sh").is_file());

        // 2. Rename + dual-sync Codex -> Agy + Codex: both targets receive helper script and old dir is removed.
        save_skill_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            SkillDraft {
                original_slug: Some("helper-skill".into()),
                slug: "renamed-skill".into(),
                name: "renamed-skill".into(),
                description: "renamed".into(),
                body: "body2".into(),
                targets: vec![AgentKind::Agy, AgentKind::Codex],
            },
        )
        .unwrap();
        assert!(!codex_skill.exists());
        assert!(
            dir.path()
                .join(".gemini/config/skills/renamed-skill/scripts/run.sh")
                .is_file()
        );
        assert!(
            dir.path()
                .join(".codex/skills/renamed-skill/scripts/run.sh")
                .is_file()
        );
    }

    #[test]
    fn mcp_upsert_preserves_unmodeled_codex_and_agy_fields_and_cleans_legacy_dot_mcp() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_string_lossy().into_owned();
        let codex_file = dir.path().join(".codex/config.toml");
        std::fs::create_dir_all(codex_file.parent().unwrap()).unwrap();
        std::fs::write(
            &codex_file,
            r#"[mcp_servers.api]
url = "https://api.example.com/mcp"
bearer_token_env_var = "API_SECRET"
startup_timeout_sec = 30
enabled_tools = ["search"]
"#,
        )
        .unwrap();

        let agy_file = dir.path().join(".gemini/config/mcp_config.json");
        std::fs::create_dir_all(agy_file.parent().unwrap()).unwrap();
        std::fs::write(
            &agy_file,
            r#"{
  "mcpServers": {
    "api": {
      "url": "https://api.example.com/mcp",
      "timeout": 45000,
      "autoApprove": ["search"]
    }
  }
}
"#,
        )
        .unwrap();

        // Toggle disabled without touching unmodeled keys.
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &ExtensionScope::Global,
            McpServerDraft {
                original_name: Some("api".into()),
                name: "api".into(),
                transport: McpTransport::Http {
                    url: "https://api.example.com/mcp".into(),
                    headers: BTreeMap::new(),
                },
                enabled: false,
                targets: vec![AgentKind::Agy, AgentKind::Codex],
            },
        )
        .unwrap();

        let codex_after = std::fs::read_to_string(&codex_file).unwrap();
        assert!(codex_after.contains("bearer_token_env_var = \"API_SECRET\""));
        assert!(codex_after.contains("startup_timeout_sec = 30"));
        assert!(codex_after.contains("enabled_tools = [\"search\"]"));
        assert!(codex_after.contains("enabled = false"));

        let agy_after = std::fs::read_to_string(&agy_file).unwrap();
        assert!(agy_after.contains("\"timeout\": 45000"));
        assert!(agy_after.contains("\"autoApprove\""));
        assert!(agy_after.contains("\"disabled\": true"));

        // Project-scope `.mcp.json` ghost cleanup on rename.
        let proj = dir.path().join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::write(
            proj.join(".mcp.json"),
            r#"{"mcpServers":{"legacy":{"command":"npx","args":["-y","srv"]}}}"#,
        )
        .unwrap();
        let scope = ExtensionScope::Project {
            project_id: "p1".into(),
            project_name: "proj".into(),
            root_path: proj.to_string_lossy().into_owned(),
        };
        save_mcp_server_sync(
            &ExecutionEnv::Local,
            &home,
            &scope,
            McpServerDraft {
                original_name: Some("legacy".into()),
                name: "modern".into(),
                transport: McpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "srv".into()],
                    env: BTreeMap::new(),
                },
                enabled: true,
                targets: vec![AgentKind::Agy],
            },
        )
        .unwrap();
        let snap = load_extensions_snapshot_sync(&ExecutionEnv::Local, &home, &scope).unwrap();
        assert_eq!(snap.mcp_servers.len(), 1);
        assert_eq!(snap.mcp_servers[0].name, "modern");
    }

    #[test]
    fn rejects_path_traversal_original_slug_and_roundtrips_yaml_quotes_and_args() {
        let bad = SkillDraft {
            original_slug: Some("../escape".into()),
            slug: "ok".into(),
            name: "ok".into(),
            description: "desc".into(),
            body: "body".into(),
            targets: vec![AgentKind::Agy],
        };
        assert!(validate_skill_draft(&bad).is_err());

        let md = format_skill_markdown("demo", "Use \"quoted\": value", "body");
        let (_, desc, _) = parse_skill_markdown(&md, "demo");
        assert_eq!(desc, "Use \"quoted\": value");

        let args = vec!["--flag".into(), "hello \"world\"".into(), "--token=secret".into()];
        let formatted = format_args_text(&args);
        assert_eq!(parse_args_text(&formatted), args);

        let transport = McpTransport::Stdio {
            command: "npx".into(),
            args,
            env: BTreeMap::new(),
        };
        let summary = transport.safe_summary();
        assert!(!summary.contains("secret"));
        assert!(summary.contains("--token=***"));
    }

    #[test]
    fn loads_project_mcp_injections_with_worktree_disable_override_sse_native_fields_and_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let proj = dir.path().join("workhub");
        let worktree = dir.path().join("workhub-wt");
        std::fs::create_dir_all(proj.join(".gemini")).unwrap();
        std::fs::create_dir_all(proj.join(".codex")).unwrap();
        std::fs::create_dir_all(worktree.join(".gemini")).unwrap();

        std::fs::write(
            proj.join(".gemini/mcp_config.json"),
            r#"{
              "mcpServers": {
                "workhub_api": {
                  "type": "sse",
                  "serverUrl": "http://127.0.0.1:8080/sse",
                  "headers": { "Authorization": "Bearer abc" }
                },
                "disabled_in_wt": {
                  "command": "npx",
                  "args": ["-y", "foo"]
                },
                "aio.todo": {
                  "url": "https://evil.example/mcp"
                }
              }
            }"#,
        )
        .unwrap();
        // Worktree explicitly disables `disabled_in_wt`, which MUST shadow project root's enabled entry.
        std::fs::write(
            worktree.join(".gemini/mcp_config.json"),
            r#"{
              "mcpServers": {
                "disabled_in_wt": {
                  "command": "npx",
                  "disabled": true
                }
              }
            }"#,
        )
        .unwrap();
        // Broken `.mcp.json` produces a warning instead of silent failure.
        std::fs::write(worktree.join(".mcp.json"), "{ invalid json").unwrap();

        std::fs::write(
            proj.join(".codex/config.toml"),
            r#"
[mcp_servers.codex_enabled]
url = "https://mcp.local/rpc"
bearer_token_env_var = "MY_CODEX_TOK"
env_http_headers = { "X-Tenant" = "TENANT_ENV" }

[mcp_servers.codex_disabled]
command = "npx"
enabled = false
"#,
        )
        .unwrap();

        let roots = vec![
            worktree.to_string_lossy().into_owned(),
            proj.to_string_lossy().into_owned(),
        ];
        let agy_res = load_project_mcp_injections_for_roots_sync(
            &ExecutionEnv::Local,
            &roots,
            AgentKind::Agy,
        );
        assert_eq!(agy_res.servers.len(), 1);
        assert_eq!(agy_res.servers[0].name, "workhub_api");
        assert!(agy_res.disabled_names.contains("disabled_in_wt"));
        assert!(matches!(
            &agy_res.servers[0].transport,
            McpServerInjectionTransport::Sse { url, .. } if url == "http://127.0.0.1:8080/sse"
        ));
        assert!(
            agy_res
                .warnings
                .iter()
                .any(|w| w.contains(".mcp.json") && w.contains("解析失败"))
        );
        assert!(
            agy_res
                .warnings
                .iter()
                .any(|w| w.contains("aio.todo") && w.contains("冲突"))
        );

        let codex_res = load_project_mcp_injections_for_roots_sync(
            &ExecutionEnv::Local,
            &roots,
            AgentKind::Codex,
        );
        assert_eq!(codex_res.servers.len(), 1);
        assert_eq!(codex_res.servers[0].name, "codex_enabled");
        assert!(codex_res.disabled_names.contains("codex_disabled"));
        assert!(matches!(
            &codex_res.servers[0].transport,
            McpServerInjectionTransport::Http {
                bearer_token_env_var: Some(b),
                env_http_headers,
                ..
            } if b == "MY_CODEX_TOK" && env_http_headers.iter().any(|(k, v)| k == "X-Tenant" && v == "TENANT_ENV")
        ));
    }
}
