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

pub const AUTO_SUMMARIZE_TURN_THRESHOLD_DEFAULT: usize = 8;
pub const AUTO_SUMMARIZE_TURN_THRESHOLD_MIN: usize = 1;
pub const AUTO_SUMMARIZE_TURN_THRESHOLD_MAX: usize = 50;

pub const fn clamp_handoff_threshold(turns: usize) -> usize {
    if turns < AUTO_SUMMARIZE_TURN_THRESHOLD_MIN {
        AUTO_SUMMARIZE_TURN_THRESHOLD_MIN
    } else if turns > AUTO_SUMMARIZE_TURN_THRESHOLD_MAX {
        AUTO_SUMMARIZE_TURN_THRESHOLD_MAX
    } else {
        turns
    }
}

const FULL_RECENT_TURNS: usize = 5;
const MAX_EARLY_HEAD_TURNS: usize = 2;
const MAX_EARLY_TAIL_TURNS: usize = 12;
const MAX_FULL_MSG_CHARS: usize = 3000;
const MAX_SUMMARY_CHARS: usize = 240;
const MAX_CHANGED_FILES: usize = 30;
const MAX_HANDOFF_TOTAL_CHARS: usize = 20_000;

/// User-configured policy controlling how cross-agent context handoff runs on in-place switch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffMode {
    /// Instant local handoff for <= configured threshold unsynced turns; automatically
    /// asks the outgoing Agent for a structured summary before switching when above threshold.
    #[default]
    Auto,
    /// Always switch immediately using bounded local context handoff without an extra AI turn.
    FastLocal,
    /// Always ask the outgoing Agent to summarize unsynced turns before switching.
    AlwaysSummarize,
}

impl HandoffMode {
    pub const ALL: [Self; 3] = [Self::Auto, Self::FastLocal, Self::AlwaysSummarize];

    pub const fn short_label_zh(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::FastLocal => "快速秒切",
            Self::AlwaysSummarize => "始终总结",
        }
    }

    pub fn description_zh(self, auto_turns: usize) -> String {
        let t = clamp_handoff_threshold(auto_turns);
        match self {
            Self::Auto => format!(
                "未同步超过 {t} 轮时自动先由当前 Agent 生成交接摘要再切换，{t} 轮以内快速秒切"
            ),
            Self::FastLocal => {
                "无论对话长短均直接秒切，按总字数预算自动拼接近期对话与代码现场".to_owned()
            }
            Self::AlwaysSummarize => {
                "只要存在未同步对话，切换前均自动由当前 Agent 先输出结构化交接摘要".to_owned()
            }
        }
    }

    pub const fn should_auto_summarize(self, unsynced_turns: usize, auto_turns: usize) -> bool {
        match self {
            Self::Auto => unsynced_turns > clamp_handoff_threshold(auto_turns),
            Self::FastLocal => false,
            Self::AlwaysSummarize => unsynced_turns > 0,
        }
    }
}

/// Per-Agent backend thread progress tracked for each AIO session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentThreadState {
    pub native_session_id: Option<String>,
    /// Number of `TimelineItem` entries already seen by this Agent's backend thread.
    pub synced_timeline_len: usize,
}

/// Cached AI-distilled summary of a session used when another session `@` mentions it.
/// Invalidated automatically whenever the referenced session's `timeline_len` changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSessionSummary {
    pub timeline_len: usize,
    pub summary: String,
    pub updated_at: String,
}

/// Read-only metadata snapshot of a non-archived session eligible for `@会话` completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMentionInfo {
    pub id: String,
    pub title: String,
    pub project_id: String,
    pub project_name: String,
    pub agent_kind: AgentKind,
    pub worktree_branch: Option<String>,
    pub turn_count: usize,
    pub pinned: bool,
    pub updated_at: String,
}

#[derive(Debug)]
struct LogicalTurn {
    user_text: String,
    assistant_author: Option<AgentKind>,
    assistant_text: String,
    tool_summaries: Vec<String>,
}

