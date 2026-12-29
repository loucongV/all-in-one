//! Global right-side docked Orchestrator Bot ("Bot") workspace panel.
//!
//! Backed by a first-class persistent AIO Agent session (`BOT_PROJECT_ID`) living in
//! `<app_data_dir>/bot-workspace`, with exclusive access to AIO's in-process MCP server
//! (`aio_orchestrator`). Mounts the exact same unified conversation component
//! (`render_conversation_body(TimelineSlot::Bot, ...)`) as AIO's main Agent stage while
//! staying completely independent of the left-side active coding session.

use std::rc::Rc;

use aio_agent::AgentKind;
use aio_platform::ExecutionEnv;
use aio_workbench::{
    BOT_PROJECT_ID, PromptDelivery, RemoteConnectionState, SessionStatus, SessionViewSnapshot,
    SwitchAgentOutcome,
};
use gpui::{
    AnyElement, Context, FollowMode, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Sizable,
    button::{Button, ButtonVariants},
};

use crate::app_view::{AioApp, DomainTab, ResizeTarget};
use crate::theme::*;
use crate::ui::{BadgeTone, badge};
use crate::views::agent_stage::{ComposerContext, TimelineSlot};

impl AioApp {
    fn with_active_bot_session<R>(&self, f: impl FnOnce(&SessionViewSnapshot) -> R) -> Option<R> {
        if let Some(sid) = self.bot_session_id.as_deref()
            && let Some(res) = self
                .service
                .with_session(sid, |s| (!s.record.archived).then(|| f(s)))
                .flatten()
        {
            return Some(res);
        }
        None
    }

    pub(crate) fn active_bot_session_snapshot(&self) -> Option<SessionViewSnapshot> {
        self.bot_session_id
            .as_deref()
            .and_then(|sid| self.service.session_snapshot(sid))
            .filter(|s| !s.record.archived)
            .or_else(|| {
                self.service
                    .list_sessions(Some(BOT_PROJECT_ID))
                    .into_iter()
                    .find(|s| !s.archived)
                    .and_then(|r| self.service.session_snapshot(&r.id))
            })
    }

    pub fn is_bot_session_running(&self) -> bool {
        self.with_active_bot_session(|s| {
            matches!(
                s.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            )
        })
        .unwrap_or(false)
    }

    pub fn bot_dock_unread_count(&self) -> usize {
        if self.bot_dock_open {
            return 0;
        }
        let total = self
            .with_active_bot_session(|s| s.timeline.len())
            .unwrap_or(0);
        total.saturating_sub(self.bot_dock_seen_timeline_len)
    }

    pub fn sync_bot_dock_seen(&mut self) {
        if let Some((sid, len)) =
            self.with_active_bot_session(|s| (s.record.id.clone(), s.timeline.len()))
        {
            self.bot_session_id = Some(sid);
            self.bot_dock_seen_timeline_len = len;
        } else if let Some(snap) = self.active_bot_session_snapshot() {
            self.bot_session_id = Some(snap.record.id);
            self.bot_dock_seen_timeline_len = snap.timeline.len();
        }
    }

    pub(crate) fn ensure_bot_session_ready(&mut self, cx: &mut Context<Self>) -> Option<String> {
        if let Some(snap) = self.active_bot_session_snapshot() {
            let sid = snap.record.id.clone();
            self.bot_session_id = Some(sid.clone());
            if !snap.connected {
                self.connect_session(sid.clone(), cx);
            }
            return Some(sid);
        }
        match self.service.ensure_active_bot_session() {
            Ok(rec) => {
                self.bot_session_id = Some(rec.id.clone());
                self.connect_session(rec.id.clone(), cx);
                self.service
                    .refresh_agent(rec.agent_kind, Some(BOT_PROJECT_ID.to_owned()), false);
                Some(rec.id)
            }
            Err(err) => {
                self.show_toast(format!("无法启动 Bot 会话：{err}"), cx);
                None
            }
        }
    }

