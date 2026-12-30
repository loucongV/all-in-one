use std::sync::Arc;

use aio_agent::AgentKind;
use aio_workbench::{
    PromptDelivery, PromptDispatchOutcome, WIKI_PROJECT_ID, WikiAiTaskKind,
    build_wiki_ai_prompt, build_wiki_auto_cluster_prompt, is_internal_project_id,
};
use gpui::{Context, Window};

use super::{AioApp, DomainTab};

impl AioApp {
    pub fn enter_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() != Some(WIKI_PROJECT_ID) {
            self.agent_last_project_id = self.selected_project_id.clone();
            self.agent_last_session_id = self.selected_session_id.clone();
        }
        let _ = self.service.ensure_wiki_project();
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.at_file_cache = None;

        let target_sid = self
            .wiki_session_id
            .clone()
            .filter(|sid| {
                self.service.session_snapshot(sid).is_some_and(|s| {
                    s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
                })
            })
            .or_else(|| {
                self.service
                    .list_sessions(Some(WIKI_PROJECT_ID))
                    .into_iter()
                    .find(|s| !s.archived)
                    .map(|s| s.id)
            })
            .or_else(|| self.service.create_wiki_session(None, None).ok().map(|r| r.id));

        self.wiki_session_id = target_sid.clone();
        self.set_selected_session_id(target_sid.clone(), cx);
        self.close_terminal_dock(cx);
        self.refresh_current_agent(false);
        if let Some(sid) = target_sid {
            self.scroll_timeline_to_bottom(cx);
            self.connect_session(sid, cx);
        }
    }

    pub fn leave_wiki_domain(&mut self, cx: &mut Context<Self>) {
        if self.selected_project_id.as_deref() == Some(WIKI_PROJECT_ID) {
            self.wiki_session_id = self.selected_session_id.clone();
        }
        self.wiki_composer_mode = None;
        self.at_file_cache = None;
        self.selected_project_id = self.agent_last_project_id.clone();
        self.set_selected_session_id(self.agent_last_session_id.clone(), cx);
        self.refresh_current_agent(false);
        cx.notify();
    }

    pub fn set_wiki_ai_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.wiki_ai_open != open {
            if open {
                self.close_other_right_splits(super::RightSplitSlot::WikiAiSplit, cx);
            }
            self.wiki_ai_open = open;
            self.save_ui_prefs();
            cx.notify();
        }
    }

    pub fn select_wiki_session(
        &mut self,
        sid: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wiki_session_id = Some(sid.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.set_selected_session_id(Some(sid.clone()), cx);
        self.flush_pending_main_composer_text(window, cx);
        self.scroll_timeline_to_bottom(cx);
        self.refresh_current_agent(false);
        self.connect_session(sid, cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn create_wiki_session(
        &mut self,
        agent_kind: Option<AgentKind>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.service.create_wiki_session(agent_kind, None) {
            Ok(rec) => {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.set_selected_session_id(Some(rec.id.clone()), cx);
                self.flush_pending_main_composer_text(window, cx);
                self.scroll_timeline_to_bottom(cx);
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
                self.focus_composer(window, cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("新建知识库会话失败：{err}"), cx);
            }
        }
    }

    pub fn delete_wiki_session(&mut self, sid: String, cx: &mut Context<Self>) {
        let remaining_next = self
            .service
            .list_sessions(Some(WIKI_PROJECT_ID))
            .into_iter()
            .find(|s| !s.archived && s.id != sid)
            .map(|s| s.id);
        self.discard_session_draft(&sid);
        if self.wiki_session_id.as_deref() == Some(sid.as_str()) {
            self.wiki_session_id = remaining_next.clone();
        }
        if self.selected_session_id.as_deref() == Some(sid.as_str()) {
            self.set_selected_session_id(remaining_next.clone(), cx);
            self.refresh_current_agent(false);
            if let Some(next_id) = remaining_next {
                self.scroll_timeline_to_bottom(cx);
                self.connect_session(next_id, cx);
            }
        }
        let svc = Arc::clone(&self.service);
        cx.spawn(async move |this, cx| {
            let rt = svc.runtime().clone();
            let outcome = rt
                .spawn(async move { svc.remove_session(&sid, false, true).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                match outcome {
                    Ok(Ok(report)) if !report.native_failures.is_empty() => {
                        let details: Vec<String> = report
                            .native_failures
                            .iter()
                            .map(|(kind, reason)| format!("{}（{reason}）", kind.name()))
                            .collect();
                        app.show_toast(
                            format!(
                                "已删除知识库会话，但底层原生会话清理失败：{}",
                                details.join("；")
                            ),
                            cx,
                        );
                    }
                    Ok(Ok(_)) => {
                        app.show_toast("已删除知识库会话", cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("删除知识库会话失败：{err}"), cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("删除知识库会话异常：{err}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn toggle_wiki_composer_mode(
        &mut self,
        kind: WikiAiTaskKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.wiki_composer_mode == Some(kind) {
            self.wiki_composer_mode = None;
        } else {
            self.wiki_composer_mode = Some(kind);
        }
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub fn handle_wiki_root_changed(&mut self, cx: &mut Context<Self>) {
        self.wiki_root_pref = self.service.load_ui_prefs().wiki_root;
        self.at_file_cache = None;
        self.at_file_cache_inflight_cwd = None;
        if self.domain == DomainTab::Vault {
            let _ = self.service.ensure_wiki_project();
            // Create a fresh session pointing at the new wiki_root directory so the CLI cwd matches.
            if let Ok(rec) = self.service.create_wiki_session(None, None) {
                self.wiki_session_id = Some(rec.id.clone());
                self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
                self.set_selected_session_id(Some(rec.id.clone()), cx);
                self.refresh_current_agent(false);
                self.connect_session(rec.id, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn vault_secret_titles(&self) -> Vec<String> {
        self.service
            .list_vault_entries()
            .into_iter()
            .filter(|e| e.kind == aio_workbench::VaultEntryKind::Secret)
            .map(|e| e.title)
            .collect()
    }

    pub fn trigger_wiki_ingest(
        &mut self,
        raw_paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.wiki_ai_open {
            self.close_other_right_splits(super::RightSplitSlot::WikiAiSplit, cx);
            self.wiki_ai_open = true;
            self.save_ui_prefs();
        }
        let sid = match self.ensure_active_wiki_session(cx) {
            Some(sid) => sid,
            None => {
                self.show_toast("请先在设置中启用至少一个 AI Agent", cx);
                return;
            }
        };
        let secret_titles = self.vault_secret_titles();
        let display_text = if raw_paths.is_empty() {
            "整理收件箱".to_owned()
        } else {
            format!("整理收件箱：{}", raw_paths.join("、"))
        };
        let wire_text = build_wiki_ai_prompt(
            WikiAiTaskKind::Ingest,
            "",
            &raw_paths,
            &secret_titles,
        );
        self.banner_message = None;
        let outcome = self.service.spawn_send_prompt_masked(
            sid,
            display_text,
            wire_text,
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom(cx);
        self.focus_composer(window, cx);
        cx.notify();
    }

    pub(super) fn ensure_active_wiki_session(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let existing = self.selected_session_id.clone().filter(|sid| {
            self.service.session_snapshot(sid).is_some_and(|s| {
                s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
            })
        });
        if let Some(sid) = existing {
            return Some(sid);
        }
        let rec = self.service.create_wiki_session(None, None).ok()?;
        self.wiki_session_id = Some(rec.id.clone());
        self.selected_project_id = Some(WIKI_PROJECT_ID.to_owned());
        self.set_selected_session_id(Some(rec.id.clone()), cx);
        self.refresh_current_agent(false);
        self.connect_session(rec.id.clone(), cx);
        Some(rec.id)
    }

    /// Resolves or creates a dedicated `WIKI_PROJECT_ID` session without touching the
    /// user's currently active domain, project, or coding session.
    fn ensure_background_wiki_session(&mut self) -> Option<String> {
        let existing = self
            .wiki_session_id
            .clone()
            .filter(|sid| {
                self.service.session_snapshot(sid).is_some_and(|s| {
                    s.record.project_id == WIKI_PROJECT_ID && !s.record.archived
                })
            })
            .or_else(|| {
                self.service
                    .list_sessions(Some(WIKI_PROJECT_ID))
                    .into_iter()
                    .find(|s| !s.archived)
                    .map(|s| s.id)
            });
        if let Some(sid) = existing {
            self.wiki_session_id = Some(sid.clone());
            return Some(sid);
        }
        let rec = self.service.create_wiki_session(None, None).ok()?;
        self.wiki_session_id = Some(rec.id.clone());
        Some(rec.id)
    }

    /// Triggered automatically when any Agent submits curated Markdown to `raw/` via the
    /// `aio_wiki_save_raw` MCP tool with `auto_cluster = true`. Dispatches a background
    /// clustering turn to the dedicated `WIKI_PROJECT_ID` session without interrupting the
    /// user's active coding session.
    pub(super) fn dispatch_wiki_auto_cluster_from_raw(
        &mut self,
        raw_rel_path: String,
        source_project_id: Option<String>,
        source_session_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.vault.update(cx, |v, cx| v.reload_wiki(cx));
        let Some(wiki_sid) = self.ensure_background_wiki_session() else {
            self.show_toast(
                "已保存整理后的素材至知识库收件箱（raw/），启用任意 AI Agent 后可自动聚类",
                cx,
            );
            return;
        };

        let source_project_name = source_project_id
            .as_deref()
            .filter(|pid| !is_internal_project_id(pid))
            .and_then(|pid| self.service.get_project(pid).map(|p| p.name));
        let source_session_title = source_session_id
            .as_deref()
            .and_then(|sid| self.service.session_record(sid).map(|r| r.title))
            .unwrap_or_else(|| "对话会话".to_owned());

        let secret_titles = self.vault_secret_titles();
        let display_text = format!("自动聚类整理 · {raw_rel_path}");
        let wire_text = build_wiki_auto_cluster_prompt(
            &raw_rel_path,
            source_project_name.as_deref(),
            &source_session_title,
            &secret_titles,
        );
        self.wiki_bg_clustering_pending = true;
        let outcome = self.service.spawn_send_prompt_masked(
            wiki_sid,
            display_text,
            wire_text,
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        match outcome {
            PromptDispatchOutcome::Sent => {
                self.show_toast("已保存整理后的素材，正在后台自动聚类归并到知识库", cx);
            }
            PromptDispatchOutcome::Queued | PromptDispatchOutcome::PrioritizedInQueue => {
                self.show_toast("已保存整理后的素材并加入知识库自动聚类队列", cx);
            }
            PromptDispatchOutcome::Steered => {
                self.show_toast("已保存整理后的素材并提交知识库助手聚类", cx);
            }
        }
        cx.notify();
    }

    /// Asks the active session's Agent to rewrite a single Q&A turn (the clicked assistant
    /// reply plus its immediately preceding user question, if any) in clean structured prose
    /// and save it via `aio_wiki_save_raw`, which automatically triggers background clustering.
    pub(crate) fn convert_reply_to_wiki_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        session_id: &str,
        reply_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.service.session_snapshot(session_id) else {
            return;
        };
        let indices = super::timeline_synthesis::seed_turn_indices(&snap.timeline, reply_idx);
        self.convert_selected_messages_to_wiki_for(slot, session_id, &indices, cx);
    }

    /// Asks the active session's Agent to synthesize multiple selected Q&A messages into a
    /// rewritten, self-contained Markdown knowledge document and submit it via
    /// `aio_wiki_save_raw` MCP (which automatically triggers background wiki clustering).
    pub(crate) fn convert_selected_messages_to_wiki_for(
        &mut self,
        slot: crate::views::agent_stage::TimelineSlot,
        session_id: &str,
        indices: &std::collections::BTreeSet<usize>,
        cx: &mut Context<Self>,
    ) {
        let Some(snap) = self.preflight_mcp_synthesis(
            session_id,
            "会话内置 MCP 未开启，请先在「设置 → 智能体」启用后再使用转知识库",
            cx,
        ) else {
            return;
        };
        if snap.record.project_id == WIKI_PROJECT_ID {
            self.show_toast("当前已在知识库会话中", cx);
            return;
        }

        let turns = super::timeline_synthesis::extract_selected_timeline_turns(
            &snap.timeline,
            indices,
            8000,
        );
        if turns.is_empty() {
            self.show_toast("请先勾选至少一条有效对话消息", cx);
            return;
        }

        let secret_titles = self.vault_secret_titles();
        let (display_text, wire_text) =
            build_convert_messages_to_wiki_prompt(&turns, &secret_titles);
        self.dispatch_mcp_synthesis_prompt(
            slot,
            session_id,
            display_text,
            wire_text,
            "已交由当前智能体重写整理并归档到知识库",
            true,
            cx,
        );
    }
}

pub(crate) fn build_convert_messages_to_wiki_prompt(
    turns: &[(&'static str, String)],
    vault_secret_titles: &[String],
) -> (String, String) {
    let count = turns.len();
    let display_text = if count <= 2 {
        "整理本轮问答并归档到知识库".to_owned()
    } else {
        format!("综合 {count} 条对话重写整理并归档到知识库")
    };
    let transcript = super::timeline_synthesis::format_selected_turns_transcript(turns);

    let secret_hint = if vault_secret_titles.is_empty() {
        "严禁包含任何明文密码、Token、私钥或 API Key；如涉及敏感配置请用占位符或 `secret://<名称>` 替代。".to_owned()
    } else {
        format!(
            "严禁包含任何明文密码、Token、私钥或 API Key；如涉及凭据请写 `secret://<名称>`（已有凭据：{}）。",
            vault_secret_titles.join("、")
        )
    };

    let wire_text = format!(
        "请综合以下选中的 {count} 条问答记录（并结合当前会话上下文），**重新组织语言**撰写一篇脱离对话也能独立读懂的结构化知识文档，然后直接调用 `aio_wiki_save_raw` MCP 工具（`auto_cluster: true`）归档到知识库：\n\n\
         <selected_messages>\n{transcript}\n</selected_messages>\n\n\
         撰写要求（严格按「标题 + 正文」输出）：\n\
         1. **独立标题 (`title`)**：提炼简洁凝练的中文主题标题（8~24 字，不带 Markdown 标记或结尾冒号，绝不照抄对话开场白如“好的/已录入/那就给你来一篇…”）；\n\
         2. **结构化正文 (`body`)**：**重新组织语言**，彻底去除对话口语、寒暄与已被推翻的试探过程，直接从导语或 `##` 二级小节展开（无需在首行重复写 `# 标题`），涵盖背景问题、最终方案/原理、关键实现与文件路径、注意事项；{secret_hint}\n\
         3. 请直接调用 `aio_wiki_save_raw` 完成投递，**不要改动项目代码**；投递成功后简要回复归档标题与核心要点即可（系统会自动在后台将素材聚类归并到知识库专题页）。"
    );

    (display_text, wire_text)
}

#[cfg(test)]
mod wiki_bridge_tests {
    use super::build_convert_messages_to_wiki_prompt;

    #[test]
    fn multi_turn_wiki_prompt_requires_rewriting_and_aio_wiki_save_raw() {
        let turns = vec![
            ("用户", "Bot 派发的 Agent 权限怎么处理？".to_owned()),
            ("助手", "建议继承 Bot 当前权限，跨 CLI 做语义映射。".to_owned()),
            ("用户", "那 Codex 对应什么？".to_owned()),
            ("助手", "Codex 完全访问权限是 danger-full-access。".to_owned()),
        ];
        let (display, wire) =
            build_convert_messages_to_wiki_prompt(&turns, &["prod-db".to_owned()]);
        assert_eq!(display, "综合 4 条对话重写整理并归档到知识库");
        assert!(wire.contains("重新组织语言"));
        assert!(wire.contains("aio_wiki_save_raw"));
        assert!(wire.contains("danger-full-access"));
        assert!(wire.contains("prod-db"));
        assert!(wire.contains("不要改动项目代码"));
    }
}
