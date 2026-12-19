use aio_platform::ExecutionEnv;
use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::types::{CliHealth, QuotaBucket, QuotaGroup, QuotaSnapshot};

pub async fn probe_cli_health(env: &ExecutionEnv) -> CliHealth {
    let bin = match env.resolve_binary("agy").await {
        Ok(b) => b,
        Err(err) => {
            return CliHealth {
                installed: false,
                error: Some(err.to_string()),
                ..Default::default()
            };
        }
    };

    match env.exec(&bin, &["--version"], None).await {
        Ok(out) if out.success() => {
            let version = out
                .stdout
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(ToOwned::to_owned);
            CliHealth {
                installed: true,
                binary_path: Some(bin),
                version,
                ..Default::default()
            }
        }
        Ok(out) => CliHealth {
            installed: true,
            binary_path: Some(bin),
            error: Some(format!(
                "agy --version exited with {:?}: {}",
                out.status_code,
                out.stderr.trim()
            )),
            ..Default::default()
        },
        Err(err) => CliHealth {
            installed: true,
            binary_path: Some(bin),
            error: Some(err.to_string()),
            ..Default::default()
        },
    }
}

/// Fetches account quota via `agy usage --json`. Note: this takes ~5-10s because it queries
/// upstream limits, so callers must invoke it asynchronously in the background.
pub async fn fetch_quota(env: &ExecutionEnv, agy_bin: &str) -> Result<QuotaSnapshot> {
    let out = env.exec(agy_bin, &["usage", "--json"], None).await?;
    if !out.success() {
        bail!(
            "agy usage --json failed (code {:?}): {}",
            out.status_code,
            out.stderr.trim()
        );
    }
    parse_usage_json(&out.stdout)
}

pub fn parse_usage_json(raw: &str) -> Result<QuotaSnapshot> {
    // Strip any leading spinner / non-JSON lines if CLI emitted status text before JSON.
    let json_slice = raw
        .find('{')
        .map(|idx| &raw[idx..])
        .unwrap_or(raw)
        .trim();
    let val: Value =
        serde_json::from_str(json_slice).context("failed to parse agy usage --json output")?;

    anyhow::ensure!(
        val.pointer("/command/data/groups")
            .is_some_and(Value::is_array),
        "agy usage 未返回有效配额"
    );
    let groups = val
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    let name = g.get("name").and_then(Value::as_str)?.to_string();
                    let description = g
                        .get("description")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let buckets = g
                        .get("buckets")
                        .and_then(Value::as_array)
                        .map(|bs| {
                            bs.iter()
                                .filter_map(|b| {
                                    Some(QuotaBucket {
                                        id: b.get("id").and_then(Value::as_str)?.to_string(),
                                        name: b
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                        window: b
                                            .get("window")
                                            .and_then(Value::as_str)
                                            .unwrap_or_default()
                                            .to_string(),
                                        remaining_fraction: b
                                            .get("remaining_fraction")
                                            .and_then(Value::as_f64)
                                            .unwrap_or(0.0),
                                        reset_time: b
                                            .get("reset_time")
                                            .and_then(Value::as_str)
                                            .map(ToOwned::to_owned),
                                        description: b
                                            .get("description")
                                            .and_then(Value::as_str)
                                            .map(ToOwned::to_owned),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(QuotaGroup {
                        name,
                        description,
                        buckets,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(QuotaSnapshot {
        fetched_at: chrono::Utc::now().to_rfc3339(),
        groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_agy_usage_json_shape() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.48,"reset_time":"2026-12-25T01:44:59Z"},{"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.95}]}]}}}"#;
        let snap = parse_usage_json(raw).expect("parse usage");
        assert_eq!(snap.groups.len(), 1);
        assert_eq!(snap.groups[0].buckets.len(), 2);
        assert!((snap.groups[0].buckets[0].remaining_fraction - 0.48).abs() < 1e-6);
        assert_eq!(snap.groups[0].buckets[1].window, "5h");
    }
}