    pub fn toggle_bot_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_dock_open = !self.bot_dock_open;
        if self.bot_dock_open {
            self.close_other_right_splits(crate::app_view::RightSplitSlot::BotDock, cx);
            let _ = self.ensure_bot_session_ready(cx);
            self.sync_bot_dock_seen();
            self.bot_slot.timeline_list_state.set_follow_mode(FollowMode::Tail);
            self.bot_slot.timeline_list_state.scroll_to_end();
            self.bot_slot.input.update(cx, |st, cx| {
                st.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub fn close_bot_dock(&mut self, cx: &mut Context<Self>) {
        if self.bot_dock_open {
            self.sync_bot_dock_seen();
            self.bot_dock_open = false;
            cx.notify();
        }
    }

    pub fn reset_bot_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.service.reset_bot_session(None) {
            Ok(rec) => {
                self.bot_session_id = Some(rec.id.clone());
                self.bot_dock_seen_timeline_len = 0;
                self.bot_slot.clear_pending_attachments();
                self.bot_slot.timeline_list_state.set_follow_mode(FollowMode::Tail);
                self.bot_slot.timeline_list_state.scroll_to_end();
                self.connect_session(rec.id, cx);
                self.bot_slot.input.update(cx, |st, cx| {
                    st.focus(window, cx);
                });
                self.show_toast("已开启全新的 Bot 对话（Bot 空间文件已保留）", cx);
                cx.notify();
            }
            Err(err) => {
                self.show_toast(format!("新建 Bot 对话失败：{err}"), cx);
            }
        }
    }

    pub fn send_bot_dock_text(&mut self, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let Some(sid) = self.ensure_bot_session_ready(cx) else {
            return;
        };
        let outcome = self.service.spawn_send_prompt_with_sessions(
            sid,
            trimmed.clone(),
            trimmed,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        self.sync_bot_dock_seen();
        self.notify_prompt_dispatch_outcome(outcome, cx);
        self.scroll_timeline_to_bottom_for(TimelineSlot::Bot, cx);
    }

    pub fn switch_bot_agent_kind(&mut self, kind: AgentKind, cx: &mut Context<Self>) {
        let Some(sid) = self.ensure_bot_session_ready(cx) else {
            return;
        };
        if self
            .service
            .session_record(&sid)
            .is_some_and(|r| r.agent_kind == kind)
        {
            return;
        }
        match self.service.request_switch_session_agent(&sid, kind) {
            Ok(SwitchAgentOutcome::Switched { inherited_turns }) => {
                self.connect_session(sid, cx);
                self.service
                    .refresh_agent(kind, Some(BOT_PROJECT_ID.to_owned()), false);
                let msg = if inherited_turns > 0 {
                    format!("Bot 已切换至 {}（继承 {inherited_turns} 轮）", kind.name())
                } else {
                    format!("Bot 已切换至 {}", kind.name())
                };
                self.show_toast(msg, cx);
            }
            Ok(SwitchAgentOutcome::SummarizingBeforeSwitch { from, to, .. }) => {
                self.show_toast(
                    format!(
                        "正在由 {} 生成交接摘要，完成后自动切换至 {}",
                        from.name(),
                        to.name()
                    ),
                    cx,
                );
            }
            Err(err) => {
                self.show_toast(format!("切换 Bot CLI 失败：{err}"), cx);
            }
        }
        cx.notify();
    }

    pub fn open_bot_workspace_in_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = match self.service.ensure_bot_workspace() {
            Ok(p) => p,
            Err(err) => {
                self.show_toast(format!("无法初始化 Bot 默认空间：{err}"), cx);
                return;
            }
        };
        let open_result = self.code.update(cx, |view, cx| {
            let res = view.open_or_select_workspace_path(
                dir,
                Some("Bot 空间".to_owned()),
                window,
                cx,
            );
            if res.is_ok() {
                view.close_diff_view(cx);
            }
            res
        });
        match open_result {
            Ok(_) => {
                if self.domain != DomainTab::Code {
                    self.select_domain(DomainTab::Code, window, cx);
                }
                self.show_toast("已打开 Bot 默认空间", cx);
            }
            Err(err) => {
                self.show_toast(format!("打开 Bot 默认空间失败：{err}"), cx);
            }
        }
    }

    /// Renders the full-height right-side docked persistent Bot workspace panel.
    pub fn render_bot_dock(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let remote_snap = self.service.weixin_remote_snapshot();
        let wx_badge = match remote_snap.state {
            RemoteConnectionState::Connected => Some(("微信", BadgeTone::Green)),
            RemoteConnectionState::SessionExpired { .. }
            | RemoteConnectionState::Error { .. }
                if remote_snap.bound =>
            {
                Some(("微信异常", BadgeTone::Amber))
            }
            _ => None,
        };

        let bot_snap = self.active_bot_session_snapshot();
        let bot_env = Rc::new(
            self.service
                .get_project(BOT_PROJECT_ID)
                .map(|p| p.env)
                .unwrap_or(ExecutionEnv::Local),
        );
        let needs_reconnect = bot_snap.as_ref().is_some_and(|s| {
            crate::views::agent_stage::session_needs_reconnect(s.connected, s.record.status)
        });

        // Collect pending permissions from child coding sessions under a single lock
        // (zero allocations in the common case where no child session is awaiting approval).
        let child_approvals: Vec<_> = self
            .service
            .list_child_pending_permissions()
            .into_iter()
            .map(|(sid, proj_name, title, perm)| (proj_name, sid, title, perm))
            .collect();

        let header = div()
            .h(px(SUBBAR_HEIGHT))
            .px_3p5()
            .flex_shrink_0()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(icon(IconName::Sparkles, 14.0).text_color(c(ACCENT_BLUE)))
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .whitespace_nowrap()
                            .child("Bot"),
                    )
                    .when_some(bot_snap.as_ref(), |row, snap| {
                        row.child(
                            div()
                                .size(px(6.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(status_color(snap.record.status)),
                        )
                    })
                    .when_some(wx_badge, |row, (label, tone)| {
                        row.child(
                            div()
                                .id("bot-dock-wx-badge")
                                .cursor_pointer()
                                .tooltip(tip("微信已同步 · 点击配置远程控制"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.open_remote_settings(cx);
                                }))
                                .child(badge(label, tone)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when_some(
                        bot_snap
                            .as_ref()
                            .filter(|_| needs_reconnect)
                            .map(|s| s.record.id.clone()),
                        |row, sid_reconn| {
                            row.child(
                                crate::ui::reconnect_tag("bot-dock-reconnect", true).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.connect_session(sid_reconn.clone(), cx);
                                        cx.notify();
                                    }),
                                ),
                            )
                        },
                    )
                    .child(
                        Button::new("bot-dock-new-chat")
                            .xsmall()
                            .ghost()
                            .icon(IconName::MessageSquarePlus)
                            .tooltip("新建对话（归档当前对话，保留 Bot 空间文件）")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_bot_conversation(window, cx);
                            })),
                    )
                    .child(
                        Button::new("bot-dock-workspace")
                            .xsmall()
                            .ghost()
                            .icon(IconName::FolderOpen)
                            .tooltip("打开 Bot 默认空间（AGENTS.md / MEMORY.md / NOTES.md）")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_bot_workspace_in_code(window, cx);
                            })),
                    )
                    .child(
                        Button::new("bot-dock-settings")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Settings)
                            .tooltip("微信与远程控制设置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_remote_settings(cx);
                            })),
                    )
                    .child(
                        Button::new("bot-dock-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .tooltip("收起 (Ctrl+Shift+B)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_bot_dock(cx);
                            })),
                    ),
            );

        // Live pending approvals banner for child coding sessions dispatched by Bot or running in background.
        let approvals_banner = (!child_approvals.is_empty()).then(|| {
            div()
                .px_3p5()
                .py_2()
                .flex_shrink_0()
                .bg(c(ACCENT_AMBER_BG))
                .border_b_1()
                .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                .flex()
                .flex_col()
                .gap_2()
                .children(child_approvals.into_iter().enumerate().map(
                    |(idx, (pname, sid, stitle, perm))| {
                        let allow_opt = perm.select_allow_option_id();
                        let reject_opt = perm.select_reject_option_id();
                        let sid_allow = sid.clone();
                        let sid_reject = sid.clone();
                        let req_allow = perm.request_id.clone();
                        let req_reject = perm.request_id.clone();
                        let tool_title = perm
                            .tool_call
                            .title
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .or(perm.tool_call.kind.as_deref())
                            .unwrap_or(&perm.tool_call.name)
                            .to_owned();
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(ACCENT_AMBER))
                                            .truncate()
                                            .child(format!("子会话待审批 · {pname} / {stitle}")),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .truncate()
                                            .child(tool_title),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when_some(allow_opt, |r, opt_id| {
                                        r.child(
                                            compact_primary_button(SharedString::from(format!(
                                                "bot-child-perm-allow-{idx}"
                                            )))
                                            .label("允许")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.respond_permission_for_session(
                                                    &sid_allow,
                                                    req_allow.clone(),
                                                    opt_id.clone(),
                                                    cx,
                                                );
                                            })),
                                        )
                                    })
                                    .when_some(reject_opt, |r, opt_id| {
                                        r.child(
                                            compact_danger_button(SharedString::from(format!(
                                                "bot-child-perm-reject-{idx}"
                                            )))
                                            .label("拒绝")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.respond_permission_for_session(
                                                    &sid_reject,
                                                    req_reject.clone(),
                                                    opt_id.clone(),
                                                    cx,
                                                );
                                            })),
                                        )
                                    }),
                            )
                    },
                ))
        });

        // Mount the exact same unified conversation component (Timeline + Scrollbar +
        // Scroll-to-bottom + Full Composer) as the main Agent stage.
        let conversation_body = if let Some(snap) = bot_snap {
            self.render_conversation_body(
                TimelineSlot::Bot,
                snap,
                bot_env,
                ComposerContext::Standard,
                true,
                Some(self.render_bot_empty_state(cx)),
                cx,
            )
        } else {
            self.render_bot_uninitialized_state(cx)
        };

        let resizing_this = self.resizing == Some(ResizeTarget::BotDock);

        // Add the 12px right outer margin (`pr_3`) onto the wrapper so the inner Bot island
        // matches the exact pixel width (`width`) of Code, Terminal, and Wiki AI split islands.
        div()
            .id("global-bot-dock-panel")
            .relative()
            .w(px(width + 12.0))
            .h_full()
            .pr_3()
            .pb_3()
            .flex_shrink_0()
            .child(
                crate::ui::island_frame(BG_CANVAS)
                    .size_full()
                    .when(resizing_this, |d| d.border_color(c(BORDER_STRONG)))
                    .child(header)
                    .when_some(approvals_banner, |d, banner| d.child(banner))
                    .child(conversation_body),
            )
            .child(
                div()
                    .id("bot-dock-resize-handle")
                    .group("bot-dock-seam")
                    .absolute()
                    .left(px(-10.0))
                    .top_0()
                    .bottom(px(12.0))
                    .w(px(8.0))
                    .cursor_col_resize()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.resizing = Some(ResizeTarget::BotDock);
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(40.0))
                            .rounded_full()
                            .bg(c(if resizing_this {
                                ACCENT_BLUE
                            } else {
                                BORDER_STRONG
                            }))
                            .when(!resizing_this, |d| {
                                d.opacity(0.0)
                                    .group_hover("bot-dock-seam", |s| s.opacity(1.0))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_bot_empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .px_4()
            .py_8()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .w(px(38.0))
                    .h(px(38.0))
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(IconName::Bot, 19.0).text_color(c(TEXT_SECONDARY))),
            )
            .child(
                div()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("AIO Bot · 持久化总助（独占 MCP + 微信直通）"),
            )
            .child(
                div()
                    .max_w(px(340.0))
                    .text_center()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_MUTED))
                    .child("可维护专属空间 MEMORY.md / NOTES.md，也可直接调度所有开发项目、检索知识库与查询非生产环境主机/数据库。"),
            )
            .child(
                div()
                    .pt_1()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_1p5()
                    .children(
                        [
                            "现在有哪些项目和会话在跑？",
                            "帮我查下知识库里最近记录了什么",
                            "往待办 NOTES.md 记一条今天的工作计划",
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, prompt)| {
                            let prompt_s = prompt.to_owned();
                            div()
                                .id(SharedString::from(format!("bot-starter-{i}")))
                                .px_2p5()
                                .py(px(5.0))
                                .rounded_md()
                                .cursor_pointer()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.send_bot_dock_text(prompt_s.clone(), cx);
                                }))
                                .child(prompt)
                        }),
                    ),
            )
            .into_any_element()
    }

    fn render_bot_uninitialized_state(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .px_4()
            .py_8()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("请先在设置中启用至少一个 AI Agent"),
            )
            .child(
                action_button("bot-open-agent-settings")
                    .primary()
                    .icon(IconName::Settings)
                    .label("前往智能体设置")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_settings(window, cx);
                    })),
            )
            .into_any_element()
    }
}
