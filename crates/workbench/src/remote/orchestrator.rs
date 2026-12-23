//! AIO Chief-of-Staff Orchestrator Bot:
//! - Builds compact L0 workspace/session indexes so the Bot understands all projects, sessions,
//!   running states, and pending permissions without blowing up context.
//! - Reads L1 summaries (reusing `session_ref_summaries` cache) and L2 raw recent turns on demand.
//! - Parses strict JSON action plans emitted by the Orchestrator model so side effects are
//!   validated and executed exclusively by Rust (`WorkbenchService`).
//! - Summarizes long child-session replies into mobile-friendly WeChat briefs.

use std::collections::HashMap;

use aio_agent::AgentKind;
use serde::{Deserialize, Serialize};

use crate::handoff::CachedSessionSummary;
use crate::models::{NoticeLevel, ProjectRecord, SessionStatus, SessionViewSnapshot, TimelineItem};

/// Replies shorter than or equal to this Unicode scalar count are forwarded straight to WeChat
/// with zero extra LLM summarization latency.
pub const WECHAT_DIRECT_REPLY_THRESHOLD: usize = 600;

/// Maximum number of recent Bot ↔ User turns kept in the Orchestrator's rolling memory.
pub const MAX_BOT_MEMORY_TURNS: usize = 8;

/// Operating mode for the WeChat remote bridge.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RemoteControlMode {
    /// Natural-language / voice Chief-of-Staff Bot coordinating all projects & sessions.
    #[default]
    Orchestrator,
    /// Direct passthrough to the active bound session with zero Orchestrator hop.
    DirectSession,
}

impl RemoteControlMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Orchestrator => "总控 Bot",
            Self::DirectSession => "直通会话",
        }
    }
}

/// Depth requested when the Orchestrator inspects a specific session's chat history.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InspectDetailLevel {
    /// L1: cached AI summary or clean multi-turn text digest.
    #[default]
    Summary,
    /// L2: recent raw assistant replies + tool error tails.
    RawRecent,
    /// Send the full latest assistant reply verbatim.
    FullLastReply,
}

/// Rolling memory turn between the user (via WeChat) and the AIO Orchestrator Bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotMemoryTurn {
    pub is_user: bool,
    pub text: String,
}

/// Structured JSON envelope emitted by the Orchestrator model.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct OrchestratorPlan {
    #[serde(default)]
    pub reply: Option<String>,
    #[serde(default)]
    pub actions: Vec<BotAction>,
}

/// Closed set of whitelisted actions the Orchestrator Bot may request.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BotAction {
    /// Pure conversational reply (status overview, clarification, confirmation question).
    Reply { message: String },
    /// Read L1 summary or L2 raw turns of a session and answer a follow-up question about it.
    InspectSession {
        session_id: String,
        #[serde(default)]
        detail_level: InspectDetailLevel,
        #[serde(default)]
        question: Option<String>,
    },
    /// Inspect uncommitted Git changes in a project or session worktree.
    CheckDiff {
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    /// Send a task/follow-up instruction to an existing session.
    DispatchPrompt {
        session_id: String,
        prompt: String,
        #[serde(default)]
        ack: Option<String>,
    },
    /// Create a new session in a project and optionally send an initial prompt.
    CreateSession {
        project_id: String,
        #[serde(default)]
        agent: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        prompt: Option<String>,
        #[serde(default)]
        ack: Option<String>,
    },
    /// Switch the Agent backend (`agy` / `codex`) on an existing session.
    SwitchAgent { session_id: String, agent: String },
    /// Resolve a pending permission request on a session (`allow`, `deny`, or 1-based option index).
    ResolvePermission {
        session_id: String,
        decision: String,
    },
    /// Stop / cancel an in-flight turn on a session.
    StopSession { session_id: String },
    /// Switch between Orchestrator mode and DirectSession mode.
    SetMode {
        mode: RemoteControlMode,
        #[serde(default)]
        session_id: Option<String>,
    },
}

