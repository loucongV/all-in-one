//! Zero-plaintext credential broker MCP tools (`aio_ssh_exec`, `aio_db_query`,
//! `aio_exec_with_secrets`).
//!
//! Security model:
//! - Plaintext SSH passwords, DB passwords, and Vault secrets NEVER enter LLM prompts or
//!   chat histories. `@` mentions only pass non-sensitive metadata + opaque resource IDs.
//! - Regular coding/wiki sessions (`McpTokenScope::Session`) can ONLY invoke broker tools on
//!   credentials explicitly `@`-authorized by the user on actual prompt dispatch.
//! - `BotOrchestrator` sessions can invoke broker tools on non-production credentials or on
//!   production credentials explicitly `@`-authorized in the active Bot session.
//! - `aio_exec_with_secrets` injects resolved secrets strictly via child process memory
//!   environment variables (`EnvOverlay`), caps stdout/stderr via streaming bounded drain
//!   (no OOM, no premature SIGPIPE), rejects loader/proxy/runtime hijack variables, and
//!   scrubs all secret variants BEFORE truncating output.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use aio_agent::validate_safe_env_var_name;
use aio_db::ide_core::CancellationToken;
use aio_db::ide_db::{ConsoleId, DataSource, DbDriver, QueryResult};
use aio_db::{
    DbKernel, DbSecretStore, RedisSource, SqlWorkbenchStoreState, extract_redis_url_passwords,
    is_strictly_read_only_sql,
};
use aio_platform::ssh::Host;
use aio_platform::ssh::exec::{DEFAULT_REMOTE_STDERR_BYTES, DEFAULT_REMOTE_STDOUT_BYTES};
use aio_platform::{EnvOverlay, ExecutionEnv, Zeroizing};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use uuid::Uuid;

use super::policy::{
    is_host_prod, is_redis_source_prod, is_sql_source_prod, is_vault_entry_prod, optional_str_arg,
    required_str,
};
use super::{
    AuthorizedCredentialRef, CredentialBindingRef, CredentialGrantOwner, McpTokenRegistry,
    McpTokenScope, TOOL_DB_QUERY, TOOL_EXEC_WITH_SECRETS, TOOL_SSH_EXEC,
};
use crate::service::WorkbenchService;
use crate::vault::{VaultEntryKind, VaultSecretPayload};

const DEFAULT_EXEC_TIMEOUT_SECS: u64 = 60;
const MAX_EXEC_TIMEOUT_SECS: u64 = 300;
const DEFAULT_DB_LIMIT: usize = 100;
const MAX_DB_LIMIT: usize = 500;
const MAX_SQL_STATEMENTS: usize = 10;
const MAX_DB_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_LOCAL_STDOUT_BYTES: usize = 256 * 1024;
const MAX_LOCAL_STDERR_BYTES: usize = 64 * 1024;
/// Extra bytes captured beyond the display cap so secrets straddling the cut boundary are
/// fully matched and redacted before the final display truncation runs.
const SCRUB_OVERLAP_MARGIN: usize = 4096;
const MAX_ENV_BINDINGS: usize = 32;

/// RFC 3986 unreserved-safe percent-encoding set (leaves `A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `~`
/// unencoded, matching Python `urllib.parse.quote`, JS `encodeURIComponent`, and `aio-db`).
const RFC3986_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'!')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'\'')
    .add(b'(')
    .add(b')')
    .add(b'*')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}')
    .add(0x7F);

pub(super) fn broker_tool_definitions() -> Vec<Value> {
    let shell_note = if cfg!(windows) {
        "（Windows 本机项目通过 PowerShell 执行，请使用 $env:VAR 读取注入变量；WSL 项目通过 POSIX sh 执行，请使用 \"$VAR\" 读取）"
    } else {
        "（通过 POSIX sh 执行，脚本内直接读取 env_bindings 中声明的环境变量，例如 \"$VAR\" 或 os.environ[\"VAR\"]）"
    };
    vec![
        json!({
            "name": TOOL_SSH_EXEC,
            "description": "使用 AIO 本地托管的 SSH 凭据在已授权主机上执行远程 Shell 命令（支持多行脚本），密码/私钥口令全程不出本机且输出自动脱敏。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "host_id": {
                        "type": "string",
                        "description": "目标 SSH 主机 UUID（来自 @主机 上下文中的 host_id）"
                    },
                    "command": {
                        "type": "string",
                        "description": "要在远端执行的 Shell 命令或脚本（通过 sh -s 管道执行）"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "default": 60,
                        "minimum": 1,
                        "maximum": 300,
                        "description": "可选，执行超时秒数（默认 60，最大 300）"
                    }
                },
                "required": ["host_id", "command"]
            }
        }),
        json!({
            "name": TOOL_DB_QUERY,
            "description": "使用 AIO 本地托管的数据库与跳板机凭据执行 SQL 查询或 Redis 命令，自动遵守数据源只读保护并脱敏返回结果，密码全程不出本机。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "db_id": {
                        "type": "string",
                        "description": "目标数据库连接 ID（来自 @数据库 上下文中的 db_id）"
                    },
                    "query": {
                        "type": "string",
                        "description": "要执行的 SQL 语句或 Redis 命令（例如 SELECT ... 或 GET key）"
                    },
                    "database": {
                        "type": "string",
                        "description": "可选，覆盖默认数据库名（SQL）或逻辑库序号 0..15（Redis）"
                    },
                    "limit": {
                        "type": "integer",
                        "default": 100,
                        "minimum": 1,
                        "maximum": 500,
                        "description": "可选，最大返回行数（仅 SQL，默认 100，最大 500）"
                    }
                },
                "required": ["db_id", "query"]
            }
        }),
        json!({
            "name": TOOL_EXEC_WITH_SECRETS,
            "description": format!(
                "在当前会话工作目录中执行本地命令或脚本（Python/Shell/Node/Go/CLI 等），并由 AIO 在子进程启动时将已授权凭据通过内存环境变量注入（不写 .env、不进命令行参数、输出自动脱敏）。{shell_note}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "要执行的本地命令（脚本内直接读取 env_bindings 中声明的环境变量）"
                    },
                    "env_bindings": {
                        "type": "object",
                        "description": "环境变量名到凭据引用的映射，例如 {\"DB_PASS\": \"db:<db_id>\", \"API_KEY\": \"vault:<vault_id>\", \"SK\": \"vault:<vault_id>:SK\", \"SSH_PASS\": \"host:<host_id>\"}",
                        "additionalProperties": { "type": "string" }
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "default": 60,
                        "minimum": 1,
                        "maximum": 300,
                        "description": "可选，执行超时秒数（默认 60，最大 300）"
                    }
                },
                "required": ["command", "env_bindings"]
            }
        }),
    ]
}

pub(super) fn is_broker_tool(name: &str) -> bool {
    matches!(name, TOOL_SSH_EXEC | TOOL_DB_QUERY | TOOL_EXEC_WITH_SECRETS)
}

