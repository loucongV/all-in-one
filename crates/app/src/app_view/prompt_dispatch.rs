use std::collections::HashSet;

use aio_agent::{ConfigKey, RpcId, SlashCommandInfo};
use aio_workbench::{
    AuthorizedCredentialRef, PromptDelivery, PromptDispatchOutcome, PromptRequest, TodoItem,
    TodoPatch, TodoStatus, VaultEntry, VaultEntryKind, WikiAiTaskKind, build_wiki_ai_prompt,
    format_vault_entry_for_agent, format_vault_ref_badge, is_internal_project_id,
    list_workspace_files,
};
use gpui::{Context, Window};

use super::{
    ActiveModal, AioApp, AtMentionsMemo, DomainTab, InspectorTab, command_text,
    default_meta_commands, is_ui_meta_command,
};
use crate::views::agent_stage::{
    AtMentionSuggestion, ContextBadgeKind, PendingContextRef, TimelineSlot,
    build_at_mention_suggestions, format_database_for_agent, format_host_for_agent,
    format_todos_for_agent, parse_context_badge,
};
use crate::views::code::compose_prompt_with_code_refs;
use crate::views::commands::CommandDialog;

struct ComposedPromptPayload {
    wire_text: String,
    context_badges: Vec<String>,
    referenced_session_ids: Vec<String>,
    authorized_creds: Vec<AuthorizedCredentialRef>,
}

impl AioApp {
    /// Clamps persisted `busy_submit_delivery` to `QueueIfBusy` whenever the active Agent in
    /// `slot` does not support mid-turn live steering (e.g. Agy), so `Enter` and `Alt+M`
    /// always match the composer's send button behavior.
    pub(crate) fn effective_busy_delivery_for(&self, slot: TimelineSlot) -> PromptDelivery {
        let (kind, _) = self.scope_for(slot);
        if self.service.provider(kind).supports_live_steer() {
            self.busy_submit_delivery
        } else {
            PromptDelivery::QueueIfBusy
        }
    }

