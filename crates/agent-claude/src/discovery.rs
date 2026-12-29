use aio_agent::*;
use anyhow::{Result, ensure};
use serde_json::Value;

use crate::commands;

/// `claude auth status` prints a stable JSON document (`loggedIn`, `configDirectory`,
/// `projectsDirectory`), which doubles as the login probe without starting a session.
pub async fn probe(target: Target<'_>, report: &mut AgentReport) -> Result<()> {
    let home = target.home().await?;
    report.available_models = commands::options().available_models;
    report.config_dir = Some(format!("{home}/.claude"));

    let status = target
        .env
        .exec_with_env(
            target.binary,
            &["auth", "status"],
            Some(target.cwd),
            &target.env_overlay,
        )
        .await?;
    let status_json: Option<Value> = serde_json::from_str(status.stdout.trim()).ok();
    if let Some(status) = &status_json {
        report.health.signed_in = Some(status["loggedIn"] == true);
        if let Some(dir) = status["configDirectory"].as_str().filter(|d| !d.is_empty()) {
            report.config_dir = Some(dir.to_owned());
        }
        if let Some(method) = status["authMethod"].as_str() {
            report.health.auth_methods = vec![method.to_owned()];
        }
    } else if !status.success() {
        // Older CLIs without `auth status` fall back to the presence of the credentials file.
        let legacy = target
            .env
            .read_file_bytes(&format!("{home}/.claude/.credentials.json"), 1)
            .await
            .is_ok();
        report.health.signed_in = Some(legacy);
    }

    let user_config = format!("{home}/.claude.json");
    if let Ok(raw) = target.env.read_file_bytes(&user_config, 8 * 1024 * 1024).await
        && let Ok(config) = serde_json::from_slice::<Value>(&raw)
    {
        append_servers(&config["mcpServers"], "Claude 用户配置", report);
        if let Some(projects) = config["projects"].as_object()
            && let Some(local) = projects
                .get(target.cwd)
                .or_else(|| projects.get(target.cwd.trim_end_matches('/')))
        {
            append_servers(&local["mcpServers"], "Claude 项目本地配置", report);
        }
    }
    if let Ok(raw) = target
        .env
        .read_file_bytes(&format!("{}/.mcp.json", target.cwd), 2 * 1024 * 1024)
        .await
        && let Ok(config) = serde_json::from_slice::<Value>(&raw)
    {
        append_servers(&config["mcpServers"], "项目 .mcp.json", report);
    }

    let skills_dir = format!(
        "{}/skills",
        report.config_dir.clone().unwrap_or_default()
    );
    if let Ok(out) = target
        .env
        .exec_with_env("ls", &["-1", &skills_dir], None, &target.env_overlay)
        .await
        && out.success()
    {
        for name in out.stdout.lines().map(str::trim).filter(|s| !s.is_empty()) {
            report.commands.push(SlashCommandInfo {
                name: name.to_owned(),
                description: "Claude Code 用户 Skill".into(),
            });
        }
    }
    Ok(())
}

// Command lines, URLs and header values can embed credentials: never surface them.
fn append_servers(servers: &Value, source: &str, report: &mut AgentReport) {
    let Some(servers) = servers.as_object() else {
        return;
    };
    for (name, server) in servers {
        if report.servers.iter().any(|s| s.name == *name) {
            continue;
        }
        let transport = if server["command"].is_string() {
            "stdio"
        } else if server["url"].is_string() || server["type"] == "sse"
            || server["type"] == "http"
        {
            "HTTP"
        } else {
            "未知"
        };
        report.servers.push(McpServerSummary {
            name: name.clone(),
            transport: transport.into(),
            target: "已隐藏连接参数".into(),
            source: source.into(),
        });
    }
}