pub(super) async fn execute_broker_tool(
    service: &Arc<WorkbenchService>,
    registry: &Arc<McpTokenRegistry>,
    scope: &McpTokenScope,
    tool_name: &str,
    args: &Value,
) -> Result<String> {
    match tool_name {
        TOOL_SSH_EXEC => execute_ssh_exec(service, registry, scope, args).await,
        TOOL_DB_QUERY => execute_db_query(service, registry, scope, args).await,
        TOOL_EXEC_WITH_SECRETS => execute_with_secrets(service, registry, scope, args).await,
        other => bail!("未知的凭据托管 MCP 工具：{other}"),
    }
}

/// Replaces every occurrence of any secret (raw, RFC 3986 & full percent-encoded, form `+`,
/// lowercase hex percent, JSON-escaped, Base64 `STANDARD` / `STANDARD_NO_PAD` /
/// `URL_SAFE_NO_PAD` / `STANDARD(raw + "\n")`, and multiline secret lines) with `[REDACTED]`.
pub(crate) fn scrub_secrets(text: &str, secrets: &[Zeroizing<String>]) -> String {
    if text.is_empty() || secrets.is_empty() {
        return text.to_owned();
    }
    let mut seen: HashSet<String> = HashSet::new();
    for secret in secrets {
        collect_secret_needles(secret.as_str(), &mut seen);
    }
    if seen.is_empty() {
        return text.to_owned();
    }
    let mut needles: Vec<String> = seen.into_iter().collect();
    // Replace longer representations before shorter substrings.
    needles.sort_by_key(|a| std::cmp::Reverse(a.len()));
    let mut out = text.to_owned();
    for needle in &needles {
        if out.contains(needle.as_str()) {
            out = out.replace(needle.as_str(), "[REDACTED]");
        }
    }
    out
}

fn collect_secret_needles(raw: &str, seen: &mut HashSet<String>) {
    if raw.len() < 3 {
        return;
    }
    seen.insert(raw.to_owned());
    if raw.len() >= 4 {
        for encoded in [
            utf8_percent_encode(raw, RFC3986_ENCODE_SET).to_string(),
            utf8_percent_encode(raw, NON_ALPHANUMERIC).to_string(),
        ] {
            if encoded != raw {
                if encoded.contains("%20") {
                    seen.insert(encoded.replace("%20", "+"));
                }
                let lower_pct = lowercase_percent_escapes(&encoded);
                if lower_pct != encoded {
                    seen.insert(lower_pct);
                }
                seen.insert(encoded);
            }
        }
        if let Ok(json_lit) = serde_json::to_string(raw)
            && json_lit.len() >= 2
        {
            let inner = &json_lit[1..json_lit.len() - 1];
            if inner != raw && inner.len() >= 4 {
                seen.insert(inner.to_owned());
            }
        }
        seen.insert(base64::engine::general_purpose::STANDARD.encode(raw.as_bytes()));
        seen.insert(base64::engine::general_purpose::STANDARD_NO_PAD.encode(raw.as_bytes()));
        seen.insert(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw.as_bytes()));
        let mut with_nl = String::with_capacity(raw.len() + 1);
        with_nl.push_str(raw);
        with_nl.push('\n');
        seen.insert(base64::engine::general_purpose::STANDARD.encode(with_nl.as_bytes()));
    }
    if raw.contains('\n') {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.len() >= 6
                && !trimmed.starts_with("-----BEGIN ")
                && !trimmed.starts_with("-----END ")
            {
                seen.insert(trimmed.to_owned());
            }
        }
    }
}

