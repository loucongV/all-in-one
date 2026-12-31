use std::collections::HashMap;
use std::time::Duration;

use aio_agent::*;
use aio_platform::ExecutionEnv;
use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use crate::{KimiAcpClient, spawn};

const DEFAULT_KIMI_CN_BASE_URL: &str = "https://api.kimi.com/coding/v1";
const DEFAULT_KIMI_GLOBAL_BASE_URL: &str = "https://api.kimi.ai/coding/v1";
const KIMI_QUOTA_TIMEOUT: Duration = Duration::from_secs(12);

/// Models advertised by `kimi-code` 2.8 `session/new.configOptions`. Used for Settings
/// validation before a live session exists; live sessions replace this with the agent's list.
pub const KNOWN_MODELS: [(&str, &str); 7] = [
    ("kimi-code/kimi-for-coding", "K2.8 Preview"),
    ("kimi-code/kimi-for-coding-highspeed", "K2.7 Code Highspeed"),
    ("kimi-code/k3", "K3"),
    ("kimi-code/k3-256k", "K3-256k"),
    ("kimi-code/k3.1-pro", "K3.1 Pro"),
    ("kimi-code/k3.1-pro-highspeed", "K3.1 Pro Highspeed"),
    ("kimi-code/k3.2-flash", "K3.2 Flash"),
];

pub async fn probe(target: Target<'_>, report: &mut AgentReport) -> Result<()> {
    let home = target.home().await?;
    let config_dir = format!("{home}/.kimi-code");
    report.config_dir = Some(config_dir.clone());
    report.available_models = KNOWN_MODELS
        .iter()
        .map(|(value, name)| SelectOption {
            value: (*value).into(),
            name: (*name).into(),
            description: None,
        })
        .collect();

    // Kimi Code layers `mcp.json` files: user-global, project-root `.mcp.json` (shared with
    // Claude Code) and the cwd's Kimi-specific file; later entries override earlier ones.
    for (path, source) in [
        (format!("{config_dir}/mcp.json"), "Kimi 全局配置"),
        (format!("{}/.mcp.json", target.cwd), "项目 .mcp.json"),
        (
            format!("{}/.kimi-code/mcp.json", target.cwd),
            "项目 .kimi-code/mcp.json",
        ),
    ] {
        let raw = match target.env.read_file_bytes(&path, 2 * 1024 * 1024).await {
            Ok(bytes) => bytes,
            Err(err)
                if err
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(_) => {
                report.warnings.push(format!("{source} 无法读取"));
                continue;
            }
        };
        match serde_json::from_slice::<serde_json::Value>(&raw) {
            Ok(config) => append_servers(&config["mcpServers"], source, report),
            Err(_) => report.warnings.push(format!("{source} 无法解析")),
        }
    }

    let (client, init, _) = KimiAcpClient::connect_with_options(
        target.env,
        spawn(target.binary),
        target.cwd,
        &[],
        &target.env_overlay,
    )
    .await?;
    report.health.auth_methods = init.auth_methods;
    client.shutdown().await;

    // Kimi Code persists the OAuth token as `~/.kimi-code/credentials/kimi-code.json` after
    // `kimi login`; until the device-code flow completes the file does not exist.
    let credentials = format!("{config_dir}/credentials/kimi-code.json");
    let signed_in = target.env.file_exists(&credentials).await;
    report.health.signed_in = Some(signed_in);
    if signed_in {
        match fetch_quota_with_config_dir(target.env, &config_dir, &target.env_overlay).await {
            Ok(Some(snap)) => report.quota = Some(snap),
            Ok(None) => {}
            Err(err) => {
                tracing::debug!(%err, "failed to fetch Kimi quota during probe");
            }
        }
    }
    Ok(())
}