    pub fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let delivery = self.effective_busy_delivery_for(TimelineSlot::Main);
        self.submit_prompt_for(TimelineSlot::Main, delivery, window, cx);
    }

    /// `Alt+M` alternate busy-turn submit: executes the opposite delivery mode of `Enter`
    /// (`SteerImmediate` when default is Queue, or `QueueIfBusy` when default is Steer),
    /// and steers the next queued prompt immediately when the composer draft is empty.
    pub(crate) fn submit_steer_prompt_for(
        &mut self,
        slot: TimelineSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slot == TimelineSlot::Main {
            self.flush_pending_main_composer_text(window, cx);
        }
        let text = self.composer_input_for(slot).read(cx).value().trim().to_string();
        if text.is_empty()
            && self.pending_images_for(slot).is_empty()
            && self.pending_code_refs_for(slot).is_empty()
            && self.pending_vault_refs_for(slot).is_empty()
            && self.pending_context_refs_for(slot).is_empty()
        {
            let Some(sid) = self.session_id_for(slot) else {
                return;
            };
            if let Some(outcome) = self.service.steer_next_queued_prompt(&sid) {
                self.notify_prompt_dispatch_outcome(outcome, cx);
                self.scroll_timeline_to_bottom_for(slot, cx);
            }
            return;
        }
        let delivery = self.effective_busy_delivery_for(slot).opposite();
        self.submit_prompt_for(slot, delivery, window, cx);
    }

    pub(crate) fn submit_prompt_for(
        &mut self,
        slot: TimelineSlot,
        delivery: PromptDelivery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slot == TimelineSlot::Main {
            self.flush_pending_main_composer_text(window, cx);
        }
        let text = self.composer_input_for(slot).read(cx).value().trim().to_string();
        let is_wiki_domain = slot == TimelineSlot::Main && self.domain == DomainTab::Vault;
        let has_wiki_pill = is_wiki_domain && self.wiki_composer_mode.is_some();
        if text.is_empty()
            && self.pending_images_for(slot).is_empty()
            && self.pending_code_refs_for(slot).is_empty()
            && self.pending_vault_refs_for(slot).is_empty()
            && self.pending_context_refs_for(slot).is_empty()
            && !has_wiki_pill
        {
            return;
        }
        // Intercept ephemeral UI meta-commands so they never pollute chat history
        if !has_wiki_pill
            && self.pending_code_refs_for(slot).is_empty()
            && self.pending_vault_refs_for(slot).is_empty()
            && self.pending_context_refs_for(slot).is_empty()
            && self.try_run_meta_command_for(slot, &text, window, cx)
        {
            return;
        }
        let sid = match slot {
            TimelineSlot::Bot => match self.ensure_bot_session_ready(cx) {
                Some(sid) => sid,
                None => return,
            },
            TimelineSlot::Main if is_wiki_domain => match self.ensure_active_wiki_session(cx) {
                Some(sid) => sid,
                None => {
                    self.banner_message =
                        Some("请先在设置中启用至少一个 AI Agent 再管理知识库".to_string());
                    cx.notify();
                    return;
                }
            },
            TimelineSlot::Main => match self.selected_session_id.clone() {
                Some(sid) => sid,
                None => {
                    self.banner_message = Some("请先新建或选择一个会话".to_string());
                    cx.notify();
                    return;
                }
            },
        };
        if self.command_busy.contains(&sid) {
            self.show_toast("请等待当前指令完成", cx);
            return;
        }
        let agent_kind = self.scope_for(slot).0;
        if !self.service.agent_settings().is_enabled(agent_kind) {
            if slot == TimelineSlot::Bot {
                self.show_toast("当前 Bot Agent 已停用，请在设置中启用后再发送", cx);
            } else {
                self.banner_message = Some("当前 Agent 已停用，请在设置中启用后再发送".into());
                cx.notify();
            }
            return;
        }
        let images = std::mem::take(self.pending_images_for_mut(slot));
        let code_refs = if slot == TimelineSlot::Main {
            std::mem::take(&mut self.pending_code_refs)
        } else {
            Vec::new()
        };
        let vault_refs = std::mem::take(self.pending_vault_refs_for_mut(slot));
        let context_refs = std::mem::take(self.pending_context_refs_for_mut(slot));
        let wiki_mode = if is_wiki_domain {
            self.wiki_composer_mode.take()
        } else {
            None
        };
        let has_extra_refs =
            !images.is_empty() || !vault_refs.is_empty() || !context_refs.is_empty();
        let display_text = if is_wiki_domain {
            match wiki_mode {
                Some(kind) if text.is_empty() => kind.label_zh().to_owned(),
                Some(kind) => format!("{}：{text}", kind.label_zh()),
                None => compose_prompt_with_code_refs(&code_refs, &text, has_extra_refs),
            }
        } else {
            compose_prompt_with_code_refs(&code_refs, &text, has_extra_refs)
        };
        let composed = self.build_prompt_wire_payload(
            &sid,
            is_wiki_domain,
            wiki_mode,
            &text,
            &display_text,
            &vault_refs,
            &context_refs,
            cx,
        );
        self.composer_history_for_mut(slot).reset();
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        if slot == TimelineSlot::Main {
            self.banner_message = None;
        }
        let outcome = self.service.dispatch_prompt(
            PromptRequest::text(sid, display_text)
                .with_masked_wire(composed.wire_text, composed.context_badges)
                .with_referenced_sessions(composed.referenced_session_ids)
                .with_authorized_credentials(composed.authorized_creds)
                .with_images(images)
                .with_delivery(delivery),
        );
        if slot == TimelineSlot::Bot {
            self.sync_bot_dock_seen();
        }
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom_for(slot, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn build_prompt_wire_payload(
        &self,
        sid: &str,
        is_wiki_domain: bool,
        wiki_mode: Option<WikiAiTaskKind>,
        raw_text: &str,
        display_text: &str,
        vault_refs: &[VaultEntry],
        context_refs: &[PendingContextRef],
        cx: &Context<Self>,
    ) -> ComposedPromptPayload {
        let mut context_badges = Vec::with_capacity(vault_refs.len() + context_refs.len());
        let mut wire_blocks = Vec::with_capacity(vault_refs.len() + context_refs.len() + 1);
        let mut referenced_session_ids = Vec::new();
        let mut attached_todos: Vec<TodoItem> = Vec::new();
        let mut authorized_creds: Vec<AuthorizedCredentialRef> = Vec::new();

        for entry in vault_refs {
            if entry.kind == VaultEntryKind::Secret {
                authorized_creds.push(AuthorizedCredentialRef::Vault(entry.id.clone()));
            }
            wire_blocks.push(format_vault_entry_for_agent(entry));
            context_badges.push(format_vault_ref_badge(entry));
            self.service.record_vault_use(&entry.id);
        }

        if !context_refs.is_empty() {
            let all_hosts = match self.service.load_hosts() {
                Ok(hosts) => hosts,
                Err(err) => {
                    tracing::warn!(%err, "failed to load hosts from storage; falling back to UI snapshot");
                    self.hosts.read(cx).list_hosts().to_vec()
                }
            };
            for ctx_ref in context_refs {
                context_badges.push(ctx_ref.masked_badge());
                match ctx_ref {
                    PendingContextRef::Todo(todo) => {
                        let fresh = self
                            .service
                            .get_todo(&todo.id)
                            .unwrap_or_else(|| todo.clone());
                        attached_todos.push(fresh);
                    }
                    PendingContextRef::Session(sess) => {
                        if !referenced_session_ids.iter().any(|id| id == &sess.id) {
                            referenced_session_ids.push(sess.id.clone());
                        }
                    }
                    PendingContextRef::Host(host) => {
                        authorized_creds.push(AuthorizedCredentialRef::Host(host.id));
                        wire_blocks.push(format_host_for_agent(host));
                    }
                    PendingContextRef::Database(db) => {
                        // Only authorize the database itself (`aio_db_query` handles linked SSH
                        // tunnels internally without escalating to remote shell `aio_ssh_exec`).
                        authorized_creds.push(AuthorizedCredentialRef::Database(db.id.clone()));
                        let linked_host = db
                            .ssh_host_id
                            .and_then(|hid| all_hosts.iter().find(|h| h.id == hid));
                        wire_blocks.push(format_database_for_agent(db, linked_host));
                    }
                    PendingContextRef::Terminal(payload) => {
                        wire_blocks.push(
                            crate::views::terminal::format_terminal_selection_prompt(payload),
                        );
                    }
                }
            }
        }

        if !attached_todos.is_empty() {
            let has_user_text = !display_text.trim().is_empty();
            let todo_block = format_todos_for_agent(&attached_todos, has_user_text);
            if !todo_block.is_empty() {
                wire_blocks.push(todo_block);
            }
            let is_coding_session = self
                .service
                .session_record(sid)
                .is_some_and(|r| !is_internal_project_id(&r.project_id));
            if is_coding_session {
                for todo in &attached_todos {
                    let next_status =
                        (todo.status == TodoStatus::Backlog).then_some(TodoStatus::InProgress);
                    let next_link = todo
                        .linked_session_id
                        .is_none()
                        .then(|| Some(sid.to_owned()));
                    if next_status.is_some() || next_link.is_some() {
                        let _ = self.service.update_todo(
                            &todo.id,
                            TodoPatch {
                                status: next_status,
                                linked_session_id: next_link,
                                ..Default::default()
                            },
                        );
                    }
                }
            }
        }

        let main_wire_body = if is_wiki_domain {
            let secret_titles = self.vault_secret_titles();
            build_wiki_ai_prompt(
                wiki_mode.unwrap_or(WikiAiTaskKind::Custom),
                raw_text,
                &[],
                &secret_titles,
            )
        } else {
            display_text.to_owned()
        };
        if !main_wire_body.is_empty() {
            wire_blocks.push(main_wire_body);
        }
        let wire_text = if wire_blocks.is_empty() {
            display_text.to_owned()
        } else {
            wire_blocks.join("\n\n")
        };

        ComposedPromptPayload {
            wire_text,
            context_badges,
            referenced_session_ids,
            authorized_creds,
        }
    }

    /// Atomically recalls a queued prompt back into the slot's composer (preserving its text,
    /// attached images, and session references, and merging with any unsent draft) so the user
    /// can edit it before it auto-sends.
    pub(crate) fn recall_queued_prompt_for_edit(
        &mut self,
        slot: TimelineSlot,
        session_id: &str,
        queued_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.service.take_queued_prompt(session_id, queued_id) else {
            return;
        };

        if slot == TimelineSlot::Main {
            self.flush_pending_main_composer_text(window, cx);
        }
        let existing_draft = self.composer_input_for(slot).read(cx).value().to_string();
        let recalled_text = if existing_draft.trim().is_empty() {
            item.text.clone()
        } else if item.text.trim().is_empty() {
            existing_draft
        } else {
            format!("{}\n\n{}", item.text, existing_draft)
        };
        self.composer_history_for_mut(slot).reset();
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.set_value(recalled_text, window, cx);
            st.focus(window, cx);
        });

        let pending_imgs = self.pending_images_for_mut(slot);
        for path in item.image_paths {
            if !pending_imgs.iter().any(|existing| existing == &path) {
                pending_imgs.push(path);
            }
        }

        if !item.referenced_session_ids.is_empty() {
            let mentionable = self.service.list_mentionable_sessions(Some(session_id));
            let pending_ctx = self.pending_context_refs_for_mut(slot);
            for ref_sid in &item.referenced_session_ids {
                if let Some(info) = mentionable.iter().find(|s| &s.id == ref_sid) {
                    let target = PendingContextRef::Session(info.clone());
                    if !pending_ctx.iter().any(|existing| existing.same_target(&target)) {
                        pending_ctx.push(target);
                    }
                }
            }
        }

        let mut dropped_labels: Vec<&'static str> = Vec::new();
        for badge in &item.vault_refs {
            let label = match parse_context_badge(badge).0 {
                ContextBadgeKind::Session => continue,
                ContextBadgeKind::Todo => "需求",
                ContextBadgeKind::Host => "主机",
                ContextBadgeKind::Database => "数据库",
                ContextBadgeKind::Terminal => "终端片段",
                ContextBadgeKind::Vault => "凭据/片段",
            };
            if !dropped_labels.contains(&label) {
                dropped_labels.push(label);
            }
        }
        let toast = if dropped_labels.is_empty() {
            "已撤回至输入框编辑".to_owned()
        } else {
            format!(
                "已撤回至输入框编辑（{}请重新 @ 挂载）",
                dropped_labels.join("/")
            )
        };
        self.show_toast(toast, cx);
        cx.notify();
    }

    pub(crate) fn notify_prompt_dispatch_outcome(
        &mut self,
        outcome: PromptDispatchOutcome,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            PromptDispatchOutcome::Sent => {}
            PromptDispatchOutcome::Steered => {
                self.show_toast("已立即插话到当前执行轮次", cx);
            }
            PromptDispatchOutcome::Queued => {
                let msg = if self.busy_submit_delivery == PromptDelivery::QueueIfBusy {
                    "已加入待发送队列（Alt+M 可立即插话）"
                } else {
                    "已加入待发送队列"
                };
                self.show_toast(msg, cx);
            }
            PromptDispatchOutcome::PrioritizedInQueue => {
                self.show_toast("当前 Agent 暂不支持运行中直接插话，已置顶待发送队列", cx);
            }
        }
    }

    /// Sends a clicked interactive multiple-choice option directly to the owning slot's session.
    pub(crate) fn submit_quick_choice_for(
        &mut self,
        slot: TimelineSlot,
        choice_text: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = choice_text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(sid) = self.session_id_for(slot) else {
            return;
        };
        if self.command_busy.contains(&sid) {
            self.show_toast("请等待当前指令完成", cx);
            return;
        }
        if slot == TimelineSlot::Main {
            self.banner_message = None;
        }
        let queued = self
            .service
            .spawn_send_prompt(sid, trimmed.to_owned(), Vec::new());
        if queued {
            self.show_toast("已加入待发送队列，当前轮次完成后自动发送", cx);
        }
        if slot == TimelineSlot::Bot {
            self.sync_bot_dock_seen();
        }
        self.scroll_timeline_to_bottom_for(slot, cx);
    }

    pub fn select_multi_choice_option(
        &mut self,
        key: String,
        question_count: usize,
        q_idx: usize,
        option_number: usize,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .pending_choice_selections
            .entry(key)
            .or_insert_with(|| vec![None; question_count]);
        if entry.len() != question_count {
            entry.resize(question_count, None);
        }
        if q_idx < entry.len() {
            entry[q_idx] = Some(option_number);
        }
        cx.notify();
    }

    pub fn select_all_recommended_choices(
        &mut self,
        key: String,
        recommended: Vec<Option<usize>>,
        cx: &mut Context<Self>,
    ) {
        let entry = self
            .pending_choice_selections
            .entry(key)
            .or_insert_with(|| vec![None; recommended.len()]);
        if entry.len() != recommended.len() {
            entry.resize(recommended.len(), None);
        }
        for (slot, rec) in entry.iter_mut().zip(recommended) {
            if let Some(num) = rec {
                *slot = Some(num);
            }
        }
        cx.notify();
    }

    pub(crate) fn submit_multi_choice_answers_for(
        &mut self,
        slot: TimelineSlot,
        key: &str,
        questions: &[(String, Vec<(usize, String)>)],
        cx: &mut Context<Self>,
    ) {
        let selections = self
            .pending_choice_selections
            .get(key)
            .cloned()
            .unwrap_or_else(|| vec![None; questions.len()]);
        let unanswered: Vec<usize> = (0..questions.len())
            .filter(|&i| selections.get(i).copied().flatten().is_none())
            .map(|i| i + 1)
            .collect();
        if !unanswered.is_empty() {
            let list = unanswered
                .iter()
                .map(|n| format!("Q{n}"))
                .collect::<Vec<_>>()
                .join("、");
            self.show_toast(format!("请先完成所有问题的选择（未选：{list}）"), cx);
            return;
        }

        let mut lines = Vec::with_capacity(questions.len());
        for (i, (_prompt, options)) in questions.iter().enumerate() {
            if let Some(chosen_num) = selections.get(i).copied().flatten()
                && let Some((_, label)) = options.iter().find(|(n, _)| *n == chosen_num)
            {
                lines.push(format!("A{}: [{}] {}", i + 1, chosen_num, label));
            }
        }
        if lines.is_empty() {
            return;
        }
        self.pending_choice_selections.remove(key);
        self.submit_quick_choice_for(slot, lines.join("\n"), cx);
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_composer_for(TimelineSlot::Main, window, cx);
    }

    pub(crate) fn focus_composer_for(
        &mut self,
        slot: TimelineSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if slot == TimelineSlot::Main {
            self.flush_pending_main_composer_text(window, cx);
        }
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.focus(window, cx);
        });
    }

    fn try_run_meta_command_for(
        &mut self,
        slot: TimelineSlot,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let cmd = raw.trim().to_ascii_lowercase();
        if !cmd.starts_with('/') {
            return false;
        }
        if !self.pending_images_for(slot).is_empty()
            && (is_ui_meta_command(&cmd[1..])
                || (slot == TimelineSlot::Main
                    && !self.current_agent_actions().is_empty()
                    && crate::views::commands::split_command(raw).is_some()))
        {
            self.show_toast("请移除附件后再执行指令", cx);
            return true;
        }
        match cmd.as_str() {
            "/usage" => {
                self.clear_composer_after_meta_for(slot, window, cx);
                self.open_usage_modal(cx);
                true
            }
            "/mcp" => {
                self.clear_composer_after_meta_for(slot, window, cx);
                self.open_mcp_modal(cx);
                true
            }
            "/diff" => {
                self.clear_composer_after_meta_for(slot, window, cx);
                self.open_inspector_tab(InspectorTab::Changes, cx);
                true
            }
            "/new" => {
                self.clear_composer_after_meta_for(slot, window, cx);
                match slot {
                    TimelineSlot::Main => self.open_new_session_modal_for_current(window, cx),
                    TimelineSlot::Bot => self.reset_bot_conversation(window, cx),
                }
                true
            }
            _ => {
                if slot == TimelineSlot::Main {
                    self.try_agent_command(raw, window, cx)
                } else {
                    false
                }
            }
        }
    }

    pub(crate) fn clear_composer_after_meta(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_composer_after_meta_for(TimelineSlot::Main, window, cx);
    }

    fn clear_composer_after_meta_for(
        &mut self,
        slot: TimelineSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer_history_for_mut(slot).reset();
        self.slash_selection_for_mut(slot).reset();
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
    }

    pub(crate) fn cancel_turn_for(&mut self, slot: TimelineSlot, cx: &mut Context<Self>) {
        if let Some(sid) = self.session_id_for(slot)
            && let Err(err) = self.service.cancel_turn(&sid)
        {
            if slot == TimelineSlot::Bot {
                self.show_toast(format!("停止 Bot 执行失败：{err}"), cx);
            } else {
                self.banner_message = Some(format!("中断失败: {err}"));
                cx.notify();
            }
        }
    }

    pub fn respond_permission_for_session(
        &mut self,
        session_id: &str,
        request_id: RpcId,
        option_id: String,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = self
            .service
            .respond_permission(session_id, request_id, &option_id)
        {
            self.banner_message = Some(format!("发送审批结果失败: {err}"));
            cx.notify();
        }
    }

    pub fn set_config(&mut self, config_id: ConfigKey, value: String, cx: &mut Context<Self>) {
        self.set_config_for(TimelineSlot::Main, config_id, value, cx);
    }

    pub(crate) fn set_config_for(
        &mut self,
        slot: TimelineSlot,
        config_id: ConfigKey,
        value: String,
        cx: &mut Context<Self>,
    ) {
        let sid = match slot {
            TimelineSlot::Main => match self.selected_session_id.clone() {
                Some(sid) => sid,
                None => return,
            },
            TimelineSlot::Bot => match self.ensure_bot_session_ready(cx) {
                Some(sid) => sid,
                None => return,
            },
        };
        if config_id == ConfigKey::Mode
            && self
                .service
                .provider(self.scope_for(slot).0)
                .full_access_mode()
                == Some(value.as_str())
        {
            self.active_modal = Some(ActiveModal::SessionAction {
                sid,
                dialog: CommandDialog::FullAccess(value),
            });
        } else {
            self.service.spawn_set_config_option(sid, config_id, value);
        }
        cx.notify();
    }

    pub(crate) fn switch_agent_for(
        &mut self,
        slot: TimelineSlot,
        kind: aio_agent::AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match slot {
            TimelineSlot::Main => self.switch_active_session_agent(kind, window, cx),
            TimelineSlot::Bot => self.switch_bot_agent_kind(kind, cx),
        }
    }

    pub(crate) fn apply_slash_command_for(
        &mut self,
        slot: TimelineSlot,
        cmd_name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let full = command_text(cmd_name);
        if self.try_run_meta_command_for(slot, &full, window, cx) {
            return;
        }
        self.complete_slash_command_for(slot, full, window, cx);
    }

    pub(super) fn complete_slash_command_for(
        &mut self,
        slot: TimelineSlot,
        full: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slash_selection_for_mut(slot).reset();
        let text = format!("{full} ");
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            st.set_value(text, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    /// Returns filtered, relevance-sorted slash commands when composer starts with `/<prefix>`.
    pub(crate) fn current_slash_suggestions_for(
        &self,
        slot: TimelineSlot,
        cx: &Context<Self>,
    ) -> Vec<SlashCommandInfo> {
        // 历史翻页回显期间不弹补全菜单，避免回显到 `/cmd` 时截走后续 ↑/↓ 翻页按键。
        if self.composer_history_for(slot).is_browsing() {
            return Vec::new();
        }
        // Zero-copy fast path on Rope: skip allocation whenever draft doesn't start with `/<token>`.
        let prefix = {
            let rope = self.composer_input_for(slot).read(cx).text();
            if rope.len() == 0 {
                return Vec::new();
            }
            let mut found_slash = false;
            let mut token = String::new();
            for chunk in rope.chunks() {
                for ch in chunk.chars() {
                    if !found_slash {
                        if ch.is_whitespace() {
                            continue;
                        }
                        if ch == '/' {
                            found_slash = true;
                            continue;
                        }
                        return Vec::new();
                    }
                    if ch.is_whitespace() {
                        return Vec::new();
                    }
                    token.push(ch);
                }
            }
            if !found_slash {
                return Vec::new();
            }
            token
        };

        let q = prefix.to_lowercase();
        let mut source = default_meta_commands();
        let sid_opt = self.session_id_for(slot);
        let session_meta = sid_opt.as_deref().and_then(|sid| {
            self.service
                .with_session(sid, |s| (s.config.fast_mode, s.commands.clone()))
        });
        if slot == TimelineSlot::Main {
            let fast = session_meta
                .as_ref()
                .is_some_and(|(fast_mode, _)| *fast_mode == Some(true));
            source.extend(crate::views::commands::agent_actions(
                self.current_agent_actions(),
                fast,
            ));
            if sid_opt
                .as_ref()
                .is_some_and(|sid| self.side_parents.contains_key(sid))
            {
                source.push(SlashCommandInfo {
                    name: "back".into(),
                    description: "返回原会话".into(),
                });
            }
        }
        let mut seen: HashSet<String> = source.iter().map(|c| c.name.to_lowercase()).collect();
        let agent_cmds = session_meta.map(|(_, cmds)| cmds).unwrap_or_default();
        let (kind, proj) = self.scope_for(slot);
        let report_cmds = self.service.agent_report(kind, proj.as_deref()).commands;
        for cmd in agent_cmds.into_iter().chain(report_cmds) {
            if seen.insert(cmd.name.to_lowercase()) {
                source.push(cmd);
            }
        }

        let mut matches: Vec<(u8, SlashCommandInfo)> = source
            .into_iter()
            .filter_map(|cmd| {
                let name_l = cmd.name.to_lowercase();
                if q.is_empty() || name_l.starts_with(&q) {
                    Some((0, cmd))
                } else if name_l.contains(&q) {
                    Some((1, cmd))
                } else if cmd.description.to_lowercase().contains(&q) {
                    Some((2, cmd))
                } else {
                    None
                }
            })
            .collect();

        matches.sort_by_key(|(rank, cmd)| (*rank, !cmd.name.eq_ignore_ascii_case(&q)));
        matches.into_iter().map(|(_, cmd)| cmd).collect()
    }

    /// Extracts trailing `@<query>` token at the end of composer text for file autocomplete.
    pub(crate) fn active_at_query_for(
        &self,
        slot: TimelineSlot,
        cx: &Context<Self>,
    ) -> Option<(usize, String)> {
        if self.composer_history_for(slot).is_browsing() {
            return None;
        }
        // Zero-copy fast path on Rope: skip materializing draft string when no `@` is present.
        let rope = self.composer_input_for(slot).read(cx).text();
        if rope.len() == 0 || !rope.chunks().any(|chunk| chunk.contains('@')) {
            return None;
        }
        let draft = rope.to_string();
        let at_pos = draft.rfind('@')?;
        if at_pos > 0 {
            let prev = draft[..at_pos].chars().next_back()?;
            if !prev.is_whitespace() {
                return None;
            }
        }
        let query = &draft[at_pos + 1..];
        if query.contains(char::is_whitespace) {
            return None;
        }
        Some((at_pos, query.to_string()))
    }

    /// Populates the `@` workspace file list off the UI thread so typing `@` never blocks GPUI.
    pub(crate) fn ensure_at_file_cache_for(&mut self, slot: TimelineSlot, cx: &mut Context<Self>) {
        let Some(cwd) = self
            .session_id_for(slot)
            .as_deref()
            .and_then(|sid| self.service.session_record(sid))
            .map(|r| r.cwd)
            .or_else(|| {
                self.project_id_for(slot)
                    .as_deref()
                    .and_then(|pid| self.service.get_project(pid))
                    .map(|p| p.root_path)
            })
        else {
            return;
        };
        let already_cached = self
            .at_file_cache
            .as_ref()
            .is_some_and(|(cached_cwd, _)| cached_cwd == &cwd);
        let already_inflight = self.at_file_cache_inflight_cwd.as_deref() == Some(cwd.as_str());
        if already_cached || already_inflight {
            return;
        }
        self.at_file_cache_inflight_cwd = Some(cwd.clone());
        self.at_file_cache_seq = self.at_file_cache_seq.wrapping_add(1);
        let seq = self.at_file_cache_seq;
        let rt = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let cwd_walk = cwd.clone();
            let files = rt
                .spawn_blocking(move || list_workspace_files(&cwd_walk, 1200))
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |app, cx| {
                if app.at_file_cache_seq == seq {
                    app.at_file_cache = Some((cwd, files));
                    app.at_file_cache_inflight_cwd = None;
                    app.at_mentions_revision = app.at_mentions_revision.wrapping_add(1);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn remove_pending_context_ref_for(
        &mut self,
        slot: TimelineSlot,
        idx: usize,
        cx: &mut Context<Self>,
    ) {
        let refs = self.pending_context_refs_for_mut(slot);
        if idx < refs.len() {
            refs.remove(idx);
            cx.notify();
        }
    }

    pub(crate) fn clear_pending_context_refs_for(
        &mut self,
        slot: TimelineSlot,
        cx: &mut Context<Self>,
    ) {
        let refs = self.pending_context_refs_for_mut(slot);
        if !refs.is_empty() {
            refs.clear();
            cx.notify();
        }
    }

    pub(crate) fn insert_at_trigger_for(
        &mut self,
        slot: TimelineSlot,
        trigger: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_at_file_cache_for(slot, cx);
        self.slash_selection_for_mut(slot).reset();
        self.composer_input_for(slot).clone().update(cx, |st, cx| {
            let cur = st.value().to_string();
            let next = if cur.is_empty() || cur.ends_with(char::is_whitespace) {
                format!("{cur}{trigger}")
            } else {
                format!("{cur} {trigger}")
            };
            st.set_value(next, window, cx);
            st.focus(window, cx);
        });
        cx.notify();
    }

    pub(crate) fn current_at_mentions_for(
        &self,
        slot: TimelineSlot,
        cx: &Context<Self>,
    ) -> Vec<AtMentionSuggestion> {
        let Some((_, query)) = self.active_at_query_for(slot, cx) else {
            return Vec::new();
        };
        let sid = self.session_id_for(slot);
        let pid = self.project_id_for(slot);
        let expected_cwd = sid
            .as_deref()
            .and_then(|s| self.service.session_record(s))
            .map(|r| r.cwd)
            .or_else(|| {
                pid.as_deref()
                    .and_then(|p| self.service.get_project(p))
                    .map(|p| p.root_path)
            });
        let files = self
            .at_file_cache
            .as_ref()
            .filter(|(cached_cwd, _)| expected_cwd.as_deref() == Some(cached_cwd.as_str()))
            .map(|(_, f)| f.as_slice())
            .unwrap_or(&[]);
        if let Some(memo) = self.at_mentions_cache_for(slot).borrow().as_ref()
            && memo.session_id == sid
            && memo.project_id == pid
            && memo.query == query
            && memo.files_len == files.len()
            && memo.revision == self.at_mentions_revision
        {
            return memo.items.clone();
        }
        let todos = self.service.list_todos(None);
        let hosts = self.hosts.read(cx).list_hosts();
        let dbs = self.sql.read(cx).list_mention_targets();
        let secrets = self.service.list_vault_entries();
        let sessions = self.service.list_mentionable_sessions(sid.as_deref());
        let items = build_at_mention_suggestions(
            &query,
            &todos,
            hosts,
            &dbs,
            &secrets,
            &sessions,
            pid.as_deref(),
            files,
        );
        *self.at_mentions_cache_for(slot).borrow_mut() = Some(AtMentionsMemo {
            session_id: sid,
            project_id: pid,
            query,
            files_len: files.len(),
            revision: self.at_mentions_revision,
            items: items.clone(),
        });
        items
    }

    pub(crate) fn apply_at_mention_for(
        &mut self,
        slot: TimelineSlot,
        item: &AtMentionSuggestion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.composer_input_for(slot).read(cx).value().to_string();
        match item {
            AtMentionSuggestion::Todo(todo) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Todo(todo.clone());
                let refs = self.pending_context_refs_for_mut(slot);
                if !refs.iter().any(|existing| existing.same_target(&target)) {
                    refs.push(target);
                }
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!("已挂载需求「{}」（发送时自动注入完整需求上下文）", todo.title),
                    cx,
                );
            }
            AtMentionSuggestion::Session(sess) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Session(sess.clone());
                let refs = self.pending_context_refs_for_mut(slot);
                if !refs.iter().any(|existing| existing.same_target(&target)) {
                    refs.push(target);
                }
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!(
                        "已挂载会话「{}」（{} 轮，发送时自动注入上下文）",
                        sess.title, sess.turn_count
                    ),
                    cx,
                );
            }
            AtMentionSuggestion::File(rel_path) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    format!("{}@{} ", &draft[..at_pos], rel_path)
                } else {
                    format!("{draft}@{rel_path} ")
                };
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
            }
            AtMentionSuggestion::Host(host) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Host(host.clone());
                let refs = self.pending_context_refs_for_mut(slot);
                if !refs.iter().any(|existing| existing.same_target(&target)) {
                    refs.push(target);
                }
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!("已挂载主机「{}」（仅传元数据，凭据由本地 MCP 托管执行）", host.name),
                    cx,
                );
            }
            AtMentionSuggestion::Database(db) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                let target = PendingContextRef::Database(db.clone());
                let refs = self.pending_context_refs_for_mut(slot);
                if !refs.iter().any(|existing| existing.same_target(&target)) {
                    refs.push(target);
                }
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.show_toast(
                    format!("已挂载数据库「{}」（仅传元数据，凭据由本地 MCP 托管执行）", db.name),
                    cx,
                );
            }
            AtMentionSuggestion::Secret(entry) => {
                let replaced = if let Some((at_pos, _)) = self.active_at_query_for(slot, cx) {
                    draft[..at_pos].to_string()
                } else {
                    draft
                };
                self.slash_selection_for_mut(slot).reset();
                self.composer_input_for(slot).clone().update(cx, |st, cx| {
                    st.set_value(replaced, window, cx);
                    st.focus(window, cx);
                });
                self.attach_vault_entry_to_slot(slot, entry.clone(), window, cx);
            }
        }
        cx.notify();
    }
}