fn lowercase_percent_escapes(encoded: &str) -> String {
    let bytes = encoded.as_bytes();
    let mut out = String::with_capacity(encoded.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            out.push('%');
            out.push((bytes[i + 1] as char).to_ascii_lowercase());
            out.push((bytes[i + 2] as char).to_ascii_lowercase());
            i += 3;
            continue;
        }
        let ch = encoded[i..].chars().next().unwrap_or_default();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Scrubs all secrets FIRST, then truncates to `max_bytes` on a UTF-8 boundary so a secret
/// straddling the cut boundary is completely redacted rather than leaking a prefix.
fn scrub_and_truncate(
    raw: &str,
    secrets: &[Zeroizing<String>],
    max_bytes: usize,
    already_truncated: bool,
) -> (String, bool) {
    let scrubbed = scrub_secrets(raw, secrets);
    if scrubbed.len() <= max_bytes {
        return (scrubbed, already_truncated);
    }
    let mut end = max_bytes;
    while end > 0 && !scrubbed.is_char_boundary(end) {
        end -= 1;
    }
    (scrubbed[..end].to_owned(), true)
}

fn format_command_output(
    header: String,
    stdout: &str,
    stdout_truncated: bool,
    stderr: &str,
    stderr_truncated: bool,
) -> String {
    let mut sections = vec![header];
    if !stdout.is_empty() {
        let trunc = if stdout_truncated { "（已截断）" } else { "" };
        sections.push(format!("### stdout{trunc}\n```\n{stdout}\n```"));
    }
    if !stderr.is_empty() {
        let trunc = if stderr_truncated { "（已截断）" } else { "" };
        sections.push(format!("### stderr{trunc}\n```\n{stderr}\n```"));
    }
    if stdout.is_empty() && stderr.is_empty() {
        sections.push("（无输出）".to_owned());
    }
    sections.join("\n\n")
}

fn ensure_credential_authorized(
    registry: &McpTokenRegistry,
    scope: &McpTokenScope,
    cred: &AuthorizedCredentialRef,
    is_prod: bool,
    display_name: &str,
) -> Result<()> {
    match scope {
        McpTokenScope::Session { session_id, .. } => {
            if registry.is_credential_granted(
                &CredentialGrantOwner::Session(session_id.clone()),
                cred,
            ) {
                Ok(())
            } else {
                bail!(
                    "未授权访问凭据「{display_name}」：请先让用户在当前会话输入框中通过 @ 引用挂载该资源后再执行。"
                )
            }
        }
        McpTokenScope::BotOrchestrator => {
            if !is_prod
                || registry.is_credential_granted(&CredentialGrantOwner::BotWorkspace, cred)
            {
                Ok(())
            } else {
                bail!(
                    "安全策略拦截：「{display_name}」属于生产或未标注环境，请先在桌面端 Bot 输入框中通过 @ 手动挂载确认授权。"
                )
            }
        }
    }
}

fn parse_timeout_secs(args: &Value) -> Result<u64> {
    match args.get("timeout_secs") {
        None | Some(Value::Null) => Ok(DEFAULT_EXEC_TIMEOUT_SECS),
        Some(v) => {
            let secs = v.as_u64().context("参数 timeout_secs 必须为正整数")?;
            Ok(secs.clamp(1, MAX_EXEC_TIMEOUT_SECS))
        }
    }
}

// =============================================================================
// 1. aio_ssh_exec
// =============================================================================

async fn execute_ssh_exec(
    service: &Arc<WorkbenchService>,
    registry: &Arc<McpTokenRegistry>,
    scope: &McpTokenScope,
    args: &Value,
) -> Result<String> {
    let host_id_raw = required_str(args, "host_id")?.to_owned();
    let command = required_str(args, "command")?.to_owned();
    let timeout_secs = parse_timeout_secs(args)?;
    let host_uuid =
        Uuid::parse_str(&host_id_raw).with_context(|| format!("无效的 host_id：{host_id_raw}"))?;

    let svc = Arc::clone(service);
    let reg = Arc::clone(registry);
    let scope_cloned = scope.clone();
    let (host, secrets_to_scrub) = tokio::task::spawn_blocking(move || {
        let hosts = svc.load_hosts().context("读取 SSH 主机列表失败")?;
        let host = hosts
            .into_iter()
            .find(|h| h.id == host_uuid)
            .with_context(|| format!("找不到 SSH 主机：{host_id_raw}"))?;
        ensure_credential_authorized(
            &reg,
            &scope_cloned,
            &AuthorizedCredentialRef::Host(host.id),
            is_host_prod(&host),
            &host.name,
        )?;
        let mut secrets = Vec::new();
        if let Some(sec) = aio_platform::ssh::read_secret(&host)
            .with_context(|| format!("读取 SSH 主机「{}」保存的凭据失败", host.name))?
            && !sec.as_str().is_empty()
        {
            secrets.push(sec);
        }
        Ok::<_, anyhow::Error>((host, secrets))
    })
    .await
    .context("准备 SSH 执行环境任务失败")??;

    let output = host
        .exec_remote_with_limits(
            &command,
            Duration::from_secs(timeout_secs),
            10,
            DEFAULT_REMOTE_STDOUT_BYTES + SCRUB_OVERLAP_MARGIN,
            DEFAULT_REMOTE_STDERR_BYTES + SCRUB_OVERLAP_MARGIN,
            true,
        )
        .await
        .map_err(|err| {
            anyhow::anyhow!("{}", scrub_secrets(&format!("{err:#}"), &secrets_to_scrub))
        })?;

    let (stdout, stdout_truncated) = scrub_and_truncate(
        &output.stdout,
        &secrets_to_scrub,
        DEFAULT_REMOTE_STDOUT_BYTES,
        output.stdout_truncated,
    );
    let (stderr, stderr_truncated) = scrub_and_truncate(
        &output.stderr,
        &secrets_to_scrub,
        DEFAULT_REMOTE_STDERR_BYTES,
        output.stderr_truncated,
    );

    let header = format!(
        "SSH 执行完成：{} ({}) | exit_code={}",
        host.name,
        host.endpoint(),
        output
            .exit_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unknown".to_owned())
    );
    Ok(format_command_output(
        header,
        &stdout,
        stdout_truncated,
        &stderr,
        stderr_truncated,
    ))
}

// =============================================================================
// 2. aio_db_query
// =============================================================================

enum PreparedDbTarget {
    Sql {
        source: Box<DataSource>,
        db_password: Option<Zeroizing<String>>,
        has_aio_ssh_link: bool,
        linked_ssh_secret: Option<Zeroizing<String>>,
        secrets_to_scrub: Vec<Zeroizing<String>>,
    },
    Redis {
        source: RedisSource,
        password: Option<Zeroizing<String>>,
        secrets_to_scrub: Vec<Zeroizing<String>>,
    },
}

async fn execute_db_query(
    service: &Arc<WorkbenchService>,
    registry: &Arc<McpTokenRegistry>,
    scope: &McpTokenScope,
    args: &Value,
) -> Result<String> {
    let db_id = required_str(args, "db_id")?.to_owned();
    let query = required_str(args, "query")?.to_owned();
    let database_override = optional_str_arg(args, "database")?
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    if let Some(ref db_ov) = database_override {
        ensure!(
            !db_ov.contains(':') && !db_ov.chars().any(char::is_control),
            "无效的 database 参数：{db_ov}"
        );
    }
    let limit = match args.get("limit") {
        None | Some(Value::Null) => DEFAULT_DB_LIMIT,
        Some(v) => v
            .as_u64()
            .context("参数 limit 必须为正整数")?
            .clamp(1, MAX_DB_LIMIT as u64) as usize,
    };

    let kernel = service.db_kernel();
    let svc = Arc::clone(service);
    let reg = Arc::clone(registry);
    let scope_cloned = scope.clone();
    let kernel_for_load = Arc::clone(&kernel);
    let db_id_for_load = db_id.clone();

    let prepared = tokio::task::spawn_blocking(move || {
        prepare_db_target(&svc, &kernel_for_load, &reg, &scope_cloned, &db_id_for_load)
    })
    .await
    .context("加载数据库连接信息任务失败")??;

    match prepared {
        PreparedDbTarget::Sql {
            source,
            db_password,
            has_aio_ssh_link,
            linked_ssh_secret,
            secrets_to_scrub,
        } => {
            execute_sql_query(
                &kernel,
                &source,
                db_password,
                has_aio_ssh_link,
                linked_ssh_secret,
                &secrets_to_scrub,
                &query,
                database_override.as_deref(),
                limit,
            )
            .await
        }
        PreparedDbTarget::Redis {
            source,
            password,
            secrets_to_scrub,
        } => {
            execute_redis_query(
                &kernel,
                &source,
                password.as_deref().map(String::as_str),
                &secrets_to_scrub,
                &query,
                database_override.as_deref(),
            )
            .await
        }
    }
}

fn prepare_db_target(
    service: &WorkbenchService,
    kernel: &DbKernel,
    registry: &McpTokenRegistry,
    scope: &McpTokenScope,
    db_id: &str,
) -> Result<PreparedDbTarget> {
    let db_store = SqlWorkbenchStoreState::load(service.database());
    let fresh_secrets = DbSecretStore::new(kernel.data_dir());
    let sql_sources = kernel
        .manager()
        .sources()
        .map_err(|e| anyhow::anyhow!("读取 SQL 数据源配置失败：{}", e.message))?;

    if let Some(source) = sql_sources.into_iter().find(|s| s.id == db_id) {
        let tags = db_store
            .tags_by_source
            .get(&source.id)
            .cloned()
            .unwrap_or_default();
        ensure_credential_authorized(
            registry,
            scope,
            &AuthorizedCredentialRef::Database(source.id.clone()),
            is_sql_source_prod(&source, &tags),
            &source.name,
        )?;

        let mut secrets_to_scrub = Vec::new();
        let db_password = fresh_secrets
            .load(&source.id)
            .with_context(|| format!("读取数据库「{}」密码失败", source.name))?
            .filter(|z| !z.as_str().is_empty());
        if let Some(pw) = &db_password {
            secrets_to_scrub.push(Zeroizing::new(pw.as_str().to_owned()));
        }
        if let Some(url_pw) = source.url_password().filter(|p| !p.is_empty()) {
            secrets_to_scrub.push(Zeroizing::new(url_pw));
        }
        for url_pw in extract_redis_url_passwords(&source.url) {
            secrets_to_scrub.push(Zeroizing::new(url_pw));
        }

        let linked_host_id = db_store.ssh_host_links.get(&source.id).copied();
        let linked_ssh_secret = if let Some(hid) = linked_host_id {
            let hosts = service.load_hosts().context("读取关联 SSH 跳板机列表失败")?;
            if let Some(host) = hosts.into_iter().find(|h| h.id == hid) {
                aio_platform::ssh::read_secret(&host)
                    .with_context(|| format!("读取关联 SSH 跳板机「{}」凭据失败", host.name))?
                    .filter(|z| !z.as_str().is_empty())
            } else {
                None
            }
        } else {
            None
        };
        if let Some(sec) = &linked_ssh_secret {
            secrets_to_scrub.push(Zeroizing::new(sec.as_str().to_owned()));
        }

        return Ok(PreparedDbTarget::Sql {
            source: Box::new(source),
            db_password,
            has_aio_ssh_link: linked_host_id.is_some(),
            linked_ssh_secret,
            secrets_to_scrub,
        });
    }

    if let Some(source) = db_store.redis_sources.into_iter().find(|r| r.id == db_id) {
        ensure_credential_authorized(
            registry,
            scope,
            &AuthorizedCredentialRef::Database(source.id.clone()),
            is_redis_source_prod(&source),
            &source.name,
        )?;
        let password = fresh_secrets
            .load(&source.id)
            .with_context(|| format!("读取 Redis「{}」密码失败", source.name))?
            .filter(|z| !z.as_str().is_empty());
        let mut secrets_to_scrub = Vec::new();
        if let Some(pw) = &password {
            secrets_to_scrub.push(Zeroizing::new(pw.as_str().to_owned()));
        }
        for url_pw in extract_redis_url_passwords(&source.url) {
            secrets_to_scrub.push(Zeroizing::new(url_pw));
        }
        return Ok(PreparedDbTarget::Redis {
            source,
            password,
            secrets_to_scrub,
        });
    }

    bail!("找不到数据库连接：{db_id}")
}

#[allow(clippy::too_many_arguments)]
async fn execute_sql_query(
    kernel: &DbKernel,
    source: &DataSource,
    db_password: Option<Zeroizing<String>>,
    has_aio_ssh_link: bool,
    linked_ssh_secret: Option<Zeroizing<String>>,
    secrets_to_scrub: &[Zeroizing<String>],
    query: &str,
    database_override: Option<&str>,
    limit: usize,
) -> Result<String> {
    let statements = DbKernel::split_statements(query, source.driver);
    ensure!(!statements.is_empty(), "未解析到可执行的 SQL 语句");
    ensure!(
        statements.len() <= MAX_SQL_STATEMENTS,
        "单次调用最多执行 {MAX_SQL_STATEMENTS} 条 SQL 语句（当前 {} 条）",
        statements.len()
    );
    if source.read_only {
        ensure!(
            statements.len() == 1,
            "数据源「{}」已开启只读保护，单次仅允许执行 1 条只读查询（当前 {} 条）",
            source.name,
            statements.len()
        );
        if let Err(reason) = is_strictly_read_only_sql(&statements[0].text) {
            bail!("数据源「{}」已开启只读保护，拒绝执行：{reason}", source.name);
        }
    }

    // Sync in-memory credentials (explicitly clearing stale session password when deleted).
    kernel
        .manager()
        .set_password(
            &source.id,
            db_password.map(|z| z.as_str().to_owned()),
            false,
        )
        .await
        .map_err(|err| {
            anyhow::anyhow!(
                "加载数据库密码失败：{}",
                scrub_secrets(&err.message, secrets_to_scrub)
            )
        })?;
    if has_aio_ssh_link {
        kernel
            .manager()
            .set_ssh_secret(
                &source.id,
                linked_ssh_secret.map(|z| z.as_str().to_owned()),
                false,
            )
            .await
            .map_err(|err| {
                anyhow::anyhow!(
                    "加载关联 SSH 跳板机凭据失败：{}",
                    scrub_secrets(&err.message, secrets_to_scrub)
                )
            })?;
    }

    let target_id = DbKernel::target_id(&source.id, database_override);
    let driver_supports_ro = matches!(
        source.driver,
        DbDriver::Sqlite | DbDriver::Postgres | DbDriver::Mysql | DbDriver::Oracle
    );

    // Isolate writable multi-statement scripts onto a dedicated script console and release it
    // afterwards so session state (`USE`/`SET`/temp tables) never pollutes shared pools.
    let script_run_id = (!source.read_only && statements.len() > 1)
        .then(|| Uuid::new_v4().simple().to_string());
    let script_console = script_run_id
        .as_deref()
        .map(|rid| ConsoleId::script("aio_mcp", rid));

    let exec_result = async {
        let mut rendered = Vec::with_capacity(statements.len());
        for (idx, stmt) in statements.iter().enumerate() {
            let cancel = CancellationToken::new();
            let cancel_on_timeout = cancel.clone();
            let fut = async {
                if source.read_only && driver_supports_ro {
                    kernel
                        .manager()
                        .execute_read_only_query(&target_id, &stmt.text, limit, &cancel)
                        .await
                } else {
                    kernel
                        .manager()
                        .execute_in_console(
                            &target_id,
                            &stmt.text,
                            0,
                            limit,
                            &cancel,
                            None,
                            script_console,
                        )
                        .await
                }
            };
            let res = match tokio::time::timeout(
                Duration::from_secs(DEFAULT_EXEC_TIMEOUT_SECS),
                fut,
            )
            .await
            {
                Ok(Ok(r)) => r,
                Ok(Err(err)) => {
                    let msg = scrub_secrets(&err.message, secrets_to_scrub);
                    bail!("SQL #{} 执行失败：{msg}", idx + 1);
                }
                Err(_) => {
                    cancel_on_timeout.cancel();
                    bail!("SQL #{} 执行超时（{DEFAULT_EXEC_TIMEOUT_SECS}s）", idx + 1);
                }
            };
            rendered.push(render_sql_statement_result(
                idx,
                statements.len(),
                &res,
                limit,
                secrets_to_scrub,
            ));
        }
        Ok(rendered.join("\n\n"))
    }
    .await;

    if let Some(console) = script_console {
        let _ = kernel
            .manager()
            .release_target_console(console, Some(&target_id))
            .await;
    }

    exec_result
}

fn render_sql_statement_result(
    idx: usize,
    total_statements: usize,
    result: &QueryResult,
    limit: usize,
    secrets_to_scrub: &[Zeroizing<String>],
) -> String {
    let header = if total_statements > 1 {
        format!("### 语句 #{}\n", idx + 1)
    } else {
        String::new()
    };
    if result.columns.is_empty() {
        let affected = result
            .affected
            .map(|n| format!("影响 {n} 行"))
            .unwrap_or_else(|| "执行成功".to_owned());
        return format!("{header}{affected}（{:.1} ms）", result.elapsed_ms);
    }
    let md = aio_db::export::to_markdown(result);
    // Scrub BEFORE truncating so secrets straddling the 64 KiB boundary cannot leak a prefix.
    let (md_scrubbed, clipped) =
        scrub_and_truncate(&md, secrets_to_scrub, MAX_DB_OUTPUT_BYTES, false);
    let more_note = if result.has_more {
        format!("（仅展示前 {limit} 行，结果未完）")
    } else {
        String::new()
    };
    let clip_note = if clipped {
        "\n\n（输出已按 64 KiB 上限截断）"
    } else {
        ""
    };
    format!(
        "{header}返回 {} 行{more_note}（{:.1} ms）：\n\n{md_scrubbed}{clip_note}",
        result.rows.len(),
        result.elapsed_ms
    )
}

async fn execute_redis_query(
    kernel: &DbKernel,
    source: &RedisSource,
    password: Option<&str>,
    secrets_to_scrub: &[Zeroizing<String>],
    query: &str,
    database_override: Option<&str>,
) -> Result<String> {
    let db_override = match database_override {
        Some(raw) => {
            let parsed = raw
                .parse::<u8>()
                .with_context(|| format!("无效的 Redis DB 序号：{raw}（应为 0..=15）"))?;
            ensure!(parsed <= 15, "无效的 Redis DB 序号：{parsed}（应为 0..=15）");
            Some(parsed)
        }
        None => None,
    };
    let out = tokio::time::timeout(
        Duration::from_secs(30),
        kernel
            .redis()
            .exec_command(source, password, db_override, query),
    )
    .await
    .context("Redis 命令执行超时（30s）")?
    .map_err(|err| anyhow::anyhow!("{}", scrub_secrets(&format!("{err:#}"), secrets_to_scrub)))?;

    let (body_scrubbed, clipped) =
        scrub_and_truncate(&out.output, secrets_to_scrub, MAX_DB_OUTPUT_BYTES, false);
    let clip_note = if clipped { "\n（输出已截断）" } else { "" };
    Ok(format!(
        "Redis「{}」命令执行完成（{:.1} ms）：\n```\n{body_scrubbed}\n```{clip_note}",
        source.name, out.elapsed_ms
    ))
}

// =============================================================================
// 3. aio_exec_with_secrets
// =============================================================================

/// Per-call cached resolver eliminating N+1 SQLite / disk / keyring lookups across multiple
/// `env_bindings` entries inside a single `aio_exec_with_secrets` invocation.
struct BindingResolver<'a> {
    service: &'a WorkbenchService,
    kernel: &'a DbKernel,
    registry: &'a McpTokenRegistry,
    scope: &'a McpTokenScope,
    hosts: Option<Vec<Host>>,
    db_store: Option<SqlWorkbenchStoreState>,
    sql_sources: Option<Vec<DataSource>>,
    db_secrets: Option<DbSecretStore>,
    host_secret_cache: HashMap<Uuid, Zeroizing<String>>,
    db_secret_cache: HashMap<String, Zeroizing<String>>,
    vault_cache: HashMap<String, VaultSecretPayload>,
}

