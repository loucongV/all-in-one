//! Command parser, approval formatter, and UTF-8-safe WeChat message chunking for
//! remote control channels. Kept pure and UI-agnostic so future channels (WeCom, Feishu,
//! Telegram) can reuse the exact same routing grammar.

use aio_agent::{AgentKind, PermissionRequest};

/// Default per-message character budget for WeChat replies to avoid platform truncation.
pub const WECHAT_MAX_REPLY_CHARS: usize = 1600;

/// Parsed remote user command from an incoming IM message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteCommand {
    Help,
    ListProjects,
    UseProject(String),
    ListSessions,
    UseSession(String),
    NewSession(Option<String>),
    SwitchAgent(AgentKind),
    Status,
    Stop,
    /// User chose a 1-based option index while an approval prompt is pending.
    ApproveIndex(usize),
    /// User replied "允许" / "yes" to pick the first allow option.
    ApproveAllow,
    /// User replied "拒绝" / "no" to pick the deny option.
    ApproveDeny,
    /// Normal natural-language instruction forwarded to the bound Agent session.
    Prompt(String),
}

/// Parses an incoming remote message into a typed [`RemoteCommand`].
/// Approval shortcuts (`1`..`9`, `允许`, `拒绝`) only activate when `has_pending_permission` is
/// `true` so normal numeric prompts are never misrouted.
pub fn parse_remote_command(raw: &str, has_pending_permission: bool) -> RemoteCommand {
    let text = raw.trim();
    if text.is_empty() {
        return RemoteCommand::Help;
    }

    if has_pending_permission {
        if let Ok(num) = text.parse::<usize>()
            && (1..=9).contains(&num)
        {
            return RemoteCommand::ApproveIndex(num - 1);
        }
        let lower = text.to_ascii_lowercase();
        if matches!(lower.as_str(), "y" | "yes" | "ok" | "allow")
            || matches!(text, "允许" | "同意" | "放行" | "确认")
        {
            return RemoteCommand::ApproveAllow;
        }
        if matches!(lower.as_str(), "n" | "no" | "deny" | "reject")
            || matches!(text, "拒绝" | "不同意" | "取消")
        {
            return RemoteCommand::ApproveDeny;
        }
    }

    if text == "帮助" {
        return RemoteCommand::Help;
    }

    if let Some(rest) = text.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or_default().to_ascii_lowercase();
        let arg = parts.next().map(str::trim).unwrap_or_default();
        match cmd.as_str() {
            "help" | "h" => return RemoteCommand::Help,
            "projects" | "p" => return RemoteCommand::ListProjects,
            "use" if !arg.is_empty() => return RemoteCommand::UseProject(arg.to_owned()),
            "sessions" | "s" => return RemoteCommand::ListSessions,
            "session" if !arg.is_empty() => return RemoteCommand::UseSession(arg.to_owned()),
            "new" => {
                let title = (!arg.is_empty()).then(|| arg.to_owned());
                return RemoteCommand::NewSession(title);
            }
            "agent" => {
                if let Some(kind) = parse_agent_kind(arg) {
                    return RemoteCommand::SwitchAgent(kind);
                }
            }
            "status" => return RemoteCommand::Status,
            "stop" | "cancel" => return RemoteCommand::Stop,
            _ => {}
        }
    }

    RemoteCommand::Prompt(text.to_owned())
}

fn parse_agent_kind(raw: &str) -> Option<AgentKind> {
    let lower = raw.trim().to_ascii_lowercase();
    AgentKind::ALL
        .into_iter()
        .find(|kind| kind.id() == lower || kind.name().to_ascii_lowercase() == lower)
}

/// Formats a pending Agent permission request into a concise WeChat message with 1-based choices.
pub fn format_permission_prompt(session_title: &str, req: &PermissionRequest) -> String {
    let mut out = String::new();
    out.push_str(&format!("⚠️ 需要审批（{session_title}）\n"));
    let heading = req
        .tool_call
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(req.tool_call.name.as_str());
    out.push_str(heading);
    out.push('\n');
    if let Some(raw_input) = &req.tool_call.raw_input {
        let detail = match raw_input.as_str() {
            Some(s) => s.to_owned(),
            None => raw_input.to_string(),
        };
        let trimmed = detail.trim();
        if !trimmed.is_empty() && trimmed != "{}" && trimmed != "null" {
            let preview: String = trimmed.chars().take(400).collect();
            out.push_str(&preview);
            if trimmed.chars().count() > 400 {
                out.push('…');
            }
            out.push('\n');
        }
    }
    out.push_str("\n请回复数字选择：\n");
    for (idx, opt) in req.options.iter().enumerate() {
        out.push_str(&format!("{}. {}\n", idx + 1, opt.name));
    }
    out.trim_end().to_owned()
}

