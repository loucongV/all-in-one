//! Approval prompt formatter and UTF-8-safe WeChat message chunking.

#![allow(dead_code)]

use aio_agent::{AgentKind, PermissionRequest};

use super::orchestrator::RemoteControlMode;

/// Default per-message character budget for WeChat replies to avoid platform truncation.
pub const WECHAT_MAX_REPLY_CHARS: usize = 1600;

/// Tracks an interactive numbered list previously sent to WeChat so the user can reply
/// with a bare number (`1`, `2`, ...) instead of typing `/use 2` or `/session 3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingPickerKind {
    Project,
    Session,
    Model,
}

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
    ListModels,
    SetModel(String),
    ShowDiff,
    ShowLastReply,
    ShowFullLastReply,
    SetMode(RemoteControlMode),
    Status,
    Stop,
    /// User chose a 1-based option index while an approval prompt is pending.
    ApproveIndex(usize),
    /// User replied "允许" / "yes" to pick the first allow option.
    ApproveAllow,
    /// User replied "拒绝" / "no" to pick the deny option.
    ApproveDeny,
    /// User replied a bare number right after viewing a numbered project/session/model list.
    PickIndex(usize),
    /// One-shot cross-project dispatch: `@项目名 任务内容` or `#项目名 任务内容`.
    QuickProjectPrompt {
        project_query: String,
        prompt: String,
    },
    /// Normal natural-language instruction forwarded to the bound Agent session.
    Prompt(String),
}