impl<'a> BindingResolver<'a> {
    fn new(
        service: &'a WorkbenchService,
        kernel: &'a DbKernel,
        registry: &'a McpTokenRegistry,
        scope: &'a McpTokenScope,
    ) -> Self {
        Self {
            service,
            kernel,
            registry,
            scope,
            hosts: None,
            db_store: None,
            sql_sources: None,
            db_secrets: None,
            host_secret_cache: HashMap::new(),
            db_secret_cache: HashMap::new(),
            vault_cache: HashMap::new(),
        }
    }

    fn resolve(&mut self, binding: &CredentialBindingRef) -> Result<Zeroizing<String>> {
        match binding {
            CredentialBindingRef::Host(uuid) => self.resolve_host(*uuid),
            CredentialBindingRef::Database(db_id) => self.resolve_database(db_id),
            CredentialBindingRef::VaultPrimary(id) => self.resolve_vault(id, None),
            CredentialBindingRef::VaultField { id, field } => self.resolve_vault(id, Some(field)),
        }
    }

    fn resolve_host(&mut self, uuid: Uuid) -> Result<Zeroizing<String>> {
        if let Some(cached) = self.host_secret_cache.get(&uuid) {
            return Ok(Zeroizing::new(cached.as_str().to_owned()));
        }
        if self.hosts.is_none() {
            self.hosts = Some(self.service.load_hosts().context("读取 SSH 主机列表失败")?);
        }
        let host = self
            .hosts
            .as_ref()
            .unwrap()
            .iter()
            .find(|h| h.id == uuid)
            .cloned()
            .with_context(|| format!("找不到 SSH 主机：{uuid}"))?;
        ensure_credential_authorized(
            self.registry,
            self.scope,
            &AuthorizedCredentialRef::Host(host.id),
            is_host_prod(&host),
            &host.name,
        )?;
        let secret = aio_platform::ssh::read_secret(&host)
            .with_context(|| format!("读取 SSH 主机「{}」凭据失败", host.name))?
            .filter(|z| !z.as_str().is_empty())
            .with_context(|| format!("SSH 主机「{}」未保存可用密码或私钥口令", host.name))?;
        self.host_secret_cache
            .insert(uuid, Zeroizing::new(secret.as_str().to_owned()));
        Ok(secret)
    }