/// Builds the ultra-compact L0 workspace index injected into every Orchestrator prompt.
/// Gives the Bot global visibility over projects, recent sessions, statuses, and pending approvals
/// while keeping token overhead tiny (< ~1.5K chars).
pub fn build_l0_workspace_index(
    projects: &[ProjectRecord],
    sessions: &[SessionViewSnapshot],
    focus_project_id: Option<&str>,
    focus_session_id: Option<&str>,
) -> String {
    let project_names: HashMap<&str, &str> = projects
        .iter()
        .map(|p| (p.id.as_str(), p.name.as_str()))
        .collect();

    let mut out = String::new();
    out.push_str("## Projects\n");
    if projects.is_empty() {
        out.push_str("(无项目)\n");
    } else {
        for p in projects {
            let focus = if focus_project_id == Some(p.id.as_str()) {
                " [当前焦点项目]"
            } else {
                ""
            };
            out.push_str(&format!(
                "- id={} | name={} | env={}{focus}\n",
                p.id,
                p.name,
                p.env.label()
            ));
        }
    }

    out.push_str("\n## Recent Active Sessions\n");
    let mut active: Vec<&SessionViewSnapshot> = sessions
        .iter()
        .filter(|s| !s.record.archived && project_names.contains_key(s.record.project_id.as_str()))
        .collect();
    active.sort_by(|a, b| {
        let a_prio = !a.pending_permissions.is_empty()
            || matches!(
                a.record.status,
                SessionStatus::Running | SessionStatus::WaitingPermission
            );
        let b_prio = !b.pending_permissions.is_empty()
            || matches!(
                b.record.status,
                SessionStatus::Running | SessionStatus::WaitingPermission
            );
        b_prio
            .cmp(&a_prio)
            .then_with(|| b.record.updated_at.cmp(&a.record.updated_at))
    });

    if active.is_empty() {
        out.push_str("(暂无活跃会话)\n");
    } else {
        for snap in active.into_iter().take(15) {
            let proj = project_names
                .get(snap.record.project_id.as_str())
                .copied()
                .unwrap_or("未知项目");
            let focus = if focus_session_id == Some(snap.record.id.as_str()) {
                " [当前焦点会话]"
            } else {
                ""
            };
            let last_u = snap
                .timeline
                .iter()
                .rev()
                .find_map(|i| match i {
                    TimelineItem::UserMessage { text, .. } if !text.trim().is_empty() => {
                        Some(compact_excerpt(text, 56))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "无".to_owned());
            let last_a = snap
                .timeline
                .iter()
                .rev()
                .find_map(|i| match i {
                    TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                        Some(compact_excerpt(text, 76))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "无".to_owned());

            out.push_str(&format!(
                "- id={} | project={} | title={} | agent={} | status={:?}{focus}\n  last_user: {}\n  last_reply: {}\n",
                snap.record.id,
                proj,
                snap.record.title,
                snap.record.agent_kind.id(),
                snap.record.status,
                last_u,
                last_a,
            ));
            if let Some(req) = snap.pending_permissions.first() {
                let title = req
                    .tool_call
                    .title
                    .as_deref()
                    .unwrap_or(req.tool_call.name.as_str());
                let opts: Vec<String> = req
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, o)| format!("{}.{}", i + 1, o.name))
                    .collect();
                out.push_str(&format!(
                    "  PENDING_PERMISSION: {} [选项: {}]\n",
                    compact_excerpt(title, 80),
                    opts.join(" / ")
                ));
            }
        }
    }
    out
}

/// Extracts L1 (cached summary / clean recent turns) or L2 (raw recent assistant replies + tool
/// errors) content for a single session on demand.
pub fn extract_session_content_for_bot(
    snap: &SessionViewSnapshot,
    project_name: &str,
    detail: InspectDetailLevel,
    cached_summary: Option<&CachedSessionSummary>,
) -> String {
    let header = format!(
        "会话「{}」（项目：{} · 智能体：{} · 状态：{:?}）\n",
        snap.record.title,
        project_name,
        snap.record.agent_kind.name(),
        snap.record.status
    );

    match detail {
        InspectDetailLevel::FullLastReply => {
            let last = snap.timeline.iter().rev().find_map(|item| match item {
                TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                    Some(text.trim().to_owned())
                }
                _ => None,
            });
            match last {
                Some(reply) => format!("【{project_name} · {}】\n{reply}", snap.record.title),
                None => format!("{header}暂无 AI 回复内容。"),
            }
        }
        InspectDetailLevel::Summary => {
            if let Some(cached) = cached_summary
                && cached.timeline_len == snap.timeline.len()
                && !cached.summary.trim().is_empty()
            {
                return format!("{header}[已提炼摘要]\n{}", cached.summary.trim());
            }
            let turns = collect_clean_turns(&snap.timeline, 6, 260);
            if turns.is_empty() {
                format!("{header}该会话暂无对话记录。")
            } else {
                format!("{header}[近期对话]\n{}", turns.join("\n"))
            }
        }
        InspectDetailLevel::RawRecent => {
            let mut lines = collect_clean_turns(&snap.timeline, 4, 520);
            let mut errors = Vec::new();
            for item in snap.timeline.iter().rev().take(20) {
                match item {
                    TimelineItem::ToolCall(tc)
                        if tc.status.eq_ignore_ascii_case("failed")
                            || tc.status.eq_ignore_ascii_case("error") =>
                    {
                        let title = tc.title.as_deref().unwrap_or(tc.name.as_str());
                        let tail = tc
                            .raw_output
                            .as_deref()
                            .map(|o| compact_excerpt(o, 220))
                            .unwrap_or_default();
                        errors.push(format!("[工具失败] {title}: {tail}"));
                    }
                    TimelineItem::SystemNotice {
                        level: NoticeLevel::Error,
                        message,
                    } => {
                        errors.push(format!("[系统错误] {}", compact_excerpt(message, 220)));
                    }
                    _ => {}
                }
                if errors.len() >= 3 {
                    break;
                }
            }
            errors.reverse();
            lines.extend(errors);
            if lines.is_empty() {
                format!("{header}暂无详细记录。")
            } else {
                format!("{header}[详细片段]\n{}", lines.join("\n"))
            }
        }
    }
}

