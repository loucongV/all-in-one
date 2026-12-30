//! Protocol-independent contract shared by the workbench and CLI adapters.
mod commands;
pub use commands::{AgentCommand, FastModeChange};
pub mod stdio_rpc;
pub mod types;
pub use types::*;

pub use aio_platform::EnvOverlay;
use aio_platform::ExecutionEnv;
pub use async_trait::async_trait;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    Agy,
    Codex,
    Claude,
    Kimi,
}

impl AgentKind {
    pub const ALL: [Self; 4] = [Self::Agy, Self::Codex, Self::Claude, Self::Kimi];

    pub fn name(self) -> &'static str {
        match self {
            Self::Agy => "Agy",
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Kimi => "Kimi",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Kimi => "kimi",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "agy" => Some(Self::Agy),
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            "kimi" => Some(Self::Kimi),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ConfigKey {
    Mode,
    Model,
    ThoughtLevel,
}

#[derive(Debug, Clone, Default)]
pub struct AgentReport {
    pub health: CliHealth,
    pub quota: Option<QuotaSnapshot>,
    pub servers: Vec<McpServerSummary>,
    pub commands: Vec<SlashCommandInfo>,
    pub available_models: Vec<SelectOption>,
    pub config_dir: Option<String>,
    pub warnings: Vec<String>,
    pub probing: bool,
}

impl AgentReport {
    pub fn ready(&self) -> bool {
        self.health.signed_in == Some(true) && self.health.error.is_none()
    }

    pub fn state(&self) -> &'static str {
        if self.probing {
            return "探测中";
        }
        let health = &self.health;
        match (health.installed, health.signed_in, &health.error) {
            (false, _, None) => "未探测",
            (false, _, Some(_)) => "未安装或路径无效",
            (_, Some(false), _) => "未登录",
            (_, _, Some(_)) => "连接异常",
            (_, Some(true), _) => "已就绪",
            _ => "登录状态未知",
        }
    }
}

/// Built-in AIO MCP server names reserved exclusively for in-process AIO services.
pub const RESERVED_BUILTIN_MCP_NAMES: &[&str] =
    &["aio_todo", "aio_workbench", "aio_orchestrator"];

/// Normalizes an MCP server name to lowercase ASCII alphanumerics + `_` for collision checks.
pub fn normalize_mcp_server_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Returns `true` if `name` matches or normalizes to a reserved built-in AIO MCP server name
/// (e.g. `aio.todo`, `aio-workbench`, `aio.orchestrator`).
pub fn is_reserved_builtin_mcp_name(name: &str) -> bool {
    let norm = normalize_mcp_server_name(name);
    RESERVED_BUILTIN_MCP_NAMES.contains(&norm.as_str())
}

const BLOCKED_ENV_VAR_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "GIT_",
    "AIO_",
    "COR_",
    "CORECLR_",
    "DOTNET_",
    "OPENSSL_",
    "SSL_",
    "PYTHON",
    "NODE_",
    "NPM_CONFIG_",
    "PIP_",
];

const BLOCKED_ENV_VARS: &[&str] = &[
    "PATH",
    "PATHEXT",
    "IFS",
    "BASH_ENV",
    "ENV",
    "CDPATH",
    "SHELLOPTS",
    "BASHOPTS",
    "PS4",
    "PROMPT_COMMAND",
    "SHELL",
    "ZDOTDIR",
    "FPATH",
    "KSH_ENV",
    "HISTFILE",
    "BASH_XTRACEFD",
    "HOME",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "SUDO_ASKPASS",
    "PSMODULEPATH",
    "WINDIR",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "COMSPEC",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "PROGRAMFILES",
    "PROGRAMDATA",
    "TEMP",
    "TMP",
    "WSLENV",
    "SSH_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "CURL_HOME",
    "CURL_CA_BUNDLE",
    "SSLKEYLOGFILE",
    "WGETRC",
    "NETRC",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "GOFLAGS",
    "GOENV",
    "RUBYLIB",
    "RUBYOPT",
    "PERL5LIB",
    "PERLLIB",
    "PERL5OPT",
    "PERL5DB",
    "CLASSPATH",
    "GCONV_PATH",
    "HOSTALIASES",
    "LOCPATH",
    "GLIBC_TUNABLES",
    "MALLOC_TRACE",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
];

/// Validates that `name` is a syntactically valid ASCII environment variable name and does not
/// match any dangerous loader, shell, proxy, TLS, Git, CLR, or runtime hijack variable.
pub fn validate_safe_env_var_name(name: &str) -> Result<()> {
    anyhow::ensure!(
        !name.is_empty() && name.len() <= 128,
        "无效的环境变量名：{name}（长度需在 1..=128 之间）"
    );
    let mut bytes = name.bytes();
    let first = bytes.next().unwrap_or_default();
    anyhow::ensure!(
        first.is_ascii_alphabetic() || first == b'_',
        "无效的环境变量名：{name}（必须以英文字母或下划线开头）"
    );
    anyhow::ensure!(
        bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "无效的环境变量名：{name}（仅允许 ASCII 字母、数字与下划线）"
    );
    let upper = name.to_ascii_uppercase();
    if BLOCKED_ENV_VARS.contains(&upper.as_str())
        || BLOCKED_ENV_VAR_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
    {
        anyhow::bail!("安全策略拦截：禁止将凭据或项目配置注入受保护的环境变量 `{name}`");
    }
    Ok(())
}