    fn resolve_database(&mut self, db_id: &str) -> Result<Zeroizing<String>> {
        if let Some(cached) = self.db_secret_cache.get(db_id) {
            return Ok(Zeroizing::new(cached.as_str().to_owned()));
        }
        if self.db_store.is_none() {
            self.db_store = Some(SqlWorkbenchStoreState::load(self.service.database()));
        }
        if self.sql_sources.is_none() {
            self.sql_sources = Some(
                self.kernel
                    .manager()
                    .sources()
                    .map_err(|e| anyhow::anyhow!("读取 SQL 数据源配置失败：{}", e.message))?,
            );
        }
        if self.db_secrets.is_none() {
            self.db_secrets = Some(DbSecretStore::new(self.kernel.data_dir()));
        }
        let db_store = self.db_store.as_ref().unwrap();
        let sql_sources = self.sql_sources.as_ref().unwrap();

        let (name, is_prod, url_fallback_pw) =
            if let Some(src) = sql_sources.iter().find(|s| s.id == db_id) {
                let tags = db_store
                    .tags_by_source
                    .get(&src.id)
                    .cloned()
                    .unwrap_or_default();
                let url_pw = src
                    .url_password()
                    .filter(|p| !p.is_empty())
                    .or_else(|| extract_redis_url_passwords(&src.url).into_iter().next());
                (src.name.clone(), is_sql_source_prod(src, &tags), url_pw)
            } else if let Some(r) = db_store.redis_sources.iter().find(|r| r.id == db_id) {
                let url_pw = extract_redis_url_passwords(&r.url).into_iter().next();
                (r.name.clone(), is_redis_source_prod(r), url_pw)
            } else {
                bail!("找不到数据库连接：{db_id}");
            };

        ensure_credential_authorized(
            self.registry,
            self.scope,
            &AuthorizedCredentialRef::Database(db_id.to_owned()),
            is_prod,
            &name,
        )?;
        let stored = self
            .db_secrets
            .as_ref()
            .unwrap()
            .load(db_id)
            .with_context(|| format!("读取数据库「{name}」密码失败"))?
            .filter(|z| !z.as_str().is_empty());
        let secret = stored
            .or_else(|| url_fallback_pw.map(Zeroizing::new))
            .with_context(|| format!("数据库「{name}」未保存密码"))?;
        self.db_secret_cache
            .insert(db_id.to_owned(), Zeroizing::new(secret.as_str().to_owned()));
        Ok(secret)
    }

