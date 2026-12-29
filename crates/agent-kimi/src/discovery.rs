use aio_agent::*;
use anyhow::Result;
use serde_json::Value;

use crate::{KimiAcpClient, spawn};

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
    Ok(())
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
}