/// Parses an incoming remote message into a typed [`RemoteCommand`].
/// Priority order:
/// 1. Active permission approval (`1`..`9`, `允许`, `拒绝`)
/// 2. Active numbered list picker (`1`..`20` right after `项目` / `会话` / `模型`)
/// 3. Mobile-friendly Chinese shortcuts & slash commands (`/p`, `/s`, `改动`, `最近`, etc.)
/// 4. One-shot cross-project prompt (`@项目名 任务` / `#项目名 任务`)
/// 5. Regular prompt sent to the bound session.
pub fn parse_remote_command(
    raw: &str,
    has_pending_permission: bool,
    has_pending_picker: bool,
) -> RemoteCommand {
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

    if has_pending_picker
        && let Ok(num) = text.parse::<usize>()
        && (1..=20).contains(&num)
    {
        return RemoteCommand::PickIndex(num - 1);
    }

    // Mobile-friendly Chinese bare shortcuts (no `/` or English keyboard needed)
    match text {
        "帮助" | "?" | "？" => return RemoteCommand::Help,
        "项目" | "项目列表" | "切项目" => return RemoteCommand::ListProjects,
        "会话" | "会话列表" | "切会话" => return RemoteCommand::ListSessions,
        "新建" | "新会话" => return RemoteCommand::NewSession(None),
        "模型" | "模型列表" | "切模型" => return RemoteCommand::ListModels,
        "改动" | "变更" | "diff" | "Diff" | "DIFF" => return RemoteCommand::ShowDiff,
        "最近" | "上次" | "摘要" | "最新" => return RemoteCommand::ShowLastReply,
        "看全文" | "全文" | "完整回复" => return RemoteCommand::ShowFullLastReply,
        "回总控" | "总控模式" | "总控" | "管家模式" => {
            return RemoteCommand::SetMode(RemoteControlMode::Orchestrator);
        }
        "专注模式" | "直通模式" | "直通会话" => {
            return RemoteCommand::SetMode(RemoteControlMode::DirectSession);
        }
        "状态" => return RemoteCommand::Status,
        "停止" | "中止" | "停" => return RemoteCommand::Stop,
        _ => {}
    }

    if let Some(arg) = strip_zh_prefix(text, &["切项目", "项目"]) {
        return RemoteCommand::UseProject(arg.to_owned());
    }
    if let Some(arg) = strip_zh_prefix(text, &["切会话", "会话"]) {
        return RemoteCommand::UseSession(arg.to_owned());
    }
    if let Some(arg) = strip_zh_prefix(text, &["新建会话", "新会话", "新建"]) {
        return RemoteCommand::NewSession(Some(arg.to_owned()));
    }
    if let Some(arg) = strip_zh_prefix(text, &["切模型", "换模型", "用模型", "模型"]) {
        return RemoteCommand::SetModel(arg.to_owned());
    }
    if let Some(arg) = strip_zh_prefix_compact(text, &["切智能体", "切换智能体", "切", "用"])
        && let Some(kind) = parse_agent_kind(arg)
    {
        return RemoteCommand::SwitchAgent(kind);
    }

    // One-shot cross-project dispatch: `@finance 查下日志` or `#all-in-one 跑下测试`
    if let Some(rest) = text.strip_prefix('@').or_else(|| text.strip_prefix('#')) {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let project_query = parts.next().map(str::trim).unwrap_or_default();
        let prompt = parts.next().map(str::trim).unwrap_or_default();
        if !project_query.is_empty() && !prompt.is_empty() {
            return RemoteCommand::QuickProjectPrompt {
                project_query: project_query.to_owned(),
                prompt: prompt.to_owned(),
            };
        }
    }

    if let Some(rest) = text.strip_prefix('/') {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let cmd = parts.next().unwrap_or_default().to_ascii_lowercase();
        let arg = parts.next().map(str::trim).unwrap_or_default();
        match cmd.as_str() {
            "help" | "h" => return RemoteCommand::Help,
            "projects" | "p" => {
                return if arg.is_empty() {
                    RemoteCommand::ListProjects
                } else {
                    RemoteCommand::UseProject(arg.to_owned())
                };
            }
            "use" if !arg.is_empty() => return RemoteCommand::UseProject(arg.to_owned()),
            "sessions" | "s" => {
                return if arg.is_empty() {
                    RemoteCommand::ListSessions
                } else {
                    RemoteCommand::UseSession(arg.to_owned())
                };
            }
            "session" if !arg.is_empty() => return RemoteCommand::UseSession(arg.to_owned()),
            "new" | "n" => {
                let title = (!arg.is_empty()).then(|| arg.to_owned());
                return RemoteCommand::NewSession(title);
            }
            "agent" | "a" => {
                if let Some(kind) = parse_agent_kind(arg) {
                    return RemoteCommand::SwitchAgent(kind);
                }
            }
            "model" | "models" | "m" => {
                return if arg.is_empty() {
                    RemoteCommand::ListModels
                } else {
                    RemoteCommand::SetModel(arg.to_owned())
                };
            }
            "diff" | "d" => return RemoteCommand::ShowDiff,
            "last" | "l" => return RemoteCommand::ShowLastReply,
            "full" => return RemoteCommand::ShowFullLastReply,
            "bot" => return RemoteCommand::SetMode(RemoteControlMode::Orchestrator),
            "direct" => return RemoteCommand::SetMode(RemoteControlMode::DirectSession),
            "status" | "st" => return RemoteCommand::Status,
            "stop" | "cancel" | "x" => return RemoteCommand::Stop,
            _ => {}
        }
    }

    RemoteCommand::Prompt(text.to_owned())
}

