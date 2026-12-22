//! Cross-agent conversation handoff & incremental context synchronization.
//!
//! Because Antigravity (ACP) and Codex (App-Server) maintain independent backend threads,
//! switching Agents inside the same session persists per-Agent `(native_session_id, synced_timeline_len)`
//! and deterministically synthesizes an incremental `<handoff_context>` block (full recent turns +
//! compact summaries of older turns + live Git worktree diff state) injected invisibly via
//! `spawn_send_prompt_masked` on the next user prompt.

use aio_agent::AgentKind;
use aio_platform::worktree::ChangedFile;
use serde::{Deserialize, Serialize};

use crate::models::TimelineItem;

const FULL_RECENT_TURNS: usize = 5;
const MAX_FULL_MSG_CHARS: usize = 3000;
const MAX_SUMMARY_CHARS: usize = 240;
const MAX_CHANGED_FILES: usize = 30;

/// Per-Agent backend thread progress tracked for each AIO session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentThreadState {
    pub native_session_id: Option<String>,
    /// Number of `TimelineItem` entries already seen by this Agent's backend thread.
    pub synced_timeline_len: usize,
}

#[derive(Debug)]
struct LogicalTurn {
    user_text: String,
    assistant_author: Option<AgentKind>,
    assistant_text: String,
    tool_summaries: Vec<String>,
}

fn collect_turns(timeline: &[TimelineItem], from_index: usize) -> Vec<LogicalTurn> {
    let start = from_index.min(timeline.len());
    let mut turns: Vec<LogicalTurn> = Vec::new();
    let mut current: Option<LogicalTurn> = None;

    for item in &timeline[start..] {
        match item {
            TimelineItem::UserMessage { text, vault_refs, .. } => {
                if let Some(prev) = current.take() {
                    turns.push(prev);
                }
                let mut combined = String::new();
                if !vault_refs.is_empty() {
                    combined.push_str(&format!("[已脱敏引用: {}] ", vault_refs.join(", ")));
                }
                combined.push_str(text.trim());
                current = Some(LogicalTurn {
                    user_text: combined,
                    assistant_author: None,
                    assistant_text: String::new(),
                    tool_summaries: Vec::new(),
                });
            }
            TimelineItem::AssistantMessage {
                text, agent_kind, ..
            } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let turn = current.get_or_insert_with(|| LogicalTurn {
                    user_text: String::new(),
                    assistant_author: *agent_kind,
                    assistant_text: String::new(),
                    tool_summaries: Vec::new(),
                });
                if turn.assistant_author.is_none() {
                    turn.assistant_author = *agent_kind;
                }
                if !turn.assistant_text.is_empty() {
                    turn.assistant_text.push_str("\n\n");
                }
                turn.assistant_text.push_str(trimmed);
            }
            TimelineItem::ToolCall(tc) => {
                if let Some(turn) = current.as_mut() {
                    let base = tc.title.as_deref().unwrap_or(&tc.name);
                    let label = if !tc.locations.is_empty() {
                        let paths: Vec<&str> = tc
                            .locations
                            .iter()
                            .map(|loc| loc.path.as_str())
                            .collect();
                        format!("{base} ({})", paths.join(", "))
                    } else {
                        base.to_owned()
                    };
                    let compact = single_line_truncate(&label, 120);
                    if !compact.is_empty()
                        && turn.tool_summaries.len() < 8
                        && !turn.tool_summaries.contains(&compact)
                    {
                        turn.tool_summaries.push(compact);
                    }
                }
            }
            TimelineItem::Thought { .. }
            | TimelineItem::Permission { .. }
            | TimelineItem::SystemNotice { .. }
            | TimelineItem::AgentSwitched { .. } => {}
        }
    }
    if let Some(last) = current {
        turns.push(last);
    }
    turns
        .into_iter()
        .filter(|t| !t.user_text.is_empty() || !t.assistant_text.is_empty())
        .collect()
}

/// Counts how many completed/partial conversational turns exist in `timeline[from_index..]`.
pub fn count_handoff_turns(timeline: &[TimelineItem], from_index: usize) -> usize {
    collect_turns(timeline, from_index).len()
}

