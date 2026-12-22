use std::collections::HashMap;
use std::sync::Arc;

use aio_agent::{AgentEvent, AgentKind, Connection, PromptInput, SessionConfigState, Target};
use anyhow::{Context, Result, anyhow, bail};

use super::{SwitchAgentOutcome, WorkbenchService, select_reject_option};
use crate::models::{NoticeLevel, SessionStatus, TimelineItem, WorkbenchEvent};

impl WorkbenchService {
    pub fn set_handoff_mode(&self, mode: crate::HandoffMode) -> Result<()> {
        let mut settings = self.agent_settings();
        if settings.handoff_mode == mode {
            return Ok(());
        }
        settings.handoff_mode = mode;
        self.save_agent_settings(settings)
    }

    pub fn set_handoff_auto_turns(&self, turns: usize) -> Result<()> {
        let clamped = crate::clamp_handoff_threshold(turns);
        let mut settings = self.agent_settings();
        if settings.handoff_auto_turns == clamped {
            return Ok(());
        }
        settings.handoff_auto_turns = clamped;
        self.save_agent_settings(settings)
    }

    /// Initiates an in-place Agent switch honoring the configured [`crate::HandoffMode`].
    /// Either switches immediately or asks the outgoing Agent for an automatic handoff summary
    /// first and switches as soon as that summary turn completes (with automatic fallback on error).
    pub fn request_switch_session_agent(
        self: &Arc<Self>,
        session_id: &str,
        target: AgentKind,
    ) -> Result<SwitchAgentOutcome> {
        let _ = self.require_enabled(target)?;
        let (from_kind, pre_timeline) = {
            let guard = self.sessions.read().expect("sessions lock");
            let snap = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            ) {
                bail!("请等待当前执行轮次结束或中断后再切换 Agent");
            }
            if snap.record.agent_kind == target {
                return Ok(SwitchAgentOutcome::Switched { inherited_turns: 0 });
            }
            (snap.record.agent_kind, snap.timeline.clone())
        };

        let synced_len = self
            .agent_threads
            .read()
            .expect("agent_threads lock")
            .get(session_id)
            .and_then(|m| m.get(&target))
            .map(|st| st.synced_timeline_len)
            .unwrap_or(0);
        let unsynced_turns = crate::handoff::count_handoff_turns(&pre_timeline, synced_len);
        let settings = self.agent_settings();

        if !settings
            .handoff_mode
            .should_auto_summarize(unsynced_turns, settings.handoff_auto_turns)
        {
            let inherited_turns = self.switch_session_agent(session_id, target)?;
            return Ok(SwitchAgentOutcome::Switched { inherited_turns });
        }