/// Lightweight quota-only query for Kimi Code accounts (`GET {base_url}/usages`).
pub async fn fetch_quota(target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
    let home = target.home().await?;
    let config_dir = format!("{home}/.kimi-code");
    fetch_quota_with_config_dir(target.env, &config_dir, &target.env_overlay).await
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct KimiTomlMeta {
    pub base_url: Option<String>,
    pub model_context_sizes: HashMap<String, u64>,
}

/// Lightweight, dependency-free extractor for `[providers."managed:kimi-code"].base_url` and
/// `[models."<alias>"].max_context_size` from `~/.kimi-code/config.toml`.
pub(crate) fn parse_kimi_config_toml(raw: &str) -> KimiTomlMeta {
    let mut meta = KimiTomlMeta::default();
    let mut section = String::new();
    for raw_line in raw.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_owned();
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let key = lhs.trim();
        let val = rhs.trim();
        if section == r#"providers."managed:kimi-code""# && key == "base_url" {
            let unquoted = val.trim_matches('"').trim_matches('\'').trim();
            if !unquoted.is_empty() {
                meta.base_url = Some(unquoted.to_owned());
            }
        } else if let Some(rest) = section.strip_prefix("models.")
            && key == "max_context_size"
        {
            let alias = rest.trim().trim_matches('"').trim_matches('\'');
            let num_str = val.split('#').next().unwrap_or(val).trim();
            if !alias.is_empty()
                && let Ok(ctx_size) = num_str.replace('_', "").parse::<u64>()
                && ctx_size > 0
            {
                meta.model_context_sizes.insert(alias.to_owned(), ctx_size);
            }
        }
    }
    meta
}

pub(crate) fn default_context_size_for_model(model: &str) -> u64 {
    let lower = model.to_ascii_lowercase();
    if lower.contains("256k") || lower.contains("kimi-for-coding-highspeed") {
        262_144
    } else {
        1_048_576
    }
}

pub(crate) async fn load_model_context_sizes(
    env: &ExecutionEnv,
    home: &str,
) -> HashMap<String, u64> {
    let path = format!("{}/.kimi-code/config.toml", home.trim_end_matches(['/', '\\']));
    let Ok(bytes) = env.read_file_bytes(&path, 512 * 1024).await else {
        return HashMap::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    parse_kimi_config_toml(&text).model_context_sizes
}

fn is_trusted_kimi_base_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host_port = rest.split('/').next().unwrap_or("");
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    host == "kimi.com"
        || host.ends_with(".kimi.com")
        || host == "kimi.ai"
        || host.ends_with(".kimi.ai")
}

fn build_kimi_http_client(env_overlay: &aio_platform::EnvOverlay) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .timeout(KIMI_QUOTA_TIMEOUT)
        .user_agent("kimi-code/2.12.0");

    let proxy_url = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy", "HTTP_PROXY", "http_proxy"]
        .iter()
        .find_map(|key| {
            env_overlay
                .set
                .iter()
                .rev()
                .find(|(k, v)| k.eq_ignore_ascii_case(key) && !v.trim().is_empty())
                .map(|(_, v)| v.trim().to_owned())
        });

    if let Some(url) = proxy_url {
        builder = builder.proxy(reqwest::Proxy::all(&url).context("无效的代理地址")?);
    } else if env_overlay
        .remove
        .iter()
        .any(|k| k.eq_ignore_ascii_case("HTTPS_PROXY") || k.eq_ignore_ascii_case("ALL_PROXY"))
    {
        builder = builder.no_proxy();
    }

    builder.build().context("初始化 HTTP 客户端失败")
}

