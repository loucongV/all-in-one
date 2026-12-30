//! Shared production-environment classification and JSON-RPC argument helpers used across
//! MCP orchestration tools (`tools.rs`) and zero-plaintext credential broker tools (`broker.rs`).

use aio_db::RedisSource;
use aio_db::ide_db::DataSource;
use aio_platform::ssh::Host;
use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::vault::{VaultEntry, VaultEnv};

/// Returns `true` if `raw` contains production indicators (Chinese keywords or English tokens
/// `prod` / `production` / `prd` / `live`, including numeric suffixes such as `prod01` / `prd2`,
/// without false positives on words like `product`).
fn text_indicates_production(raw: &str) -> bool {
    if raw.contains("生产") || raw.contains("线上") || raw.contains("正式") {
        return true;
    }
    let lower = raw.to_ascii_lowercase();
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| {
            matches!(tok, "prod" | "production" | "prd" | "live")
                || (tok.starts_with("prod")
                    && tok.len() > 4
                    && tok[4..].bytes().all(|b| b.is_ascii_digit()))
                || (tok.starts_with("prd")
                    && tok.len() > 3
                    && tok[3..].bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Returns `true` if any of the target's name, group, or tags indicate a production environment.
pub(crate) fn is_production_label(name: &str, group: &str, tags: &[String]) -> bool {
    text_indicates_production(name)
        || text_indicates_production(group)
        || tags.iter().any(|t| text_indicates_production(t))
}

/// Canonical production check for a Vault entry. Unlabeled secrets (`env: None`) are treated
/// conservatively as requiring explicit user `@` authorization rather than implicit Bot access.
pub(super) fn is_vault_entry_prod(entry: &VaultEntry) -> bool {
    entry.env == Some(VaultEnv::Prod)
        || entry.env.is_none()
        || is_production_label(&entry.title, &entry.target, &entry.tags)
}

/// Canonical production check for an SSH host profile.
pub(super) fn is_host_prod(host: &Host) -> bool {
    is_production_label(&host.name, &host.group, &host.tags)
        || text_indicates_production(&host.address)
}

/// Canonical production check for a SQL data source (covers `url_only` URLs and database names).
pub(super) fn is_sql_source_prod(source: &DataSource, tags: &[String]) -> bool {
    is_production_label(&source.name, &source.host, tags)
        || text_indicates_production(&source.url)
        || text_indicates_production(&source.database)
}

/// Canonical production check for a Redis data source (covers `UrlOnly` URLs and cluster nodes).
pub(super) fn is_redis_source_prod(source: &RedisSource) -> bool {
    is_production_label(&source.name, &source.host, &source.tags)
        || text_indicates_production(&source.url)
        || text_indicates_production(&source.cluster_nodes)
}

pub(super) fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .with_context(|| format!("缺少必填参数：{key}"))
}

/// Parses an optional string parameter strictly: returns `Ok(None)` when absent or `null`,
/// `Ok(Some(trimmed))` for strings, and `Err` for non-string JSON types (e.g. numbers/booleans).
pub(super) fn optional_str_arg<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim())),
        Some(_) => bail!("参数类型无效：{key} 必须为字符串"),
    }
}