        // Automatically ask the outgoing Agent to author a structured handoff summary,
        // then switch to `target` as soon as the turn finishes (or fall back on error/cancel).
        {
            self.session_ref_summaries
                .write()
                .expect("session_ref_summaries lock")
                .remove(session_id);
        }
        if let Err(err) = self.repo.delete_session_ref_summary(session_id) {
            tracing::warn!(%err, session_id, "failed to delete cached session summary");
        }
        {
            self.pending_handoff_switches
                .lock()
                .unwrap()
                .insert(session_id.to_owned(), target);
            self.in_flight_turns
                .lock()
                .unwrap()
                .insert(session_id.to_owned(), 1);
        }
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Running;
            s.record.last_error = None;
            s.timeline_mut().push(TimelineItem::SystemNotice {
                level: NoticeLevel::Info,
                message: format!(
                    "正在由 {} 自动生成交接摘要，完成后切换至 {}…",
                    from_kind.name(),
                    target.name()
                ),
            });
        });
        self.persist_session(session_id);

        let this = Arc::clone(self);
        let sid = session_id.to_owned();
        let prompt_text = crate::handoff::build_handoff_summary_prompt(target);
        self.runtime.spawn(async move {
            let send_res: Result<()> = async {
                this.ensure_connected(&sid).await?;
                this.mutate_session(&sid, |s| {
                    s.record.status = SessionStatus::Running;
                    s.record.last_error = None;
                });
                let (client, native_id) = {
                    let guard = this.live.read().expect("live lock");
                    let live = guard
                        .get(&sid)
                        .ok_or_else(|| anyhow!("session disconnected"))?;
                    (Arc::clone(&live.client), live.native_session_id.clone())
                };
                client
                    .prompt(
                        &native_id,
                        PromptInput {
                            text: prompt_text,
                            images: Vec::new(),
                        },
                    )
                    .await?;
                Ok(())
            }
            .await;

            if let Err(err) = send_res {
                tracing::warn!(%err, session_id = %sid, "auto handoff summary failed; falling back to local switch");
                this.complete_pending_handoff_switch(&sid, true);
            }
        });

        Ok(SwitchAgentOutcome::SummarizingBeforeSwitch {
            from: from_kind,
            to: target,
            unsynced_turns,
        })
    }

    pub(super) fn complete_pending_handoff_switch(&self, session_id: &str, fallback: bool) -> bool {
        let Some(target) = self
            .pending_handoff_switches
            .lock()
            .unwrap()
            .remove(session_id)
        else {
            return false;
        };
        self.in_flight_turns.lock().unwrap().remove(session_id);
        self.mutate_session(session_id, |s| {
            s.record.status = SessionStatus::Idle;
            if fallback {
                s.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Warning,
                    message: format!(
                        "交接摘要未完成，已自动降级为本地上下文切换至 {}",
                        target.name()
                    ),
                });
            }
        });
        match self.switch_session_agent(session_id, target) {
            Ok(inherited_turns) => {
                let _ = self.events_tx.send(WorkbenchEvent::AgentAutoSwitched {
                    session_id: session_id.to_owned(),
                    to: target,
                    inherited_turns,
                    fallback,
                });
            }
            Err(err) => {
                tracing::warn!(%err, session_id = %session_id, "auto handoff final switch failed");
                self.record_session_error(session_id, format!("自动切换 Agent 失败：{err}"));
            }
        }
        true
    }

    /// Switches the active Agent inside an existing session (in-place handoff).
    /// Preserves the outgoing Agent's backend thread ID and synced timeline watermark, restores
    /// the incoming Agent's prior thread (if any), and records how many unsynced turns will be
    /// incrementally handed off on the next prompt.
    pub fn switch_session_agent(&self, session_id: &str, target: AgentKind) -> Result<usize> {
        let defaults = self.require_enabled(target)?;
        let (from_kind, from_native, pre_timeline) = {
            let guard = self.sessions.read().expect("sessions lock");
            let snap = guard
                .get(session_id)
                .ok_or_else(|| anyhow!("session not found: {session_id}"))?;
            if matches!(
                snap.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            ) {
                bail!("请等待当前执行轮次结束或中断后再切换 Agent");
            }
            if snap.record.agent_kind == target {
                return Ok(0);
            }
            (
                snap.record.agent_kind,
                snap.record.native_session_id.clone(),
                snap.timeline.clone(),
            )
        };

        // Tear down the outgoing Agent process cleanly before swapping.
        let _ = self.disconnect_session(session_id);

        let outgoing_state = crate::AgentThreadState {
            native_session_id: from_native,
            synced_timeline_len: pre_timeline.len(),
        };
        let target_state = {
            let mut threads = self.agent_threads.write().expect("agent_threads lock");
            let per_sess = threads.entry(session_id.to_owned()).or_default();
            per_sess.insert(from_kind, outgoing_state.clone());
            per_sess.get(&target).cloned().unwrap_or_default()
        };

        let inherited_turns =
            crate::handoff::count_handoff_turns(&pre_timeline, target_state.synced_timeline_len);
        let provider_options = self.provider(target).options();

        self.mutate_session(session_id, |s| {
            s.record.agent_kind = target;
            s.record.native_session_id = target_state.native_session_id.clone();
            s.record.model_id = defaults.model.clone();
            s.record.thought_level = defaults.effort.clone();
            s.record.mode_id = defaults.mode.clone();
            s.record.status = SessionStatus::Idle;
            s.record.last_error = None;
            s.config = SessionConfigState {
                mode: defaults.mode.clone(),
                model: defaults.model.clone(),
                thought_level: defaults.effort.clone(),
                ..provider_options
            };
            s.commands.clear();
            s.pending_permissions.clear();
            s.connected = false;
            if !s.timeline.is_empty() {
                s.timeline_mut().push(TimelineItem::AgentSwitched {
                    from: from_kind,
                    to: target,
                    inherited_turns,
                });
            }
        });
        self.persist_session(session_id);
        if let Err(err) = self
            .repo
            .upsert_session_agent_thread(session_id, from_kind, &outgoing_state)
        {
            tracing::warn!(%err, session_id, "failed to persist outgoing agent thread state");
        }
        let _ = self.events_tx.send(WorkbenchEvent::SessionsChanged);
        Ok(inherited_turns)
    }

    /// Lists all non-archived, non-Wiki sessions with at least 1 conversational turn so the
    /// composer `@会话` popup can reference them across projects (excluding the active session).
    pub fn list_mentionable_sessions(
        &self,
        exclude_session_id: Option<&str>,
    ) -> Vec<crate::SessionMentionInfo> {
        let project_names: HashMap<String, String> = self
            .projects
            .read()
            .expect("projects lock")
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let sessions = self.sessions.read().expect("sessions lock");
        let mut items: Vec<crate::SessionMentionInfo> = sessions
            .values()
            .filter(|snap| {
                !snap.record.archived
                    && snap.record.project_id != crate::WIKI_PROJECT_ID
                    && exclude_session_id != Some(snap.record.id.as_str())
            })
            .filter_map(|snap| {
                let turn_count = crate::count_handoff_turns(&snap.timeline, 0);
                if turn_count == 0 {
                    return None;
                }
                let project_name = project_names
                    .get(&snap.record.project_id)
                    .cloned()
                    .unwrap_or_default();
                Some(crate::SessionMentionInfo {
                    id: snap.record.id.clone(),
                    title: snap.record.title.clone(),
                    project_id: snap.record.project_id.clone(),
                    project_name,
                    agent_kind: snap.record.agent_kind,
                    worktree_branch: snap.record.worktree_branch.clone(),
                    turn_count,
                    pinned: snap.record.pinned,
                    updated_at: snap.record.updated_at.clone(),
                })
            })
            .collect();
        items.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items
    }

    /// Resolves a referenced session into a `<referenced_session>` wire block.
    /// Honors the shared `HandoffMode` + `handoff_auto_turns` settings: short sessions return
    /// immediately; long sessions check the SQLite summary cache keyed by `timeline_len` and
    /// run an ephemeral read-only AI distillation on cache miss (falling back cleanly on error).
    pub async fn resolve_referenced_session_context(
        self: &Arc<Self>,
        requester_session_id: &str,
        target_session_id: &str,
    ) -> Option<String> {
        let target_snap = self.session_snapshot(target_session_id)?;
        let project_name = self
            .get_project(&target_snap.record.project_id)
            .map(|p| p.name)
            .unwrap_or_default();
        let turn_count = crate::count_handoff_turns(&target_snap.timeline, 0);
        if turn_count == 0 {
            return None;
        }
        let timeline_len = target_snap.timeline.len();
        let title = target_snap.record.title.clone();
        let source_cwd = target_snap.record.cwd.clone();

        let cached_hit = self
            .session_ref_summaries
            .read()
            .expect("session_ref_summaries lock")
            .get(target_session_id)
            .filter(|c| c.timeline_len == timeline_len && !c.summary.trim().is_empty())
            .map(|c| c.summary.clone());

        if let Some(summary) = cached_hit {
            return crate::build_referenced_session_context(
                &title,
                &project_name,
                Some(&source_cwd),
                &target_snap.timeline,
                Some(&summary),
            );
        }

        let settings = self.agent_settings();
        if settings
            .handoff_mode
            .should_auto_summarize(turn_count, settings.handoff_auto_turns)
        {
            self.mutate_session(requester_session_id, |s| {
                s.timeline_mut().push(TimelineItem::SystemNotice {
                    level: NoticeLevel::Info,
                    message: format!(
                        "正在提炼引用会话「{title}」（{turn_count} 轮）的核心结论并缓存…"
                    ),
                });
            });
            match self
                .distill_session_ephemeral(
                    requester_session_id,
                    &title,
                    &project_name,
                    &source_cwd,
                    &target_snap.timeline,
                )
                .await
            {
                Ok(summary) if !summary.trim().is_empty() => {
                    let cached = crate::CachedSessionSummary {
                        timeline_len,
                        summary: summary.clone(),
                        updated_at: chrono::Utc::now().to_rfc3339(),
                    };
                    {
                        self.session_ref_summaries
                            .write()
                            .expect("session_ref_summaries lock")
                            .insert(target_session_id.to_owned(), cached.clone());
                    }
                    if let Err(err) = self
                        .repo
                        .upsert_session_ref_summary(target_session_id, &cached)
                    {
                        tracing::warn!(%err, target_session_id, "failed to persist session ref summary");
                    }
                    return crate::build_referenced_session_context(
                        &title,
                        &project_name,
                        Some(&source_cwd),
                        &target_snap.timeline,
                        Some(&summary),
                    );
                }
                Ok(_) => {
                    tracing::warn!(target_session_id, "ephemeral session distill returned empty summary");
                }
                Err(err) => {
                    tracing::warn!(%err, target_session_id, "ephemeral session distill failed; falling back to local extract");
                    self.mutate_session(requester_session_id, |s| {
                        s.timeline_mut().push(TimelineItem::SystemNotice {
                            level: NoticeLevel::Warning,
                            message: format!(
                                "提炼引用会话「{title}」失败，已自动降级为本地分层上下文"
                            ),
                        });
                    });
                }
            }
        }

        crate::build_referenced_session_context(
            &title,
            &project_name,
            Some(&source_cwd),
            &target_snap.timeline,
            None,
        )
    }

    async fn distill_session_ephemeral(
        self: &Arc<Self>,
        requester_session_id: &str,
        title: &str,
        project_name: &str,
        source_cwd: &str,
        timeline: &[TimelineItem],
    ) -> Result<String> {
        let prompt_text =
            crate::build_session_distill_prompt(title, project_name, Some(source_cwd), timeline)
                .context("引用会话无有效内容")?;
        let req_snap = self
            .session_snapshot(requester_session_id)
            .context("当前会话不存在")?;
        let project = self
            .get_project(&req_snap.record.project_id)
            .context("项目不存在")?;
        let settings = self.agent_settings();
        let kind = if settings
            .agents
            .get(&req_snap.record.agent_kind)
            .is_some_and(|c| c.enabled)
        {
            req_snap.record.agent_kind
        } else {
            settings.default
        };
        let binary = self.binary(kind, &project.env).await?;
        let cwd = req_snap.record.cwd.clone();

        let Connection { client, mut events } = self
            .provider(kind)
            .connect(Target {
                env: &project.env,
                binary: &binary,
                cwd: &cwd,
            })
            .await?;

        let run_result: Result<String> = tokio::time::timeout(
            std::time::Duration::from_secs(75),
            async {
                let _ = client.start(&cwd, None).await?;
                let mut native_id = None;
                while let Ok(ev) = events.try_recv() {
                    if let AgentEvent::SessionInitialized { session_id, .. } = ev {
                        native_id = Some(session_id);
                    }
                }
                let native_id = native_id.context("临时提炼会话未返回会话 ID")?;
                let client_for_events = Arc::clone(&client);
                let collector = tokio::spawn(async move {
                    let mut buf = String::new();
                    while let Some(ev) = events.recv().await {
                        match ev {
                            AgentEvent::MessageDelta { text, .. } => buf.push_str(&text),
                            AgentEvent::PermissionRequested { request } => {
                                if let Some(reject) = select_reject_option(&request) {
                                    let _ = client_for_events
                                        .respond_permission(request.request_id, &reject);
                                }
                            }
                            AgentEvent::TurnFinished { .. } | AgentEvent::ProcessExited { .. } => {
                                break;
                            }
                            _ => {}
                        }
                    }
                    buf
                });
                client
                    .prompt(
                        &native_id,
                        PromptInput {
                            text: prompt_text,
                            images: Vec::new(),
                        },
                    )
                    .await?;
                let collected = collector.await.unwrap_or_default();
                Ok(collected.trim().to_owned())
            },
        )
        .await
        .context("提炼引用会话超时")
        .and_then(|res| res);

        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), client.shutdown()).await;
        run_result
    }

    pub(super) fn sync_active_agent_thread_progress(&self, session_id: &str) {
        let Some((agent_kind, native_session_id, timeline_len)) =
            self.with_session(session_id, |snap| {
                (
                    snap.record.agent_kind,
                    snap.record.native_session_id.clone(),
                    snap.timeline.len(),
                )
            })
        else {
            return;
        };
        let state = crate::AgentThreadState {
            native_session_id,
            synced_timeline_len: timeline_len,
        };
        {
            let mut threads = self.agent_threads.write().expect("agent_threads lock");
            threads
                .entry(session_id.to_owned())
                .or_default()
                .insert(agent_kind, state.clone());
        }
        if let Err(err) = self
            .repo
            .upsert_session_agent_thread(session_id, agent_kind, &state)
        {
            tracing::warn!(%err, session_id, "failed to persist session agent thread");
        }
    }
}