fn collect_turns(
    timeline: &[TimelineItem],
    from_index: usize,
    source_cwd: Option<&str>,
) -> Vec<LogicalTurn> {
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
                        let paths: Vec<String> = tc
                            .locations
                            .iter()
                            .map(|loc| relativize_tool_path(&loc.path, source_cwd))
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
/// Zero-allocation equivalent of `collect_turns(timeline, from_index, None).len()`.
pub fn count_handoff_turns(timeline: &[TimelineItem], from_index: usize) -> usize {
    let mut count = 0usize;
    let mut current_non_empty: Option<bool> = None;
    for item in timeline.iter().skip(from_index) {
        match item {
            TimelineItem::UserMessage {
                text, vault_refs, ..
            } => {
                if current_non_empty == Some(true) {
                    count += 1;
                }
                let has_user_content = !vault_refs.is_empty() || !text.trim().is_empty();
                current_non_empty = Some(has_user_content);
            }
            TimelineItem::AssistantMessage { text, .. } => {
                if !text.trim().is_empty() {
                    current_non_empty = Some(true);
                }
            }
            TimelineItem::ToolCall(_)
            | TimelineItem::Thought { .. }
            | TimelineItem::Permission { .. }
            | TimelineItem::SystemNotice { .. }
            | TimelineItem::AgentSwitched { .. } => {}
        }
    }
    if current_non_empty == Some(true) {
        count += 1;
    }
    count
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
    let turns = collect_turns(timeline, from_index, None);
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
        let early = &turns[..recent_start];
        let write_summary = |buf: &mut String, idx: usize, turn: &LogicalTurn| {
            let n = idx + 1;
            let author = turn.assistant_author.map(|k| k.name()).unwrap_or("AI");
            let u = single_line_truncate(&turn.user_text, MAX_SUMMARY_CHARS);
            let a = single_line_truncate(&turn.assistant_text, MAX_SUMMARY_CHARS);
            buf.push_str(&format!("- 第 {n} 轮 | 用户: {u}\n"));
            if !a.is_empty() {
                buf.push_str(&format!("  {author} 结论: {a}\n"));
            }
            if !turn.tool_summaries.is_empty() {
                buf.push_str(&format!("  涉及操作: {}\n", turn.tool_summaries.join("；")));
            }
        };
        if early.len() > MAX_EARLY_HEAD_TURNS + MAX_EARLY_TAIL_TURNS {
            let tail_start = early.len() - MAX_EARLY_TAIL_TURNS;
            let omitted = tail_start - MAX_EARLY_HEAD_TURNS;
            for (idx, turn) in early[..MAX_EARLY_HEAD_TURNS].iter().enumerate() {
                write_summary(&mut out, idx, turn);
            }
            out.push_str(&format!(
                "- …（中间省略 {omitted} 轮较早对话，请以最近轮次结论与下方代码现场为准）…\n"
            ));
            for (offset, turn) in early[tail_start..].iter().enumerate() {
                write_summary(&mut out, tail_start + offset, turn);
            }
        } else {
            for (idx, turn) in early.iter().enumerate() {
                write_summary(&mut out, idx, turn);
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

    if out.chars().count() > MAX_HANDOFF_TOTAL_CHARS {
        let trimmed = truncate_chars(&out, MAX_HANDOFF_TOTAL_CHARS);
        out = format!("{trimmed}\n");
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

/// Builds a `<referenced_session>` wire block when the user `@` mentions another session.
/// Uses `cached_summary` when available (AI-distilled for long sessions), otherwise falls back
/// to bounded deterministic tiered extraction emphasizing initial goals and final conclusions.
pub fn build_referenced_session_context(
    title: &str,
    project_name: &str,
    source_cwd: Option<&str>,
    timeline: &[TimelineItem],
    cached_summary: Option<&str>,
) -> Option<String> {
    let turns = collect_turns(timeline, 0, source_cwd);
    let summary_trimmed = cached_summary.map(str::trim).filter(|s| !s.is_empty());
    if turns.is_empty() && summary_trimmed.is_none() {
        return None;
    }

    let mut out = String::new();
    out.push_str("<referenced_session>\n");
    out.push_str(
        "注意：以下内容仅作为前序讨论与结论参考；所有文件读写与命令执行必须严格在当前会话的工作目录内进行。如原文出现其他 Worktree 或旧目录绝对路径，请忽略其目录前缀、仅操作当前工作区内的对应文件。\n",
    );
    out.push_str(&format!("- 引用会话: {title}\n"));
    if !project_name.trim().is_empty() {
        out.push_str(&format!("- 所属项目: {}\n", project_name.trim()));
    }
    out.push_str(&format!("- 对话轮数: {} 轮\n\n", turns.len()));

    if let Some(summary) = summary_trimmed {
        out.push_str("## AI 提炼结论与上下文摘要\n");
        out.push_str(&truncate_chars(summary, 12_000));
        out.push_str("\n</referenced_session>");
        return Some(out);
    }

    let total = turns.len();
    let recent_start = total.saturating_sub(FULL_RECENT_TURNS);
    if recent_start > 0 {
        out.push_str("## 早期讨论摘要\n");
        let early = &turns[..recent_start];
        let write_summary = |buf: &mut String, idx: usize, turn: &LogicalTurn| {
            let n = idx + 1;
            let author = turn.assistant_author.map(|k| k.name()).unwrap_or("AI");
            let u = single_line_truncate(&turn.user_text, MAX_SUMMARY_CHARS);
            let a = single_line_truncate(&turn.assistant_text, MAX_SUMMARY_CHARS);
            buf.push_str(&format!("- 第 {n} 轮 | 用户: {u}\n"));
            if !a.is_empty() {
                buf.push_str(&format!("  {author} 结论: {a}\n"));
            }
            if !turn.tool_summaries.is_empty() {
                buf.push_str(&format!("  涉及操作: {}\n", turn.tool_summaries.join("；")));
            }
        };
        if early.len() > MAX_EARLY_HEAD_TURNS + MAX_EARLY_TAIL_TURNS {
            let tail_start = early.len() - MAX_EARLY_TAIL_TURNS;
            let omitted = tail_start - MAX_EARLY_HEAD_TURNS;
            for (idx, turn) in early[..MAX_EARLY_HEAD_TURNS].iter().enumerate() {
                write_summary(&mut out, idx, turn);
            }
            out.push_str(&format!(
                "- …（中间省略 {omitted} 轮较早讨论，请重点参考下方最终结论）…\n"
            ));
            for (offset, turn) in early[tail_start..].iter().enumerate() {
                write_summary(&mut out, tail_start + offset, turn);
            }
        } else {
            for (idx, turn) in early.iter().enumerate() {
                write_summary(&mut out, idx, turn);
            }
        }
        out.push('\n');
    }

    out.push_str("## 近期对话与最终结论\n");
    for (offset, turn) in turns[recent_start..].iter().enumerate() {
        let n = recent_start + offset + 1;
        let is_final = n == total;
        let msg_limit = if is_final { 4200 } else { MAX_FULL_MSG_CHARS };
        let author = turn.assistant_author.map(|k| k.name()).unwrap_or("AI");
        out.push_str(&format!("### 第 {n} 轮\n"));
        if !turn.user_text.is_empty() {
            out.push_str(&format!(
                "**用户**：{}\n",
                truncate_chars(&turn.user_text, msg_limit)
            ));
        }
        if !turn.tool_summaries.is_empty() {
            out.push_str(&format!(
                "**涉及操作**：{}\n",
                turn.tool_summaries.join("；")
            ));
        }
        if !turn.assistant_text.is_empty() {
            out.push_str(&format!(
                "**{author}**：{}\n",
                truncate_chars(&turn.assistant_text, msg_limit)
            ));
        }
        out.push('\n');
    }

    if out.chars().count() > MAX_HANDOFF_TOTAL_CHARS {
        let trimmed = truncate_chars(&out, MAX_HANDOFF_TOTAL_CHARS);
        out = format!("{trimmed}\n");
    }
    out.push_str("</referenced_session>");
    Some(out)
}

/// Builds a strictly read-only prompt instructing an ephemeral Agent session to distill
/// a long referenced session into a compact, reusable Markdown conclusion memo.
pub fn build_session_distill_prompt(
    title: &str,
    project_name: &str,
    source_cwd: Option<&str>,
    timeline: &[TimelineItem],
) -> Option<String> {
    let transcript =
        build_referenced_session_context(title, project_name, source_cwd, timeline, None)?;
    Some(format!(
        "请将下方历史会话记录提炼为一份精炼、高信息密度的结构化交接摘要，供另一个新会话直接复用并开始开发。\n\
         严格要求：\n\
         - 只输出纯文本 Markdown 摘要，禁止调用任何工具、禁止读取或修改任何文件、禁止执行任何命令。\n\
         - 重点保留最终敲定的结论与约束，过滤已被推翻的早期尝试。\n\
         - 涉及的文件路径一律使用项目内相对路径（如 src/foo.ts），不要输出绝对路径或旧 Worktree 目录。\n\
         - 请按以下 4 点组织：\n\
           1. 最终确认的目标与方案结论\n\
           2. 关键约束、边界条件与已达成共识\n\
           3. 涉及的核心文件、模块或接口约定\n\
           4. 待执行的开发步骤或注意事项\n\n\
         {transcript}"
    ))
}

fn relativize_tool_path(path: &str, source_cwd: Option<&str>) -> String {
    let Some(cwd) = source_cwd.map(str::trim).filter(|c| !c.is_empty()) else {
        return path.to_owned();
    };
    if let Ok(rel) = std::path::Path::new(path).strip_prefix(cwd) {
        let s = rel.to_string_lossy();
        return if s.is_empty() {
            ".".to_owned()
        } else {
            s.into_owned()
        };
    }
    path.to_owned()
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

    #[test]
    fn bounds_very_long_handoff_and_evaluates_handoff_mode_thresholds() {
        assert!(!HandoffMode::Auto.should_auto_summarize(0, 8));
        assert!(!HandoffMode::Auto.should_auto_summarize(8, 8));
        assert!(HandoffMode::Auto.should_auto_summarize(9, 8));
        assert!(!HandoffMode::Auto.should_auto_summarize(3, 3));
        assert!(HandoffMode::Auto.should_auto_summarize(4, 3));
        assert!(!HandoffMode::FastLocal.should_auto_summarize(50, 3));
        assert!(!HandoffMode::AlwaysSummarize.should_auto_summarize(0, 8));
        assert!(HandoffMode::AlwaysSummarize.should_auto_summarize(1, 8));

        let mut timeline = Vec::new();
        for i in 1..=40 {
            timeline.push(user_msg(&format!("u{i}"), &format!("长任务步骤 {i}")));
            timeline.push(asst_msg(
                &format!("a{i}"),
                &format!("步骤 {i} 完成结论"),
                AgentKind::Agy,
            ));
        }
        let handoff =
            build_handoff_context(&timeline, 0, AgentKind::Codex, Some("feat/long"), &[])
                .expect("long handoff");
        assert!(handoff.contains("第 1 轮"));
        assert!(handoff.contains("第 2 轮"));
        assert!(handoff.contains("中间省略 21 轮"));
        assert!(handoff.contains("第 35 轮"));
        assert!(handoff.contains("### 第 40 轮"));
        assert!(handoff.chars().count() <= MAX_HANDOFF_TOTAL_CHARS + 64);

        // Referenced session uses cached summary when present, or deterministic bounded transcript otherwise
        let ref_cached = build_referenced_session_context(
            "架构讨论",
            "金融",
            Some("/home/liqin/.aio/worktrees/erp/old-wt"),
            &timeline,
            Some("1. 采用事件驱动方案"),
        )
        .expect("cached ref");
        assert!(ref_cached.contains("架构讨论"));
        assert!(ref_cached.contains("采用事件驱动方案"));
        assert!(ref_cached.contains("必须严格在当前会话的工作目录内进行"));
        assert!(!ref_cached.contains("第 40 轮"));

        let ref_local = build_referenced_session_context("架构讨论", "金融", None, &timeline, None)
            .expect("local ref");
        assert!(ref_local.contains("中间省略 21 轮"));
        assert!(ref_local.contains("### 第 40 轮"));
        let distill = build_session_distill_prompt("架构讨论", "金融", None, &timeline)
            .expect("distill prompt");
        assert!(distill.contains("项目内相对路径"));

        assert_eq!(
            relativize_tool_path(
                "/home/liqin/.aio/worktrees/erp/wt1/src/layout.ts",
                Some("/home/liqin/.aio/worktrees/erp/wt1")
            ),
            "src/layout.ts"
        );
        assert_eq!(
            relativize_tool_path(
                "/home/liqin/.aio/worktrees/erp/wt1-other/src/layout.ts",
                Some("/home/liqin/.aio/worktrees/erp/wt1")
            ),
            "/home/liqin/.aio/worktrees/erp/wt1-other/src/layout.ts"
        );
    }

    #[test]
    fn zero_alloc_count_handoff_turns_matches_collect_turns_across_edge_cases() {
        let timeline = vec![
            TimelineItem::AssistantMessage {
                id: "orphan".into(),
                text: "先导回复".into(),
                agent_kind: Some(AgentKind::Agy),
            },
            TimelineItem::UserMessage {
                id: "u_empty".into(),
                text: "   ".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::UserMessage {
                id: "u_vault".into(),
                text: "".into(),
                image_paths: Vec::new(),
                vault_refs: vec!["主机·prod".into()],
            },
            TimelineItem::UserMessage {
                id: "u_empty_answered".into(),
                text: "".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
            TimelineItem::AssistantMessage {
                id: "a_blank".into(),
                text: "  \n ".into(),
                agent_kind: Some(AgentKind::Codex),
            },
            TimelineItem::AssistantMessage {
                id: "a_real".into(),
                text: "收到".into(),
                agent_kind: Some(AgentKind::Codex),
            },
            TimelineItem::UserMessage {
                id: "u_tail".into(),
                text: "最后一个问题".into(),
                image_paths: Vec::new(),
                vault_refs: Vec::new(),
            },
        ];
        for start in 0..=timeline.len() {
            assert_eq!(
                count_handoff_turns(&timeline, start),
                collect_turns(&timeline, start, None).len(),
                "mismatch at from_index={start}"
            );
        }
    }
}