/// Strips a Chinese command prefix requiring whitespace separation before the argument
/// (prevents misclassifying regular sentences like `"项目怎么部署"` as `UseProject`).
fn strip_zh_prefix<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    for prefix in prefixes {
        if let Some(rest) = text.strip_prefix(prefix)
            && rest.starts_with(char::is_whitespace)
        {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

/// Strips a short prefix allowing optional whitespace (used strictly with exact closed-set
/// targets like `AgentKind`, e.g. `"切codex"`, `"切 agy"`, `"用agy"`).
fn strip_zh_prefix_compact<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    for prefix in prefixes {
        if let Some(rest) = text.strip_prefix(prefix) {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

fn parse_agent_kind(raw: &str) -> Option<AgentKind> {
    let lower = raw.trim().to_ascii_lowercase();
    AgentKind::ALL
        .into_iter()
        .find(|kind| kind.id() == lower || kind.name().to_ascii_lowercase() == lower)
}

/// Formats a pending Agent permission request into a concise WeChat message with 1-based choices
/// and an optional monotonic approval code (`#1`, `#2`, ...) for disambiguating concurrent requests.
pub fn format_permission_prompt_with_code(
    approval_code: Option<u64>,
    session_title: &str,
    req: &PermissionRequest,
) -> String {
    let mut out = String::new();
    match approval_code {
        Some(code) => out.push_str(&format!("⚠️ 需要审批 #{code}（{session_title}）\n")),
        None => out.push_str(&format!("⚠️ 需要审批（{session_title}）\n")),
    }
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
    if let Some(code) = approval_code {
        out.push_str(&format!(
            "\n可直接回复「#{code} 允许」「#{code} 拒绝」或「#{code} 1」（仅 1 条待审批时可省去编号）"
        ));
    }
    out.trim_end().to_owned()
}

/// Formats a pending Agent permission request into a concise WeChat message with 1-based choices.
pub fn format_permission_prompt(session_title: &str, req: &PermissionRequest) -> String {
    format_permission_prompt_with_code(None, session_title, req)
}

/// Builds the concise mobile-first help card returned for `帮助` / `/help`.
pub fn format_remote_help() -> String {
    concat!(
        "AIO 微信总控管家 Bot 使用指南：\n\n",
        "【直接说话 / 发语音】\n",
        "• 「帮我看下几个项目都在跑啥」\n",
        "• 「给 finance 用 Codex 新开会话查下报错」\n",
        "• 「刚才那个会话改了啥文件，总结给我」\n\n",
        "【免打字快捷词】\n",
        "• 项目 / 会话 / 模型：发列表后直接回数字秒切\n",
        "• @项目名 任务：跨项目一键派活\n",
        "• 改动 / 最近 / 看全文 / 状态 / 停止\n",
        "• 专注模式 / 回总控：切换直通单会话或总控 Bot\n",
        "• 审批时回复 1/2/3 或 允许/拒绝（语音高危操作自动二次确认）"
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
        assert_eq!(
            parse_remote_command("/projects", false, false),
            RemoteCommand::ListProjects
        );
        assert_eq!(
            parse_remote_command("/p 2", false, false),
            RemoteCommand::UseProject("2".into())
        );
        assert_eq!(
            parse_remote_command("/use 2", false, false),
            RemoteCommand::UseProject("2".into())
        );
        assert_eq!(
            parse_remote_command("/new 修复登录", false, false),
            RemoteCommand::NewSession(Some("修复登录".into()))
        );
        assert_eq!(
            parse_remote_command("/agent codex", false, false),
            RemoteCommand::SwitchAgent(AgentKind::Codex)
        );
        assert_eq!(parse_remote_command("/stop", false, false), RemoteCommand::Stop);

        // Mobile-first Chinese shortcuts & one-shot cross-project dispatch
        assert_eq!(parse_remote_command("项目", false, false), RemoteCommand::ListProjects);
        assert_eq!(parse_remote_command("会话", false, false), RemoteCommand::ListSessions);
        assert_eq!(parse_remote_command("改动", false, false), RemoteCommand::ShowDiff);
        assert_eq!(parse_remote_command("最近", false, false), RemoteCommand::ShowLastReply);
        assert_eq!(parse_remote_command("模型", false, false), RemoteCommand::ListModels);
        assert_eq!(
            parse_remote_command("切codex", false, false),
            RemoteCommand::SwitchAgent(AgentKind::Codex)
        );
        assert_eq!(
            parse_remote_command("用 agy", false, false),
            RemoteCommand::SwitchAgent(AgentKind::Agy)
        );
        assert_eq!(
            parse_remote_command("@finance 查下最近报错", false, false),
            RemoteCommand::QuickProjectPrompt {
                project_query: "finance".into(),
                prompt: "查下最近报错".into(),
            }
        );
        // Normal Chinese sentences starting with "项目" without space must stay regular prompts.
        assert_eq!(
            parse_remote_command("项目怎么部署", false, false),
            RemoteCommand::Prompt("项目怎么部署".into())
        );

        // Priority: Approval > Picker > Regular Prompt
        assert_eq!(
            parse_remote_command("1", false, false),
            RemoteCommand::Prompt("1".into())
        );
        assert_eq!(
            parse_remote_command("2", false, true),
            RemoteCommand::PickIndex(1)
        );
        assert_eq!(
            parse_remote_command("1", true, true),
            RemoteCommand::ApproveIndex(0)
        );
        assert_eq!(
            parse_remote_command("允许", true, false),
            RemoteCommand::ApproveAllow
        );
        assert_eq!(
            parse_remote_command("拒绝", true, false),
            RemoteCommand::ApproveDeny
        );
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