fn collect_clean_turns(
    timeline: &[TimelineItem],
    max_items: usize,
    per_item_chars: usize,
) -> Vec<String> {
    let mut picked: Vec<String> = timeline
        .iter()
        .rev()
        .filter_map(|item| match item {
            TimelineItem::UserMessage { text, .. } if !text.trim().is_empty() => {
                Some(format!("用户: {}", compact_excerpt(text, per_item_chars)))
            }
            TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                Some(format!("AI: {}", compact_excerpt(text, per_item_chars)))
            }
            _ => None,
        })
        .take(max_items)
        .collect();
    picked.reverse();
    picked
}

/// Builds the system + context prompt sent to the Orchestrator model for a single turn.
pub fn build_orchestrator_prompt(
    l0_index: &str,
    memory: &[BotMemoryTurn],
    user_message: &str,
    is_voice: bool,
    bot_workspace_cwd: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str(concat!(
        "你是 All-in-One (AIO) 的全局总助 Bot。你负责理解用户在桌面端或手机微信发来的语音/文字意图，",
        "既可以维护自己的个人记录空间，也可以调度底下的多个项目与 AI 会话。\n",
    ));
    if let Some(ws) = bot_workspace_cwd.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!(
            concat!(
                "\n## 你的默认专属空间\n",
                "- 当前工作目录：`{ws}`\n",
                "- 预置文件：`MEMORY.md`（长期记忆/偏好）、`NOTES.md`（随手记/待办/纪要）、`scratch/`（草稿与整理文档）。\n",
                "- 当用户让你「记一下 / 写备忘 / 建待办 / 写文档 / 整理记录 / 查之前记了什么」时，",
                "你可以直接调用文件读写工具维护该空间内的 Markdown 文件（严禁写入明文密码、Token 或私钥），",
                "完成后在回复中简洁告知写入或读取的文件与要点。\n",
                "- 切勿直接用工具修改下方其他代码项目的源码；需要操作代码项目时，请通过 JSON action 调度对应项目会话。\n",
            ),
            ws = ws
        ));
    }
    out.push_str(concat!(
        "\n## 跨项目调度规则\n",
        "1. 当需要查询代码项目会话详情、派发任务、新建会话、看 Git 改动或处理审批时，输出严格合法的 JSON 对象，由 AIO 客户端代为执行：\n",
        "   JSON 格式：{\"reply\": \"可选简短中文说明\", \"actions\": [ ... ]}\n",
        "2. 可用 action 类型：\n",
        "   - {\"action\":\"reply\",\"message\":\"直接回复用户（例如从索引中回答进度汇总、或反问澄清）\"}\n",
        "   - {\"action\":\"inspect_session\",\"session_id\":\"完整ID\",\"detail_level\":\"summary|raw_recent|full_last_reply\",\"question\":\"用户想了解的问题\"}\n",
        "   - {\"action\":\"check_diff\",\"project_id\":\"可选\",\"session_id\":\"可选\"}\n",
        "   - {\"action\":\"dispatch_prompt\",\"session_id\":\"完整ID\",\"prompt\":\"转交该会话执行的清晰指令\",\"ack\":\"可选简短确认语\"}\n",
        "   - {\"action\":\"create_session\",\"project_id\":\"完整ID\",\"agent\":\"agy或codex(可选)\",\"title\":\"简短标题(可选)\",\"prompt\":\"首条任务(可选)\",\"ack\":\"可选\"}\n",
        "   - {\"action\":\"switch_agent\",\"session_id\":\"完整ID\",\"agent\":\"agy或codex\"}\n",
        "   - {\"action\":\"resolve_permission\",\"session_id\":\"完整ID\",\"decision\":\"allow|deny|数字\"}\n",
        "   - {\"action\":\"stop_session\",\"session_id\":\"完整ID\"}\n",
        "   - {\"action\":\"set_mode\",\"mode\":\"orchestrator|direct_session\",\"session_id\":\"可选\"}\n",
        "3. 若用户问「现在跑着啥/有没有待审批」，直接基于下方索引回复即可，不要多余 action。\n",
        "4. 若仅在你的专属空间里读写笔记/备忘，完成读写后直接用中文简洁回复结果（或输出 {\"reply\":\"...\",\"actions\":[]}）。\n",
        "5. 若用户用「它/刚才那个/这个会话」指代代码会话，默认对应 [当前焦点会话]；若指代模糊，先简短确认，不要猜错。\n",
        "6. 回复保持精炼清晰、适合桌面与手机阅读。\n\n"
    ));

    out.push_str(l0_index);

    if !memory.is_empty() {
        out.push_str("\n## Recent Bot Chat\n");
        for turn in memory.iter().rev().take(6).rev() {
            let role = if turn.is_user { "用户" } else { "总控" };
            out.push_str(&format!("- {role}: {}\n", compact_excerpt(&turn.text, 160)));
        }
    }

    let source_tag = if is_voice {
        "用户最新语音转文字（注意可能存在同音错别字，请结合项目名语义理解）"
    } else {
        "用户最新消息"
    };
    out.push_str(&format!("\n## {source_tag}\n{user_message}\n"));
    out
}