/// Builds the concise help card returned for `/help`.
pub fn format_remote_help() -> String {
    concat!(
        "AIO 微信远程控制指令：\n",
        "• 直接发文字：向当前绑定会话发送任务\n",
        "• /projects：查看工作区项目列表\n",
        "• /use <编号或名称>：切换当前项目\n",
        "• /sessions：查看当前项目会话列表\n",
        "• /session <编号>：切换到指定会话\n",
        "• /new [标题]：在当前项目新建会话\n",
        "• /agent agy|codex：切换当前会话智能体\n",
        "• /status：查看当前绑定状态\n",
        "• /stop：中止当前正在执行的任务\n",
        "• 遇到审批提示时，直接回复 1/2/3 或 允许/拒绝"
    )
    .to_owned()
}

/// Splits long replies into WeChat-friendly chunks (by Unicode scalar count, never slicing mid-char),
/// preferring paragraph/newline boundaries when possible.
pub fn split_wechat_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let limit = max_chars.max(64);
    let mut chunks = Vec::new();
    let mut remaining = trimmed;

    while !remaining.is_empty() {
        let total_chars = remaining.chars().count();
        if total_chars <= limit {
            chunks.push(remaining.to_owned());
            break;
        }

        // Find the byte offset of the `limit`-th char.
        let hard_byte = remaining
            .char_indices()
            .nth(limit)
            .map(|(idx, _)| idx)
            .unwrap_or(remaining.len());
        let window = &remaining[..hard_byte];

        // Prefer splitting at a newline in the latter half of the window to preserve formatting.
        let split_byte = window
            .rfind('\n')
            .filter(|&pos| window[..pos].chars().count() >= limit / 2)
            .unwrap_or(hard_byte);

        let part = remaining[..split_byte].trim_end();
        if !part.is_empty() {
            chunks.push(part.to_owned());
        }
        remaining = remaining[split_byte..].trim_start_matches('\n');
    }

    chunks
}

/// Masks middle characters of a WeChat iLink user ID for safe UI display.
pub fn mask_user_id(id: &str) -> String {
    let trimmed = id.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return trimmed.to_owned();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_agent::{PermissionOption, RpcId};

    #[test]
    fn parses_slash_commands_and_approval_shortcuts_cleanly() {
        assert_eq!(parse_remote_command("/projects", false), RemoteCommand::ListProjects);
        assert_eq!(
            parse_remote_command("/use 2", false),
            RemoteCommand::UseProject("2".into())
        );
        assert_eq!(
            parse_remote_command("/new 修复登录", false),
            RemoteCommand::NewSession(Some("修复登录".into()))
        );
        assert_eq!(
            parse_remote_command("/agent codex", false),
            RemoteCommand::SwitchAgent(AgentKind::Codex)
        );
        assert_eq!(parse_remote_command("/stop", false), RemoteCommand::Stop);

        // Numeric replies only trigger approval when a permission prompt is pending.
        assert_eq!(
            parse_remote_command("1", false),
            RemoteCommand::Prompt("1".into())
        );
        assert_eq!(
            parse_remote_command("1", true),
            RemoteCommand::ApproveIndex(0)
        );
        assert_eq!(parse_remote_command("允许", true), RemoteCommand::ApproveAllow);
        assert_eq!(parse_remote_command("拒绝", true), RemoteCommand::ApproveDeny);
    }

    #[test]
    fn splits_long_chinese_text_without_panicking_or_losing_content() {
        let para = "这是一段很长的中文回复内容，包含代码分析与修复步骤。\n".repeat(40);
        let chunks = split_wechat_chunks(&para, 120);
        assert!(chunks.len() > 2);
        for chunk in &chunks {
            assert!(chunk.chars().count() <= 120);
        }
    }

    #[test]
    fn formats_permission_prompt_with_numbered_options() {
        let req = PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: "sess1".into(),
            tool_call: aio_agent::ToolCallState {
                tool_call_id: "tc1".into(),
                name: "commandExecution".into(),
                kind: None,
                title: Some("执行命令 git status".into()),
                status: "pending".into(),
                locations: Vec::new(),
                raw_input: Some(serde_json::json!("git status --short")),
                raw_output: None,
                diff_preview: None,
            },
            options: vec![
                PermissionOption {
                    option_id: "allow".into(),
                    name: "允许一次".into(),
                    kind: Some("allow_once".into()),
                },
                PermissionOption {
                    option_id: "reject".into(),
                    name: "拒绝".into(),
                    kind: Some("reject_once".into()),
                },
            ],
        };
        let rendered = format_permission_prompt("修复闪退", &req);
        assert!(rendered.contains("1. 允许一次"));
        assert!(rendered.contains("2. 拒绝"));
        assert!(rendered.contains("git status --short"));
    }
}