/// Returns `true` if `name` is a syntactically valid RFC 7230 HTTP header token name.
pub fn is_valid_http_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 256
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// Returns `true` if `value` is safe as an HTTP header value (no CR, LF, NUL, or control bytes
/// other than horizontal tab).
pub fn is_valid_http_header_value(value: &str) -> bool {
    !value
        .bytes()
        .any(|b| b == b'\r' || b == b'\n' || b == 0 || (b < 0x20 && b != b'\t') || b == 0x7f)
}

/// Validates both HTTP header name and value to prevent CRLF / header injection across adapters.
pub fn is_valid_http_header(name: &str, value: &str) -> bool {
    is_valid_http_header_name(name) && is_valid_http_header_value(value)
}

/// Filters per-session MCP server injections with a unified security policy across all Agent
/// adapters:
/// - drops blank names;
/// - rejects non-builtin servers whose normalized name collides with reserved built-in AIO names;
/// - deduplicates by normalized server name, guaranteeing built-in servers always take priority.
pub fn filter_mcp_injections(servers: &[McpServerInjection]) -> Vec<&McpServerInjection> {
    let mut seen_builtins = std::collections::HashSet::new();
    for server in servers {
        let trimmed = server.name.trim();
        if server.is_builtin && !trimmed.is_empty() {
            seen_builtins.insert(normalize_mcp_server_name(trimmed));
        }
    }

    let mut seen = std::collections::HashSet::new();
    let mut filtered = Vec::with_capacity(servers.len());
    for server in servers {
        let trimmed = server.name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = normalize_mcp_server_name(trimmed);
        if !server.is_builtin
            && (is_reserved_builtin_mcp_name(trimmed) || seen_builtins.contains(&norm))
        {
            continue;
        }
        if !seen.insert(norm) {
            continue;
        }
        filtered.push(server);
    }
    filtered
}

/// Parses a standard JSON `mcpServers` config file (`{"mcpServers": { ... }}`) and appends enabled
/// entries into `out`, replacing any prior entry with the same server name so later files
/// (e.g. project `.mcp.json`) cleanly override earlier user-scope entries.
pub fn append_json_mcp_summaries(raw: &[u8], source: &str, out: &mut Vec<McpServerSummary>) {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(raw) else {
        return;
    };
    let Some(servers) = val.get("mcpServers").and_then(|v| v.as_object()) else {
        return;
    };
    for (name, cfg) in servers {
        if cfg.get("enabled").and_then(|v| v.as_bool()) == Some(false)
            || cfg.get("disabled").and_then(|v| v.as_bool()) == Some(true)
        {
            out.retain(|s| s.name != *name);
            continue;
        }
        let url = cfg
            .get("url")
            .or_else(|| cfg.get("serverUrl"))
            .or_else(|| cfg.get("httpUrl"))
            .and_then(|v| v.as_str());
        let command = cfg.get("command").and_then(|v| v.as_str());
        let explicit_type = cfg.get("type").and_then(|v| v.as_str());

        let (transport, target) = if let Some(u) = url {
            let transport = match explicit_type {
                Some(t) if t.eq_ignore_ascii_case("sse") => "sse",
                _ => "http",
            };
            (transport.to_owned(), u.to_owned())
        } else if let Some(cmd) = command {
            let args: Vec<&str> = cfg
                .get("args")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                .unwrap_or_default();
            let target = if args.is_empty() {
                cmd.to_owned()
            } else {
                format!("{cmd} {}", args.join(" "))
            };
            ("stdio".to_owned(), target)
        } else {
            continue;
        };

        out.retain(|s| s.name != *name);
        out.push(McpServerSummary {
            name: name.clone(),
            transport,
            target,
            source: source.to_owned(),
        });
    }
}

/// Transport payload for a per-session injected MCP server (built-in AIO tools or project-scoped
/// user MCP servers injected dynamically at session start).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerInjectionTransport {
    Http {
        url: String,
        headers: Vec<(String, String)>,
        bearer_token_env_var: Option<String>,
        env_http_headers: Vec<(String, String)>,
    },
    Sse {
        url: String,
        headers: Vec<(String, String)>,
    },
    Stdio {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        env_vars: Vec<String>,
    },
}

/// Per-session MCP server descriptor injected into Agent CLI connections (`agy --acp`
/// `session/new` & `session/load` `mcpServers`, or `codex -c mcp_servers.*`) without mutating
/// global CLI config files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerInjection {
    pub name: String,
    pub transport: McpServerInjectionTransport,
    /// `true` only for AIO's own in-process MCP server (`aio_workbench` / `aio_orchestrator`).
    pub is_builtin: bool,
}