/// Builds a concise mobile summarization prompt when a child session produces a long reply.
pub fn build_mobile_summary_prompt(
    project_name: &str,
    session_title: &str,
    raw_reply: &str,
) -> String {
    let clipped = compact_multiline(raw_reply, 6000);
    format!(
        "请把下面来自项目「{project_name}」会话「{session_title}」的 AI 回复，提炼成适合手机微信 5 秒扫读的中文要点摘要：\n\
         要求：\n\
         - 绝不调用任何工具，直接输出纯文本摘要。\n\
         - 控制在 4～7 行以内、总字数不超过 320 字。\n\
         - 优先保留：核心结论、修改了哪些文件/关键报错、是否需要用户下一步决策。\n\
         - 不要堆砌大段代码和 Markdown 标题符号。\n\n\
         原文：\n{clipped}"
    )
}

/// Builds a targeted Q&A prompt after L1/L2 session content has been loaded for `InspectSession`.
pub fn build_session_qa_prompt(session_content: &str, question: &str) -> String {
    format!(
        "请基于以下会话记录，用精炼的中文直接回答用户的追问（适合手机微信阅读，不超过 350 字，不调用工具）：\n\n\
         {session_content}\n\n\
         用户问题：{question}"
    )
}

/// Parses the Orchestrator model's output into an [`OrchestratorPlan`].
/// Tolerates markdown ```json fences and gracefully falls back to a plain-text `Reply`
/// if the model responded conversationally without JSON.
pub fn parse_orchestrator_plan(raw: &str) -> OrchestratorPlan {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return OrchestratorPlan {
            reply: Some("总控暂未返回有效响应，请重试。".to_owned()),
            actions: Vec::new(),
        };
    }

    if let Some(json_str) = extract_json_object(trimmed)
        && let Ok(plan) = serde_json::from_str::<OrchestratorPlan>(json_str)
        && (plan.reply.is_some() || !plan.actions.is_empty())
    {
        return plan;
    }

    OrchestratorPlan {
        reply: Some(trimmed.to_owned()),
        actions: Vec::new(),
    }
}