    fn resolve_vault(
        &mut self,
        vault_id: &str,
        field_label: Option<&str>,
    ) -> Result<Zeroizing<String>> {
        let entry = self
            .service
            .get_vault_entry(vault_id)
            .with_context(|| format!("找不到密钥库条目：{vault_id}"))?;
        ensure!(
            entry.kind == VaultEntryKind::Secret,
            "条目「{}」不是加密凭据类型，无需通过密文注入",
            entry.title
        );
        ensure_credential_authorized(
            self.registry,
            self.scope,
            &AuthorizedCredentialRef::Vault(entry.id.clone()),
            is_vault_entry_prod(&entry),
            &entry.title,
        )?;
        if !self.vault_cache.contains_key(&entry.id) {
            let payload = self
                .service
                .load_vault_secret(&entry.id)
                .with_context(|| format!("读取凭据「{}」密文失败", entry.title))?
                .with_context(|| format!("未在系统密钥库中找到「{}」的密文", entry.title))?;
            self.vault_cache.insert(entry.id.clone(), payload);
        }
        let payload = self.vault_cache.get(&entry.id).unwrap();
        if let Some(label) = field_label {
            let field = payload
                .extras
                .iter()
                .find(|f| f.label.trim() == label)
                .with_context(|| format!("凭据「{}」中找不到附加字段：{label}", entry.title))?;
            ensure!(
                !field.value.is_empty(),
                "凭据「{}」的附加字段「{label}」为空",
                entry.title
            );
            return Ok(Zeroizing::new(field.value.clone()));
        }
        ensure!(
            !payload.primary.is_empty(),
            "凭据「{}」未保存主密码/Token",
            entry.title
        );
        Ok(Zeroizing::new(payload.primary.clone()))
    }
}

async fn execute_with_secrets(
    service: &Arc<WorkbenchService>,
    registry: &Arc<McpTokenRegistry>,
    scope: &McpTokenScope,
    args: &Value,
) -> Result<String> {
    let command = required_str(args, "command")?.to_owned();
    let timeout_secs = parse_timeout_secs(args)?;
    let bindings_obj = args
        .get("env_bindings")
        .and_then(Value::as_object)
        .context("缺少必填参数或类型无效：env_bindings 必须为 JSON 对象")?;
    ensure!(
        !bindings_obj.is_empty(),
        "env_bindings 不能为空（无需凭据的普通命令请直接用常规终端工具执行）"
    );
    ensure!(
        bindings_obj.len() <= MAX_ENV_BINDINGS,
        "env_bindings 数量超出上限（最多 {MAX_ENV_BINDINGS} 项）"
    );

    let mut parsed_bindings: Vec<(String, CredentialBindingRef)> =
        Vec::with_capacity(bindings_obj.len());
    let mut seen_upper_env_names: HashSet<String> = HashSet::with_capacity(bindings_obj.len());
    for (env_name, val) in bindings_obj {
        validate_safe_env_var_name(env_name)?;
        ensure!(
            seen_upper_env_names.insert(env_name.to_ascii_uppercase()),
            "env_bindings 中存在忽略大小写冲突的环境变量名：{env_name}"
        );
        let raw_ref = val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("env_bindings.{env_name} 的凭据引用必须为非空字符串"))?;
        let parsed_ref = CredentialBindingRef::parse(raw_ref)?;
        parsed_bindings.push((env_name.clone(), parsed_ref));
    }

    let svc = Arc::clone(service);
    let kernel = service.db_kernel();
    let reg = Arc::clone(registry);
    let scope_cloned = scope.clone();

    let (overlay, secrets_to_scrub, env, cwd) = tokio::task::spawn_blocking(move || {
        let mut resolver = BindingResolver::new(&svc, &kernel, &reg, &scope_cloned);
        let mut overlay = EnvOverlay::default();
        let mut secrets = Vec::with_capacity(parsed_bindings.len());
        for (env_name, binding_ref) in &parsed_bindings {
            let secret = resolver.resolve(binding_ref)?;
            overlay.set.push((env_name.clone(), secret.as_str().to_owned()));
            secrets.push(secret);
        }
        let (env, cwd) = resolve_execution_context(&svc, &scope_cloned)?;
        Ok::<_, anyhow::Error>((overlay, secrets, env, cwd))
    })
    .await
    .context("解析受控执行凭据任务失败")??;

    let is_windows_local = matches!(env, ExecutionEnv::Local) && cfg!(windows);
    let ps_wrapped_command = is_windows_local.then(|| {
        format!(
            "[Console]::InputEncoding = [Console]::OutputEncoding = $OutputEncoding = [System.Text.UTF8Encoding]::new($false);\n{command}"
        )
    });
    let (program, prog_args): (&str, Vec<&str>) = match ps_wrapped_command.as_deref() {
        Some(ps_cmd) => (
            "powershell.exe",
            vec![
                "-NoProfile",
                "-NonInteractive",
                "-InputFormat",
                "None",
                "-Command",
                ps_cmd,
            ],
        ),
        None => ("sh", vec!["-c", &command]),
    };

    let output = env
        .exec_with_env_bounded(
            program,
            &prog_args,
            Some(&cwd),
            &overlay,
            MAX_LOCAL_STDOUT_BYTES + SCRUB_OVERLAP_MARGIN,
            MAX_LOCAL_STDERR_BYTES + SCRUB_OVERLAP_MARGIN,
            Duration::from_secs(timeout_secs),
        )
        .await
        .map_err(|err| {
            anyhow::anyhow!("{}", scrub_secrets(&format!("{err:#}"), &secrets_to_scrub))
        })?;

    let (stdout, stdout_truncated) = scrub_and_truncate(
        &output.stdout,
        &secrets_to_scrub,
        MAX_LOCAL_STDOUT_BYTES,
        output.stdout_truncated,
    );
    let (stderr, stderr_truncated) = scrub_and_truncate(
        &output.stderr,
        &secrets_to_scrub,
        MAX_LOCAL_STDERR_BYTES,
        output.stderr_truncated,
    );

    let header = format!(
        "本地受控执行完成（{} · {}） | exit_code={}",
        env.label(),
        cwd,
        output
            .status_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "unknown".to_owned())
    );
    Ok(format_command_output(
        header,
        &stdout,
        stdout_truncated,
        &stderr,
        stderr_truncated,
    ))
}