/// Builds an incremental `<handoff_context>` wire block for `target_agent` covering
/// `timeline[from_index..]` plus live Git worktree state. Returns `None` when there is
/// no unsynced conversation history to hand off.
pub fn build_handoff_context(
    timeline: &[TimelineItem],
    from_index: usize,
    target_agent: AgentKind,
    worktree_branch: Option<&str>,
    changed_files: &[ChangedFile],
) -> Option<String> {
    let turns = collect_turns(timeline, from_index);
    if turns.is_empty() {
        return None;
    }

    let is_incremental = from_index > 0;
    let total = turns.len();
    let recent_start = total.saturating_sub(FULL_RECENT_TURNS);

    let mut out = String::new();
    out.push_str("<handoff_context>\n");
    if is_incremental {
        out.push_str(&format!(
            "你正在同一工作区中重新接管此会话（当前执行 Agent：{}）。以下是在你离开期间由其他 Agent 完成的 {total} 轮增量对话与当前代码状态，请直接承接上下文继续处理用户的最新指令，无需让用户重复描述。\n\n",
            target_agent.name()
        ));
    } else {
        out.push_str(&format!(
            "你正在同一工作区中接管此会话（当前执行 Agent：{}）。以下是前序由其他 Agent 完成的 {total} 轮对话历史与当前代码状态，请直接承接上下文继续处理用户的最新指令，无需让用户重复描述。\n\n",
            target_agent.name()
        ));
    }

    if recent_start > 0 {
        out.push_str("## 早期轮次摘要\n");
        for (idx, turn) in turns[..recent_start].iter().enumerate() {
            let n = idx + 1;
            let author = turn
                .assistant_author
                .map(|k| k.name())
                .unwrap_or("AI");
            let u = single_line_truncate(&turn.user_text, MAX_SUMMARY_CHARS);
            let a = single_line_truncate(&turn.assistant_text, MAX_SUMMARY_CHARS);
            out.push_str(&format!("- 第 {n} 轮 | 用户: {u}\n"));
            if !a.is_empty() {
                out.push_str(&format!("  {author} 结论: {a}\n"));
            }
            if !turn.tool_summaries.is_empty() {
                out.push_str(&format!("  涉及操作: {}\n", turn.tool_summaries.join("；")));
            }
        }
        out.push('\n');
    }

    out.push_str("## 最近对话详情\n");
    for (offset, turn) in turns[recent_start..].iter().enumerate() {
        let n = recent_start + offset + 1;
        let author = turn
            .assistant_author
            .map(|k| k.name())
            .unwrap_or("AI");
        out.push_str(&format!("### 第 {n} 轮\n"));
        if !turn.user_text.is_empty() {
            out.push_str(&format!(
                "**用户**：{}\n",
                truncate_chars(&turn.user_text, MAX_FULL_MSG_CHARS)
            ));
        }
        if !turn.tool_summaries.is_empty() {
            out.push_str(&format!(
                "**执行操作**：{}\n",
                turn.tool_summaries.join("；")
            ));
        }
        if !turn.assistant_text.is_empty() {
            out.push_str(&format!(
                "**{author}**：{}\n",
                truncate_chars(&turn.assistant_text, MAX_FULL_MSG_CHARS)
            ));
        }
        out.push('\n');
    }

    if worktree_branch.is_some() || !changed_files.is_empty() {
        out.push_str("## 当前工作区 Git 现场\n");
        if let Some(branch) = worktree_branch {
            out.push_str(&format!("- Worktree 分支: `{branch}`\n"));
        }
        if !changed_files.is_empty() {
            out.push_str(&format!("- 当前未提交变更（共 {} 个文件）：\n", changed_files.len()));
            for f in changed_files.iter().take(MAX_CHANGED_FILES) {
                out.push_str(&format!("  - `[{}]` {}\n", f.status, f.path));
            }
            if changed_files.len() > MAX_CHANGED_FILES {
                out.push_str(&format!(
                    "  - ... 以及其余 {} 个变更文件\n",
                    changed_files.len() - MAX_CHANGED_FILES
                ));
            }
        }
    }

    out.push_str("</handoff_context>");
    Some(out)
}

/// Optional prompt sent to the outgoing Agent when the user explicitly requests an AI-authored
/// handoff summary before switching Agents on a very long session.
pub fn build_handoff_summary_prompt(target_agent: AgentKind) -> String {
    format!(
        "我准备把当前会话交接给 {} 继续处理。请基于目前的对话与代码现状，用简洁的 Markdown 输出一份结构化交接备忘录（无需修改任何代码），包含：\n\
         1. 当前任务目标与已确认的设计决策\n\
         2. 已完成的改动与关键文件路径\n\
         3. 遇到的问题/约束与尚未完成的待办项\n\
         4. 下一步建议执行动作",
        target_agent.name()
    )
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let prefix: String = text.chars().take(max_chars).collect();
    format!("{prefix}…[已截断]")
}

fn single_line_truncate(text: &str, max_chars: usize) -> String {
    let collapsed = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    truncate_chars(&collapsed, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_msg(id: &str, text: &str) -> TimelineItem {
        TimelineItem::UserMessage {
            id: id.into(),
            text: text.into(),
            image_paths: Vec::new(),
            vault_refs: Vec::new(),
        }
    }

    fn asst_msg(id: &str, text: &str, kind: AgentKind) -> TimelineItem {
        TimelineItem::AssistantMessage {
            id: id.into(),
            text: text.into(),
            agent_kind: Some(kind),
        }
    }

    #[test]
    fn builds_full_and_incremental_handoff_with_git_state() {
        let mut timeline = Vec::new();
        for i in 1..=7 {
            timeline.push(user_msg(&format!("u{i}"), &format!("需求 {i}")));
            timeline.push(asst_msg(
                &format!("a{i}"),
                &format!("已完成方案 {i}"),
                AgentKind::Agy,
            ));
        }

        let changed = vec![ChangedFile {
            status: "M".into(),
            path: "src/service.rs".into(),
        }];

        // Cold handoff (from_index = 0): first 2 turns summarized, last 5 turns full
        let cold = build_handoff_context(
            &timeline,
            0,
            AgentKind::Codex,
            Some("feat/refactor"),
            &changed,
        )
        .expect("cold handoff");
        assert!(cold.contains("## 早期轮次摘要"));
        assert!(cold.contains("第 1 轮"));
        assert!(cold.contains("第 2 轮"));
        assert!(cold.contains("## 最近对话详情"));
        assert!(cold.contains("### 第 3 轮"));
        assert!(cold.contains("### 第 7 轮"));
        assert!(cold.contains("feat/refactor"));
        assert!(cold.contains("src/service.rs"));

        // Incremental handoff (from_index = 12, only turn 7 unsynced)
        let delta = build_handoff_context(
            &timeline,
            12,
            AgentKind::Agy,
            Some("feat/refactor"),
            &changed,
        )
        .expect("incremental handoff");
        assert!(delta.contains("增量对话"));
        assert!(!delta.contains("## 早期轮次摘要"));
        assert!(delta.contains("需求 7"));
        assert!(!delta.contains("需求 1"));

        // Nothing unsynced -> None
        assert!(
            build_handoff_context(&timeline, timeline.len(), AgentKind::Agy, None, &[]).is_none()
        );
    }
}