/// Claude Code encodes a cwd as a project directory name by replacing every non-alphanumeric
/// character with `-` (`/tmp/aio-probe` → `-tmp-aio-probe`).
pub fn encode_cwd(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Lists sessions persisted under `~/.claude/projects/<encoded cwd>/*.jsonl`, newest first.
pub async fn list_sessions(target: Target<'_>) -> Result<Vec<NativeSessionSummary>> {
    let dir = format!("{}/{}", projects_dir(&target).await?, encode_cwd(target.cwd));
    let out = target
        .env
        .exec_with_env(
            "find",
            &[
                &dir,
                "-maxdepth",
                "1",
                "-name",
                "*.jsonl",
                "-printf",
                "%T@ %f\n",
            ],
            None,
            &target.env_overlay,
        )
        .await?;
    if !out.success() {
        return Ok(Vec::new());
    }
    let mut entries: Vec<(f64, String)> = out
        .stdout
        .lines()
        .filter_map(|line| {
            let (mtime, name) = line.trim().split_once(' ')?;
            let mtime = mtime.parse::<f64>().ok()?;
            let id = name.strip_suffix(".jsonl")?.to_owned();
            Some((mtime, id))
        })
        .collect();
    entries.sort_by(|a, b| b.0.total_cmp(&a.0));
    entries.truncate(50);

    let mut sessions = Vec::new();
    for (mtime, session_id) in entries {
        let path = format!("{dir}/{session_id}.jsonl");
        let Ok(head) = target.env.read_file_bytes(&path, 64 * 1024).await else {
            continue;
        };
        let Some(title) = session_title(&head) else {
            continue;
        };
        sessions.push(NativeSessionSummary {
            session_id,
            cwd: target.cwd.to_owned(),
            title,
            updated_at: chrono::DateTime::from_timestamp(mtime as i64, 0)
                .map(|t| t.to_rfc3339()),
        });
    }
    Ok(sessions)
}

/// Permanently deletes a session transcript. A missing file is treated as success.
pub async fn delete_session(target: Target<'_>, session_id: &str) -> Result<()> {
    let id = session_id.trim();
    ensure!(
        !id.is_empty()
            && !id.contains('/')
            && !id.contains("..")
            && !id.starts_with('-'),
        "Claude Code 原生会话 ID 无效"
    );
    let dir = format!("{}/{}", projects_dir(&target).await?, encode_cwd(target.cwd));
    let path = format!("{dir}/{id}.jsonl");
    let out = target
        .env
        .exec_with_env("rm", &["-f", &path], None, &target.env_overlay)
        .await?;
    if out.success() {
        return Ok(());
    }
    let combined = format!("{} {}", out.stdout, out.stderr);
    if combined.to_ascii_lowercase().contains("no such file") {
        return Ok(());
    }
    anyhow::bail!(
        "删除 Claude Code 会话失败 (code {:?}): {}",
        out.status_code,
        combined.trim()
    )
}

async fn projects_dir(target: &Target<'_>) -> Result<String> {
    let status = target
        .env
        .exec_with_env(
            target.binary,
            &["auth", "status"],
            Some(target.cwd),
            &target.env_overlay,
        )
        .await?;
    if let Ok(status) = serde_json::from_str::<Value>(status.stdout.trim())
        && let Some(dir) = status["projectsDirectory"]
            .as_str()
            .filter(|d| !d.is_empty())
    {
        return Ok(dir.to_owned());
    }
    Ok(format!("{}/.claude/projects", target.home().await?))
}

/// Picks the first real user prompt as the title, skipping summaries, sidechain (subagent)
/// records, tool results and the synthetic `<local-command-stdout>` / interrupt markers.
pub fn session_title(head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let mut summary: Option<String> = None;
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if record["isSidechain"] == true {
            continue;
        }
        if record["type"] == "summary"
            && summary.is_none()
            && let Some(s) = record["summary"].as_str().filter(|s| !s.trim().is_empty())
        {
            summary = Some(s.to_owned());
            continue;
        }
        if record["type"] != "user" {
            continue;
        }
        let Some(prompt) = first_user_text(&record["message"]["content"]) else {
            continue;
        };
        if prompt.starts_with('<') || prompt.starts_with("[Request interrupted") {
            continue;
        }
        let title = summary.unwrap_or_else(|| prompt.lines().next().unwrap_or("").to_owned());
        return Some(title.chars().take(120).collect());
    }
    summary.map(|s| s.chars().take(120).collect())
}

fn first_user_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(blocks) => blocks
            .iter()
            .find(|b| b["type"] == "text")
            .and_then(|b| b["text"].as_str())
            .map(str::to_owned),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_cwd_like_claude_code() {
        assert_eq!(encode_cwd("/tmp/aio-probe"), "-tmp-aio-probe");
        assert_eq!(encode_cwd("/home/gcy/.aio/worktrees/x.y"), "-home-gcy--aio-worktrees-x-y");
        assert_eq!(encode_cwd("/data/data"), "-data-data");
    }

    #[test]
    fn session_title_skips_sidechain_tool_results_and_markers_preferring_summary() {
        let head = concat!(
            r#"{"type":"summary","summary":"Fix login bug","leafUuid":"x"}"#, "\n",
            r#"{"type":"user","isSidechain":true,"message":{"content":"subagent prompt"}}"#, "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"x"}]}}"#, "\n",
            r#"{"type":"user","message":{"content":"<local-command-stdout>Set model</local-command-stdout>"}}"#, "\n",
            r#"{"type":"user","message":{"content":"Please fix\nthe login flow"}}"#, "\n",
        );
        assert_eq!(session_title(head.as_bytes()).as_deref(), Some("Fix login bug"));

        let head = r#"{"type":"user","message":{"content":[{"type":"text","text":"[Request interrupted by user]"}]}}
{"type":"user","message":{"content":[{"type":"text","text":"Real prompt"}]}}"#;
        assert_eq!(session_title(head.as_bytes()).as_deref(), Some("Real prompt"));

        let head = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}}"#;
        assert_eq!(session_title(head.as_bytes()), None);
    }

    #[test]
    fn mcp_summaries_hide_credentials() {
        let config = json!({"local":{"command":"npx","args":["--token","secret"]},"remote":{"type":"http","url":"https://x/?token=secret"},"sse":{"type":"sse","url":"https://y"}});
        let mut report = AgentReport::default();
        append_servers(&config, "test", &mut report);
        assert_eq!(report.servers.len(), 3);
        assert_eq!(report.servers[0].transport, "stdio");
        assert_eq!(report.servers[1].transport, "HTTP");
        assert_eq!(report.servers[2].transport, "HTTP");
        assert!(!format!("{report:?}").contains("secret"));
    }
}