fn resolve_execution_context(
    service: &WorkbenchService,
    scope: &McpTokenScope,
) -> Result<(ExecutionEnv, String)> {
    match scope {
        McpTokenScope::Session {
            session_id,
            project_id,
        } => {
            let proj = service
                .get_project(project_id)
                .with_context(|| format!("找不到所属项目：{project_id}"))?;
            let cwd = service
                .session_record(session_id)
                .map(|r| r.cwd)
                .filter(|c| !c.trim().is_empty())
                .unwrap_or_else(|| proj.root_path.clone());
            Ok((proj.env, cwd))
        }
        McpTokenScope::BotOrchestrator => {
            let dir = service.ensure_bot_workspace()?;
            Ok((ExecutionEnv::Local, dir.to_string_lossy().into_owned()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::mcp_server::protocol::dispatch_mcp_http_payload;
    use crate::vault::{VaultEntryDraft, VaultEnv, VaultSecretField};

    #[test]
    fn scrub_secrets_redacts_rfc3986_form_json_base64_and_multiline_variants() {
        let secret = Zeroizing::new("my-P@ss \"w/rd\" 2026!".to_owned());
        let rfc3986 = utf8_percent_encode(secret.as_str(), RFC3986_ENCODE_SET).to_string();
        let non_alnum = utf8_percent_encode(secret.as_str(), NON_ALPHANUMERIC).to_string();
        let form_plus = rfc3986.replace("%20", "+");
        let lower_pct = lowercase_percent_escapes(&rfc3986);
        let json_lit = serde_json::to_string(secret.as_str()).unwrap();
        let json_inner = &json_lit[1..json_lit.len() - 1];
        let b64_std = base64::engine::general_purpose::STANDARD.encode(secret.as_bytes());
        let b64_no_pad = base64::engine::general_purpose::STANDARD_NO_PAD.encode(secret.as_bytes());
        let b64_url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret.as_bytes());
        let b64_nl =
            base64::engine::general_purpose::STANDARD.encode(format!("{}\n", secret.as_str()));

        let raw_output = format!(
            "raw={s} rfc={rfc3986} full={non_alnum} plus={form_plus} low={lower_pct} json={json_inner} std={b64_std} nopad={b64_no_pad} url64={b64_url} nl={b64_nl} ok=hello",
            s = secret.as_str()
        );
        let scrubbed = scrub_secrets(&raw_output, std::slice::from_ref(&secret));
        for forbidden in [
            secret.as_str(),
            &rfc3986,
            &non_alnum,
            &form_plus,
            &lower_pct,
            json_inner,
            &b64_std,
            &b64_no_pad,
            &b64_url,
            &b64_nl,
        ] {
            assert!(
                !scrubbed.contains(forbidden),
                "leaked variant `{forbidden}` in `{scrubbed}`"
            );
        }
        assert!(scrubbed.ends_with("ok=hello"));

        // Multiline PEM-like secret redacts inner key lines too.
        let pem = Zeroizing::new("-----BEGIN KEY-----\nSuperSecretBodyLine123\n-----END KEY-----".to_owned());
        let line_scrubbed = scrub_secrets("leaked: SuperSecretBodyLine123", std::slice::from_ref(&pem));
        assert_eq!(line_scrubbed, "leaked: [REDACTED]");
    }

    #[test]
    fn scrub_and_truncate_redacts_secret_straddling_cut_boundary() {
        let secret = Zeroizing::new("BOUNDARY_SECRET_9999".to_owned());
        let mut raw = "A".repeat(24);
        raw.push_str(secret.as_str());
        raw.push_str("ZZZZ");
        // Cut right in the middle of the secret (at byte 32).
        let (out, clipped) = scrub_and_truncate(&raw, std::slice::from_ref(&secret), 32, false);
        assert!(clipped);
        assert!(!out.contains("BOUNDARY_"));
        assert!(out.contains("[REDACT") || out.contains("[REDACTED]"));
    }

    #[test]
    fn env_var_validator_blocks_prefixes_windows_git_openssl_and_runtime_hijacks() {
        assert!(validate_safe_env_var_name("DB_PASS").is_ok());
        assert!(validate_safe_env_var_name("_API_TOKEN_2").is_ok());

        for bad in [
            "",
            "1BAD",
            "BAD-NAME",
            "LD_PRELOAD",
            "LD_ORIGIN_PATH",
            "DYLD_FORCE_FLAT_NAMESPACE",
            "PATH",
            "PSMODULEPATH",
            "GIT_SSH_COMMAND",
            "OPENSSL_CONF",
            "SSLKEYLOGFILE",
            "NODE_OPTIONS",
            "PYTHONUSERBASE",
            "AIO_MCP_TOKEN_0",
            "HTTP_PROXY",
            "OPENAI_API_KEY",
            "DOTNET_STARTUP_HOOKS",
            "JAVA_TOOL_OPTIONS",
            "WSLENV",
        ] {
            assert!(
                validate_safe_env_var_name(bad).is_err(),
                "expected env var `{bad}` to be rejected"
            );
        }
    }

    #[test]
    fn session_authorization_requires_explicit_grant_and_revokes_cleanly() {
        let registry = McpTokenRegistry::new("bot".to_owned());
        let cred = AuthorizedCredentialRef::Vault("v-1".to_owned());
        let sess_scope = McpTokenScope::Session {
            session_id: "s-1".to_owned(),
            project_id: "p-1".to_owned(),
        };

        assert!(ensure_credential_authorized(&registry, &sess_scope, &cred, false, "dev").is_err());
        registry.grant_credentials(
            CredentialGrantOwner::Session("s-other".to_owned()),
            std::slice::from_ref(&cred),
        );
        assert!(ensure_credential_authorized(&registry, &sess_scope, &cred, false, "dev").is_err());

        registry.grant_credentials(
            CredentialGrantOwner::Session("s-1".to_owned()),
            std::slice::from_ref(&cred),
        );
        assert!(ensure_credential_authorized(&registry, &sess_scope, &cred, true, "prod").is_ok());

        registry.clear_credentials(&CredentialGrantOwner::Session("s-1".to_owned()));
        assert!(ensure_credential_authorized(&registry, &sess_scope, &cred, false, "dev").is_err());

        let bot_scope = McpTokenScope::BotOrchestrator;
        assert!(ensure_credential_authorized(&registry, &bot_scope, &cred, false, "dev").is_ok());
        assert!(ensure_credential_authorized(&registry, &bot_scope, &cred, true, "prod").is_err());
        registry.grant_credentials(CredentialGrantOwner::BotWorkspace, std::slice::from_ref(&cred));
        assert!(ensure_credential_authorized(&registry, &bot_scope, &cred, true, "prod").is_ok());
        registry.clear_credentials(&CredentialGrantOwner::BotWorkspace);
        assert!(ensure_credential_authorized(&registry, &bot_scope, &cred, true, "prod").is_err());
    }

    #[tokio::test]
    async fn end_to_end_exec_with_secrets_injects_env_and_scrubs_output() {
        if cfg!(windows) {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let db = aio_platform::Database::open_in_memory().unwrap();
        let agents = crate::AgentRegistry::new([
            Arc::new(aio_agent_agy::Agy) as Arc<dyn aio_agent::AgentProvider>,
            Arc::new(aio_agent_codex::Codex),
            Arc::new(aio_agent_claude::Claude),
            Arc::new(aio_agent_kimi::Kimi),
        ])
        .unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), agents).unwrap();
        let proj = svc
            .add_project(
                "demo".into(),
                tmp.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();
        let entry = svc
            .upsert_vault_entry(VaultEntryDraft {
                id: None,
                kind: VaultEntryKind::Secret,
                title: "测试 API Token".into(),
                env: Some(VaultEnv::Dev),
                tags: vec![],
                pinned: false,
                username: "dev".into(),
                target: "https://api.dev".into(),
                content: String::new(),
                notes: String::new(),
                terminal_binding: None,
                secret_update: Some(VaultSecretPayload {
                    primary: "Super-Secret#Tok2026".into(),
                    extras: vec![VaultSecretField {
                        label: "SK".into(),
                        value: "ExtraSecretKey!888".into(),
                    }],
                }),
            })
            .unwrap();

        let registry = Arc::new(McpTokenRegistry::new("bot-secret".to_owned()));
        let sess_tok = registry.issue_session_token("s-exec", &proj.id);
        let auth_sess = format!("Bearer {sess_tok}");
        let weak = Arc::downgrade(&svc);

        // Before grant: session call MUST fail.
        let req_unauth = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": TOOL_EXEC_WITH_SECRETS,
                "arguments": {
                    "command": "printf '%s' \"$MY_TOK\"",
                    "env_bindings": { "MY_TOK": format!("vault:{}", entry.id) }
                }
            }
        })
        .to_string();
        let (_, body) = dispatch_mcp_http_payload(&auth_sess, &req_unauth, &registry, &weak).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);

        // Grant credential to s-exec and run a script that uses AND prints both raw & base64 secret.
        registry.grant_credentials(
            CredentialGrantOwner::Session("s-exec".to_owned()),
            &[AuthorizedCredentialRef::Vault(entry.id.clone())],
        );
        let req_auth = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": TOOL_EXEC_WITH_SECRETS,
                "arguments": {
                    "command": "len=${#MY_TOK}; printf 'len=%s raw=%s sk=%s b64=' \"$len\" \"$MY_TOK\" \"$MY_SK\"; printf '%s' \"$MY_TOK\" | base64",
                    "env_bindings": {
                        "MY_TOK": format!("vault:{}", entry.id),
                        "MY_SK": format!("vault:{}:SK", entry.id)
                    }
                }
            }
        })
        .to_string();
        let (_, body) = dispatch_mcp_http_payload(&auth_sess, &req_auth, &registry, &weak).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], false, "body={body}");
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("len=20"), "secret was not injected! text={text}");
        assert!(!text.contains("Super-Secret#Tok2026"), "raw primary leaked!");
        assert!(!text.contains("ExtraSecretKey!888"), "raw extra leaked!");
        let b64_prim =
            base64::engine::general_purpose::STANDARD.encode("Super-Secret#Tok2026".as_bytes());
        assert!(!text.contains(&b64_prim), "base64 primary leaked!");
        assert!(text.contains("[REDACTED]"));

        // Trailing colon `vault:<id>:` MUST be rejected instead of falling back to primary.
        let req_bad_ref = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": TOOL_EXEC_WITH_SECRETS,
                "arguments": {
                    "command": "echo hi",
                    "env_bindings": { "MY_TOK": format!("vault:{}:", entry.id) }
                }
            }
        })
        .to_string();
        let (_, body) = dispatch_mcp_http_payload(&auth_sess, &req_bad_ref, &registry, &weak).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], true);
    }

    #[tokio::test]
    async fn end_to_end_sqlite_aio_db_query_enforces_read_only_and_formats_markdown() {
        let tmp = tempfile::tempdir().unwrap();
        let db = aio_platform::Database::open_in_memory().unwrap();
        let agents = crate::AgentRegistry::new([
            Arc::new(aio_agent_agy::Agy) as Arc<dyn aio_agent::AgentProvider>,
            Arc::new(aio_agent_codex::Codex),
            Arc::new(aio_agent_claude::Claude),
            Arc::new(aio_agent_kimi::Kimi),
        ])
        .unwrap();
        let svc = WorkbenchService::new(db, tokio::runtime::Handle::current(), agents).unwrap();
        let proj = svc
            .add_project(
                "demo".into(),
                tmp.path().to_string_lossy().into_owned(),
                ExecutionEnv::Local,
            )
            .unwrap();

        let sqlite_file = tmp.path().join("test.sqlite");
        std::fs::File::create(&sqlite_file).unwrap();
        let rw_src = DataSource {
            id: "sqlite-rw".into(),
            name: "测试可写库".into(),
            driver: DbDriver::Sqlite,
            file: Some(aio_db::ide_core::IpcPath::from(sqlite_file.as_path())),
            read_only: false,
            ..DataSource::default()
        };
        let ro_src = DataSource {
            id: "sqlite-ro".into(),
            name: "测试只读库".into(),
            driver: DbDriver::Sqlite,
            file: Some(aio_db::ide_core::IpcPath::from(sqlite_file.as_path())),
            read_only: true,
            ..DataSource::default()
        };
        svc.db_kernel()
            .manager()
            .save_sources(vec![rw_src, ro_src])
            .await
            .unwrap();

        let registry = Arc::new(McpTokenRegistry::new("bot-secret".to_owned()));
        let sess_tok = registry.issue_session_token("s-db", &proj.id);
        let auth_sess = format!("Bearer {sess_tok}");
        let weak = Arc::downgrade(&svc);

        registry.grant_credentials(
            CredentialGrantOwner::Session("s-db".to_owned()),
            &[
                AuthorizedCredentialRef::Database("sqlite-rw".into()),
                AuthorizedCredentialRef::Database("sqlite-ro".into()),
            ],
        );

        // Seed table via writable source (multi-statement isolated script console).
        let seed_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": TOOL_DB_QUERY,
                "arguments": {
                    "db_id": "sqlite-rw",
                    "query": "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items VALUES (1, 'alpha'), (2, 'beta');"
                }
            }
        })
        .to_string();
        let (_, body) = dispatch_mcp_http_payload(&auth_sess, &seed_req, &registry, &weak).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], false, "seed failed: {body}");

        // Query via read-only source succeeds and returns Markdown table.
        let select_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": TOOL_DB_QUERY,
                "arguments": {
                    "db_id": "sqlite-ro",
                    "query": "SELECT id, name FROM items ORDER BY id"
                }
            }
        })
        .to_string();
        let (_, body) = dispatch_mcp_http_payload(&auth_sess, &select_req, &registry, &weak).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["result"]["isError"], false, "select failed: {body}");
        let text = v["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("| id | name |"));
        assert!(text.contains("alpha"));
        assert!(text.contains("beta"));

        // Read-only source rejects bypass vectors (writable CTE, PRAGMA assignment, ATTACH, multi-stmt).
        for bad_sql in [
            "DELETE FROM items WHERE id = 1",
            "WITH d AS (DELETE FROM items RETURNING *) SELECT * FROM d",
            "PRAGMA writable_schema = ON",
            "ATTACH DATABASE ':memory:' AS extra",
            "SELECT 1; SELECT 2;",
        ] {
            let req = json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": TOOL_DB_QUERY,
                    "arguments": { "db_id": "sqlite-ro", "query": bad_sql }
                }
            })
            .to_string();
            let (_, body) = dispatch_mcp_http_payload(&auth_sess, &req, &registry, &weak).await;
            let v: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(
                v["result"]["isError"], true,
                "expected read_only to block `{bad_sql}`, got {body}"
            );
        }
    }
}