impl McpServerInjection {
    pub fn bearer_http(
        name: impl Into<String>,
        url: impl Into<String>,
        bearer_token: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            transport: McpServerInjectionTransport::Http {
                url: url.into(),
                headers: vec![(
                    "Authorization".to_owned(),
                    format!("Bearer {}", bearer_token.into()),
                )],
                bearer_token_env_var: None,
                env_http_headers: Vec::new(),
            },
            is_builtin: true,
        }
    }
}

pub struct Target<'a> {
    pub env: &'a ExecutionEnv,
    pub binary: &'a str,
    pub cwd: &'a str,
    pub mcp_servers: &'a [McpServerInjection],
    pub env_overlay: EnvOverlay,
}

impl<'a> Target<'a> {
    pub fn new(env: &'a ExecutionEnv, binary: &'a str, cwd: &'a str) -> Self {
        Self {
            env,
            binary,
            cwd,
            mcp_servers: &[],
            env_overlay: EnvOverlay::default(),
        }
    }

    pub fn with_mcp_servers(mut self, mcp_servers: &'a [McpServerInjection]) -> Self {
        self.mcp_servers = mcp_servers;
        self
    }

    pub fn with_env_overlay(mut self, env_overlay: EnvOverlay) -> Self {
        self.env_overlay = env_overlay;
        self
    }

    pub async fn home(&self) -> Result<String> {
        self.env.home_directory().await
    }
}

pub struct Connection {
    pub client: Arc<dyn AgentClient>,
    pub events: mpsc::UnboundedReceiver<AgentEvent>,
}

#[async_trait]
pub trait AgentProvider: Send + Sync {
    fn kind(&self) -> AgentKind;
    /// Default CLI binary name resolved from `PATH` when no explicit override is configured.
    fn default_binary(&self) -> &'static str {
        self.kind().id()
    }
    fn protocol(&self) -> &'static str;
    fn options(&self) -> SessionConfigState;
    fn commands(&self) -> &'static [AgentCommand] {
        &[]
    }
    fn full_access_mode(&self) -> Option<&'static str> {
        None
    }
    /// Whether this agent natively supports steering an active turn by sending
    /// another prompt RPC without cancelling the in-flight turn (e.g. `agy acp`).
    fn supports_live_steer(&self) -> bool {
        false
    }
    async fn probe(&self, target: Target<'_>, report: &mut AgentReport) -> Result<()>;
    /// Lightweight quota-only fetch used by the unified periodic poller and manual refresh
    /// buttons so refreshing quota does not re-probe MCP servers, skills, or CLI health.
    async fn fetch_quota(&self, _target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
        Ok(None)
    }
    async fn list_sessions(&self, target: Target<'_>) -> Result<Vec<NativeSessionSummary>>;
    /// Permanently deletes a native session on the underlying CLI harness to reclaim disk space.
    /// Implementations should treat an already-missing session as `Ok(())` (idempotent).
    async fn delete_session(&self, _target: Target<'_>, _session_id: &str) -> Result<()> {
        Ok(())
    }
    async fn connect(&self, target: Target<'_>) -> Result<Connection>;
}

#[async_trait]
pub trait AgentClient: Send + Sync {
    /// Queue replay events and SessionInitialized before returning the initial configuration.
    async fn start(&self, cwd: &str, native_id: Option<&str>) -> Result<SessionConfigState>;
    async fn configure(&self, session_id: &str, key: ConfigKey, value: &str) -> Result<()>;
    async fn prompt(&self, session_id: &str, input: PromptInput) -> Result<()>;
    async fn set_archived(&self, _session_id: &str, _archived: bool) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持原生归档")
    }
    async fn fork(&self, _session_id: &str, _cwd: &str) -> Result<NativeSessionSummary> {
        anyhow::bail!("当前 Agent 不支持会话分支")
    }
    async fn compact(&self, _session_id: &str) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持上下文压缩")
    }
    fn change_fast_mode(&self, _change: FastModeChange) -> Result<bool> {
        anyhow::bail!("当前 Agent 不支持快速模式")
    }
    async fn feedback(&self, _session_id: &str, _reason: &str) -> Result<()> {
        anyhow::bail!("当前 Agent 不支持反馈")
    }
    fn cancel(&self, session_id: &str) -> Result<()>;
    fn respond_permission(&self, id: RpcId, option: &str) -> Result<()>;
    async fn shutdown(&self);
}

pub fn choices(options: &[(&str, &str, &str)]) -> Vec<SelectOption> {
    options
        .iter()
        .map(|&(value, name, description)| SelectOption {
            value: value.into(),
            name: name.into(),
            description: Some(description.into()),
        })
        .collect()
}

pub fn effort_options() -> Vec<SelectOption> {
    choices(&[
        ("none", "关闭", "不使用额外推理"),
        ("low", "低", "快速响应，轻量推理"),
        ("medium", "中", "均衡速度与分析深度"),
        ("high", "高", "深度推理，适合复杂编码"),
        ("xhigh", "极高", "适合疑难架构"),
        ("max", "最大", "使用模型的最高推理强度"),
    ])
}
