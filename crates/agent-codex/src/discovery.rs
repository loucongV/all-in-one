use aio_agent::*;
use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::rpc::Rpc;

pub async fn probe(target: Target<'_>, report: &mut AgentReport) -> Result<()> {
    let home = if target.env.is_wsl() {
        target
            .env
            .exec("printenv", &["CODEX_HOME"], None)
            .await?
            .stdout
            .trim()
            .to_owned()
    } else {
        std::env::var("CODEX_HOME").unwrap_or_default()
    };
    report.config_dir = Some(if home.is_empty() {
        format!("{}/.codex", target.home().await?)
    } else {
        home
    });
    let (rpc, _) = Rpc::open(&target).await?;
    let auth = rpc
        .call("account/read", json!({"refreshToken":false}))
        .await?;
    let account = auth.get("account").context("Codex 未返回账户状态")?;
    let signed_in = !account.is_null() || auth["requiresOpenaiAuth"] == false;
    report.health.signed_in = Some(signed_in);
    report.health.tier_name = account["planType"]
        .as_str()
        .or_else(|| account["type"].as_str())
        .map(str::to_owned);
    let (servers, skills, models, quota) = tokio::join!(
        rpc.pages("mcpServerStatus/list", json!({})),
        rpc.call("skills/list", json!({"cwds":[target.cwd]})),
        rpc.pages("model/list", json!({})),
        async {
            if account["type"] == "chatgpt" {
                Some(rpc.call("account/rateLimits/read", json!({})).await)
            } else {
                None
            }
        }
    );
    match servers {
        Ok(servers) => {
            report.servers = servers
                .iter()
                .filter_map(|server| {
                    Some(McpServerSummary {
                        name: server["name"].as_str()?.into(),
                        transport: if server["httpUrl"].is_string() {
                            "HTTP"
                        } else {
                            "MCP"
                        }
                        .into(),
                        source: "Codex".into(),
                        target: server["authStatus"].as_str().unwrap_or("未知").into(),
                    })
                })
                .collect()
        }
        Err(_) => report.warnings.push("MCP 状态不可用".into()),
    }
    match skills {
        Ok(response) => {
            for entry in response["data"].as_array().into_iter().flatten() {
                if entry["errors"]
                    .as_array()
                    .is_some_and(|errors| !errors.is_empty())
                {
                    report.warnings.push("部分 Skills 加载失败".into());
                }
                for skill in entry["skills"].as_array().into_iter().flatten() {
                    if let Some(name) = skill["name"].as_str()
                        && skill["enabled"] != false
                    {
                        report.commands.push(SlashCommandInfo {
                            name: format!("${name}"),
                            description: skill["description"].as_str().unwrap_or_default().into(),
                        });
                    }
                }
            }
        }
        Err(_) => report.warnings.push("Skills 列表不可用".into()),
    }
    if let Ok(models) = models {
        report.available_models = models
            .iter()
            .filter_map(|m| {
                let value = m["model"].as_str()?;
                Some(SelectOption {
                    value: value.into(),
                    name: m["displayName"].as_str().unwrap_or(value).into(),
                    description: m["description"].as_str().map(str::to_owned),
                })
            })
            .collect();
    }
    match quota {
        Some(Ok(response)) => report.quota = Some(parse_quota(&response)),
        Some(Err(_)) => report.warnings.push("当前账户的配额不可用".into()),
        None => {}
    }
    rpc.shutdown().await;
    Ok(())
}

/// Lightweight quota-only query for Codex ChatGPT accounts (skips MCP servers & skills scans).
pub async fn fetch_quota(target: Target<'_>) -> Result<Option<QuotaSnapshot>> {
    let (rpc, _) = Rpc::open(&target).await?;
    let result = async {
        let auth = rpc
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        let Some(account) = auth.get("account") else {
            return Ok(None);
        };
        if account["type"] != "chatgpt" {
            return Ok(None);
        }
        let response = rpc.call("account/rateLimits/read", json!({})).await?;
        Ok(Some(parse_quota(&response)))
    }
    .await;
    rpc.shutdown().await;
    result
}

pub fn timestamp(value: &Value) -> Option<String> {
    Some(chrono::DateTime::from_timestamp(value.as_i64()?, 0)?.to_rfc3339())
}

fn parse_quota(response: &Value) -> QuotaSnapshot {
    let limits = response["rateLimitsByLimitId"]
        .as_object()
        .filter(|m| !m.is_empty())
        .map(|m| m.values().collect::<Vec<_>>())
        .unwrap_or_else(|| vec![&response["rateLimits"]]);
    let groups = limits
        .into_iter()
        .filter_map(|limit| {
            let buckets: Vec<_> = ["primary", "secondary"]
                .iter()
                .filter_map(|&id| {
                    let bucket = &limit[id];
                    let window = match bucket["windowDurationMins"].as_u64() {
                        Some(10080) => "7 天".to_string(),
                        Some(n) if n % 60 == 0 => format!("{} 小时", n / 60),
                        Some(n) => format!("{n} 分钟"),
                        None => id.into(),
                    };
                    Some(QuotaBucket {
                        id: id.into(),
                        name: window.clone(),
                        window,
                        description: None,
                        remaining_fraction: (1.0 - bucket["usedPercent"].as_f64()? / 100.0)
                            .clamp(0.0, 1.0),
                        reset_time: timestamp(&bucket["resetsAt"]),
                    })
                })
                .collect();
            (!buckets.is_empty()).then(|| QuotaGroup {
                name: limit["limitName"]
                    .as_str()
                    .or_else(|| limit["limitId"].as_str())
                    .unwrap_or("Codex")
                    .into(),
                description: None,
                buckets,
            })
        })
        .collect();
    QuotaSnapshot {
        fetched_at: chrono::Utc::now().to_rfc3339(),
        groups,
    }
}

#[test]
fn converts_used_percent_to_remaining_quota() {
    let quota =
        parse_quota(&json!({"rateLimits":{"primary":{"windowDurationMins":300,"usedPercent":25}}}));
    assert_eq!(quota.groups[0].buckets[0].remaining_fraction, 0.75);
    assert_eq!(quota.groups[0].buckets[0].name, "5 小时");
}