async fn fetch_quota_with_config_dir(
    env: &ExecutionEnv,
    config_dir: &str,
    env_overlay: &aio_platform::EnvOverlay,
) -> Result<Option<QuotaSnapshot>> {
    let cred_path = format!("{config_dir}/credentials/kimi-code.json");
    let cred_bytes = match env.read_file_bytes(&cred_path, 256 * 1024).await {
        Ok(b) => b,
        Err(err)
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(None);
        }
        Err(_) => return Ok(None),
    };
    let cred_json: Value = serde_json::from_slice(&cred_bytes).context("解析 Kimi 凭据文件失败")?;
    let Some(token) = cred_json
        .get("access_token")
        .or_else(|| cred_json.get("accessToken"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };

    let config_base_url = env
        .read_file_bytes(&format!("{config_dir}/config.toml"), 512 * 1024)
        .await
        .ok()
        .and_then(|bytes| parse_kimi_config_toml(&String::from_utf8_lossy(&bytes)).base_url);

    let region_base_url = env
        .read_file_bytes(&format!("{config_dir}/region"), 1024)
        .await
        .ok()
        .map(|bytes| {
            let region = String::from_utf8_lossy(&bytes).trim().to_ascii_lowercase();
            if region == "global" {
                DEFAULT_KIMI_GLOBAL_BASE_URL.to_owned()
            } else {
                DEFAULT_KIMI_CN_BASE_URL.to_owned()
            }
        });

    let base_url = config_base_url
        .filter(|u| is_trusted_kimi_base_url(u))
        .or(region_base_url)
        .unwrap_or_else(|| DEFAULT_KIMI_CN_BASE_URL.to_owned());

    let endpoint = format!("{}/usages", base_url.trim_end_matches('/'));
    let client = build_kimi_http_client(env_overlay)?;
    let resp = client
        .get(&endpoint)
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .context("请求 Kimi 配额接口失败")?;

    if !resp.status().is_success() {
        let status = resp.status();
        bail!("Kimi 配额接口返回 HTTP {}", status.as_u16());
    }

    let body = resp.text().await.context("读取 Kimi 配额响应失败")?;
    parse_kimi_usages_json(&body).map(Some)
}

fn json_number_or_string_f64(val: &Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return n.is_finite().then_some(n);
    }
    val.as_str()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite())
}

fn kimi_window_label(duration: Option<u64>, time_unit: Option<&str>) -> String {
    match (duration, time_unit) {
        (Some(mins), Some(u)) if u.contains("MINUTE") => {
            if mins % 60 == 0 {
                let hours = mins / 60;
                if hours == 24 {
                    "每日".to_owned()
                } else if hours == 168 {
                    "每周".to_owned()
                } else {
                    format!("{hours} 小时")
                }
            } else {
                format!("{mins} 分钟")
            }
        }
        (Some(hours), Some(u)) if u.contains("HOUR") => format!("{hours} 小时"),
        (Some(days), Some(u)) if u.contains("DAY") => {
            if days == 7 {
                "每周".to_owned()
            } else if days == 30 {
                "每月".to_owned()
            } else {
                format!("{days} 天")
            }
        }
        _ => "5 小时".to_owned(),
    }
}