fn extract_json_object(text: &str) -> Option<&str> {
    let stripped = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```JSON"))
        .or_else(|| text.strip_prefix("```"))
        .map(str::trim)
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(text);

    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    (end >= start).then(|| &stripped[start..=end])
}

pub fn parse_agent_id(raw: &str) -> Option<AgentKind> {
    let lower = raw.trim().to_ascii_lowercase();
    AgentKind::ALL
        .into_iter()
        .find(|k| k.id() == lower || k.name().to_ascii_lowercase() == lower)
}

pub fn compact_excerpt(text: &str, max_chars: usize) -> String {
    let collapsed: String = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn compact_multiline(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}\n…(已截断)")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fenced_multi_action_orchestrator_json() {
        let raw = r#"```json
        {
          "reply": "好的，马上同时处理两件事：",
          "actions": [
            {"action": "create_session", "project_id": "proj-fin", "agent": "codex", "title": "对账排查", "prompt": "检查对账报错"},
            {"action": "check_diff", "project_id": "proj-aio"}
          ]
        }
        ```"#;
        let plan = parse_orchestrator_plan(raw);
        assert_eq!(plan.reply.as_deref(), Some("好的，马上同时处理两件事："));
        assert_eq!(plan.actions.len(), 2);
        assert!(matches!(
            &plan.actions[0],
            BotAction::CreateSession {
                project_id,
                agent: Some(ag),
                ..
            } if project_id == "proj-fin" && ag == "codex"
        ));
        assert!(matches!(
            &plan.actions[1],
            BotAction::CheckDiff {
                project_id: Some(pid),
                ..
            } if pid == "proj-aio"
        ));
    }

    #[test]
    fn falls_back_to_plain_reply_when_model_skips_json() {
        let plan = parse_orchestrator_plan("目前没有正在运行的会话。");
        assert_eq!(plan.reply.as_deref(), Some("目前没有正在运行的会话。"));
        assert!(plan.actions.is_empty());
    }

    #[test]
    fn extracts_l1_cached_summary_and_l2_raw_turns() {
        let snap = SessionViewSnapshot {
            record: crate::SessionRecord {
                id: "s1".into(),
                project_id: "p1".into(),
                title: "闪退排查".into(),
                agent_kind: AgentKind::Agy,
                native_session_id: None,
                cwd: "/repo".into(),
                worktree_branch: None,
                model_id: None,
                thought_level: None,
                mode_id: None,
                context_used: 0,
                context_size: 0,
                total_input_tokens: 0,
                total_output_tokens: 0,
                total_thought_tokens: 0,
                total_cached_tokens: 0,
                status: SessionStatus::Idle,
                last_error: None,
                pinned: false,
                archived: false,
                title_locked: false,
                created_at: "2026-12-23T00:00:00Z".into(),
                updated_at: "2026-12-23T00:00:00Z".into(),
            },
            config: Default::default(),
            commands: Vec::new(),
            timeline: std::sync::Arc::new(vec![
                TimelineItem::UserMessage {
                    id: "u1".into(),
                    text: "帮我查下为什么选中中文会闪退".into(),
                    image_paths: Vec::new(),
                    vault_refs: Vec::new(),
                },
                TimelineItem::AssistantMessage {
                    id: "a1".into(),
                    text: "根因是 rope.slice(end - 1..end) 落在多字节 UTF-8 字符中间。".into(),
                    agent_kind: Some(AgentKind::Agy),
                },
            ]),
            timeline_revision: 1,
            pending_permissions: Vec::new(),
            queued_prompts: Vec::new(),
            connected: false,
        };

        let cached = CachedSessionSummary {
            timeline_len: 2,
            summary: "已修复 UTF-8 切片闪退。".into(),
            updated_at: "2026-12-23T00:00:00Z".into(),
        };
        let l1 = extract_session_content_for_bot(
            &snap,
            "all-in-one",
            InspectDetailLevel::Summary,
            Some(&cached),
        );
        assert!(l1.contains("已修复 UTF-8 切片闪退"));

        let l2 = extract_session_content_for_bot(
            &snap,
            "all-in-one",
            InspectDetailLevel::RawRecent,
            Some(&cached),
        );
        assert!(l2.contains("rope.slice(end - 1..end)"));
    }
}
