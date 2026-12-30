//! AIO Bot Workspace & Session Index Formatters:
//! - Builds compact L0 workspace/session indexes returned by the `aio_list_workspaces` MCP tool
//!   and WeChat `状态` shortcut.
//! - Reads L1 summaries (reusing `session_ref_summaries` cache) and L2 raw recent turns on demand
//!   for `aio_inspect_session`.
//! - Provides UTF-8 safe excerpt helpers for mobile WeChat previews.

use std::collections::HashMap;

use serde::Deserialize;

use crate::handoff::CachedSessionSummary;
use crate::models::{NoticeLevel, ProjectRecord, SessionStatus, SessionViewSnapshot, TimelineItem};

/// Replies shorter than or equal to this Unicode scalar count are forwarded straight to WeChat
/// with zero extra LLM summarization latency.
pub const WECHAT_DIRECT_REPLY_THRESHOLD: usize = 600;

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

/// Builds the ultra-compact L0 workspace index injected into every Orchestrator prompt.
/// Gives the Bot global visibility over projects, recent sessions, statuses, and pending approvals
/// while keeping token overhead tiny (< ~1.5K chars).
pub fn build_l0_workspace_index<S: std::borrow::Borrow<SessionViewSnapshot>>(
    projects: &[ProjectRecord],
    sessions: &[S],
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
        .map(std::borrow::Borrow::borrow)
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
                .find_map(|i| match i.as_ref() {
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
                .find_map(|i| match i.as_ref() {
                    TimelineItem::AssistantMessage { text, .. } if !text.trim().is_empty() => {
                        Some(compact_excerpt(text, 76))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| "无".to_owned());

            out.push_str(&format!(
                "- id={} | project={} (project_id={}) | title={} | agent={} | status={:?}{focus}\n  last_user: {}\n  last_reply: {}\n",
                snap.record.id,
                proj,
                snap.record.project_id,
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
            let last = snap.timeline.iter().rev().find_map(|item| match item.as_ref() {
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
                match item.as_ref() {
                    TimelineItem::ToolCall(tc) if tc.is_failed() => {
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

fn collect_clean_turns<T: AsRef<TimelineItem>>(
    timeline: &[T],
    max_items: usize,
    per_item_chars: usize,
) -> Vec<String> {
    let mut picked: Vec<String> = timeline
        .iter()
        .rev()
        .filter_map(|item| match item.as_ref() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use aio_agent::AgentKind;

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
                role_id: None,
                parent_iteration_session_id: None,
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
                std::sync::Arc::new(TimelineItem::UserMessage {
                    id: "u1".into(),
                    text: "帮我查下为什么选中中文会闪退".into(),
                    image_paths: Vec::new(),
                    vault_refs: Vec::new(),
                }),
                std::sync::Arc::new(TimelineItem::AssistantMessage {
                    id: "a1".into(),
                    text: "根因是 rope.slice(end - 1..end) 落在多字节 UTF-8 字符中间。".into(),
                    agent_kind: Some(AgentKind::Agy),
                }),
            ]),
            timeline_revision: 1,
            pending_permissions: Vec::new(),
            queued_prompts: Vec::new(),
            connected: false,
            generation_speed: crate::models::GenerationSpeed::default(),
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