pub fn parse_kimi_usages_json(raw: &str) -> Result<QuotaSnapshot> {
    let val: Value = serde_json::from_str(raw).context("解析 Kimi 配额 JSON 失败")?;
    let mut buckets = Vec::new();

    // Primary high-precision ratios emitted by Kimi Code (`usages.{limit_5h, limit_month_total, limit_month_code}`).
    if let Some(usages) = val.get("usages").and_then(Value::as_object) {
        for (key, id, name, window) in [
            ("limit_5h", "kimi-5h", "5 小时限额", "5 小时"),
            ("limit_week", "kimi-week", "每周配额", "每周"),
            ("limit_month_total", "kimi-month-total", "月度总配额", "月度总计"),
            ("limit_month_code", "kimi-month-code", "月度代码配额", "月度代码"),
        ] {
            let Some(entry) = usages.get(key) else {
                continue;
            };
            let Some(used_ratio) = entry
                .get("used_ratio")
                .or_else(|| entry.get("usedRatio"))
                .and_then(json_number_or_string_f64)
            else {
                continue;
            };
            let reset_time = entry
                .get("reset_time")
                .or_else(|| entry.get("resetTime"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            buckets.push(QuotaBucket {
                id: id.to_owned(),
                name: name.to_owned(),
                window: window.to_owned(),
                remaining_fraction: (1.0 - used_ratio).clamp(0.0, 1.0),
                reset_time,
                description: None,
            });
        }
    }

    // Fallback to `limits[]` + top-level `usage` when `usages` object is absent.
    if buckets.is_empty() {
        if let Some(limits) = val.get("limits").and_then(Value::as_array) {
            for (idx, item) in limits.iter().enumerate() {
                let Some(detail) = item.get("detail") else {
                    continue;
                };
                let Some(limit) = detail.get("limit").and_then(json_number_or_string_f64) else {
                    continue;
                };
                if limit <= 0.0 {
                    continue;
                }
                let remaining = detail
                    .get("remaining")
                    .and_then(json_number_or_string_f64)
                    .unwrap_or(0.0);
                let duration = item.pointer("/window/duration").and_then(Value::as_u64);
                let unit = item.pointer("/window/timeUnit").and_then(Value::as_str);
                let window = kimi_window_label(duration, unit);
                let reset_time = detail
                    .get("resetTime")
                    .or_else(|| detail.get("reset_time"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                buckets.push(QuotaBucket {
                    id: format!("kimi-limit-{idx}"),
                    name: window.clone(),
                    window,
                    remaining_fraction: (remaining / limit).clamp(0.0, 1.0),
                    reset_time,
                    description: None,
                });
            }
        }
        if let Some(usage) = val.get("usage")
            && let Some(limit) = usage.get("limit").and_then(json_number_or_string_f64)
            && limit > 0.0
        {
            let remaining = usage
                .get("remaining")
                .and_then(json_number_or_string_f64)
                .unwrap_or(0.0);
            let reset_time = usage
                .get("resetTime")
                .or_else(|| usage.get("reset_time"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            buckets.push(QuotaBucket {
                id: "kimi-cycle".to_owned(),
                name: "周期配额".to_owned(),
                window: "每周".to_owned(),
                remaining_fraction: (remaining / limit).clamp(0.0, 1.0),
                reset_time,
                description: None,
            });
        }
    }

    anyhow::ensure!(!buckets.is_empty(), "Kimi 配额接口未返回有效配额数据");

    Ok(QuotaSnapshot {
        fetched_at: chrono::Utc::now().to_rfc3339(),
        groups: vec![QuotaGroup {
            name: "Kimi Code".to_owned(),
            description: None,
            buckets,
        }],
    })
}

/// Only server names and transport kinds are surfaced; command lines, URLs and env values
/// may embed credentials and are intentionally dropped. Later layers override earlier ones.
fn append_servers(servers: &Value, source: &str, report: &mut AgentReport) {
    let Some(servers) = servers.as_object() else {
        return;
    };
    for (name, server) in servers {
        if !server.is_object() {
            continue;
        }
        if server["enabled"].as_bool() == Some(false)
            || server["disabled"].as_bool() == Some(true)
        {
            report.servers.retain(|s| s.name != *name);
            continue;
        }
        let transport = if server["command"].is_string() {
            "stdio"
        } else if server["type"]
            .as_str()
            .is_some_and(|t| t.eq_ignore_ascii_case("sse"))
        {
            "SSE"
        } else if server["url"].is_string() || server["serverUrl"].is_string() {
            "HTTP"
        } else {
            "未知"
        };
        report.servers.retain(|s| s.name != *name);
        report.servers.push(McpServerSummary {
            name: name.clone(),
            transport: transport.into(),
            target: "已隐藏连接参数".into(),
            source: source.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_kimi_mcp_json_without_leaking_arguments() {
        let config = json!({"local": {"command": "npx", "args": ["-y", "server", "--token", "secret"], "env": {"KEY": "secret"}}, "remote": {"url": "https://mcp.example.com/?token=secret"}, "broken": {"enabled": true}, "garbage": "npx"});
        let mut report = AgentReport::default();
        append_servers(&config, "Kimi 全局配置", &mut report);
        let transport = |name: &str| {
            report
                .servers
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.transport.as_str())
        };
        assert_eq!(report.servers.len(), 3);
        assert_eq!(transport("local"), Some("stdio"));
        assert_eq!(transport("remote"), Some("HTTP"));
        assert_eq!(transport("broken"), Some("未知"));
        assert!(!format!("{report:?}").contains("secret"));
    }

    #[test]
    fn missing_or_malformed_mcp_servers_are_skipped() {
        let mut report = AgentReport::default();
        append_servers(&Value::Null, "x", &mut report);
        append_servers(&json!([]), "x", &mut report);
        append_servers(&json!({}), "x", &mut report);
        append_servers(&json!({"mcpServers": []}), "x", &mut report);
        assert!(report.servers.is_empty());
    }

    #[test]
    fn parses_kimi_usages_json_with_primary_ratios_and_fallback_limits() {
        let primary = r#"{
            "usage": {"limit": "100", "remaining": "100", "resetTime": "2027-01-06T10:18:30Z"},
            "limits": [{"window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"}, "detail": {"limit": "100", "remaining": "100", "resetTime": "2026-12-31T08:18:30Z"}}],
            "usages": {
                "limit_5h": {"used_ratio": 0.0005, "reset_time": "2026-12-31T08:18:30Z"},
                "limit_month_total": {"used_ratio": 0.0168, "reset_time": "2027-01-05T10:18:30Z"},
                "limit_month_code": {"used_ratio": 0.0062, "reset_time": "2027-01-05T10:18:30Z"}
            }
        }"#;
        let snap = parse_kimi_usages_json(primary).expect("primary usages");
        assert_eq!(snap.groups.len(), 1);
        assert_eq!(snap.groups[0].name, "Kimi Code");
        assert_eq!(snap.groups[0].buckets.len(), 3);
        assert_eq!(snap.groups[0].buckets[0].window, "5 小时");
        assert!((snap.groups[0].buckets[0].remaining_fraction - 0.9995).abs() < 1e-6);
        assert_eq!(snap.groups[0].buckets[1].window, "月度总计");
        assert!((snap.groups[0].buckets[1].remaining_fraction - 0.9832).abs() < 1e-6);
        assert_eq!(snap.groups[0].buckets[2].window, "月度代码");
        assert!((snap.groups[0].buckets[2].remaining_fraction - 0.9938).abs() < 1e-6);

        let fallback = r#"{
            "usage": {"limit": "100", "remaining": "42", "resetTime": "2027-01-06T10:18:30Z"},
            "limits": [{"window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"}, "detail": {"limit": "100", "remaining": "75", "resetTime": "2026-12-31T08:18:30Z"}}]
        }"#;
        let fb = parse_kimi_usages_json(fallback).expect("fallback usages");
        assert_eq!(fb.groups[0].buckets.len(), 2);
        assert_eq!(fb.groups[0].buckets[0].window, "5 小时");
        assert!((fb.groups[0].buckets[0].remaining_fraction - 0.75).abs() < 1e-6);
        assert!((fb.groups[0].buckets[1].remaining_fraction - 0.42).abs() < 1e-6);
    }

    #[test]
    fn parses_kimi_config_toml_and_validates_trusted_base_url() {
        let toml = r#"
[providers."managed:kimi-code"]
base_url = "https://api.kimi.com/coding/v1"

[models."kimi-code/kimi-for-coding"]
max_context_size = 1048576

[models."kimi-code/k3-256k"]
max_context_size = 262144
"#;
        let parsed = parse_kimi_config_toml(toml);
        assert_eq!(
            parsed.base_url.as_deref(),
            Some("https://api.kimi.com/coding/v1")
        );
        assert_eq!(
            parsed.model_context_sizes.get("kimi-code/kimi-for-coding"),
            Some(&1_048_576)
        );
        assert_eq!(
            parsed.model_context_sizes.get("kimi-code/k3-256k"),
            Some(&262_144)
        );

        assert!(is_trusted_kimi_base_url("https://api.kimi.com/coding/v1"));
        assert!(is_trusted_kimi_base_url("https://api.kimi.ai/coding/v1"));
        assert!(!is_trusted_kimi_base_url("http://api.kimi.com/coding/v1"));
        assert!(!is_trusted_kimi_base_url("https://evil-kimi.com/coding/v1"));
    }
}
