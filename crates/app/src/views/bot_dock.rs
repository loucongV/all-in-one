//! Global right-side docked Orchestrator Bot ("Bot") workspace panel.
//!
//! Backed by a first-class persistent AIO Agent session (`BOT_PROJECT_ID`) living in
//! `<app_data_dir>/bot-workspace`, with exclusive access to AIO's in-process MCP server
//! (`aio_orchestrator`). Shares the exact same virtualized Timeline, Thought/Tool/Permission
//! cards, Context/Quota bar, and Composer primitives as AIO's main Agent stage while staying
//! completely independent of the left-side active coding session.

use std::rc::Rc;

use aio_agent::{AgentKind, ConfigKey};
use aio_platform::ExecutionEnv;
use aio_workbench::{
    BOT_PROJECT_ID, PromptDelivery, RemoteConnectionState, SessionStatus, SessionViewSnapshot,
    SwitchAgentOutcome, is_internal_project_id,
};
use gpui::{
    Anchor, AnyElement, Context, FollowMode, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    list, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::input::Textarea;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};

use crate::app_view::{AioApp, DomainTab, ResizeTarget};
use crate::theme::*;
use crate::ui::{BadgeTone, badge};
use crate::views::agent_stage::composer::controls::{
    AgentSwitcherSpec, OptionPickerSpec, composer_card_shell, render_agent_switcher_menu,
    render_option_picker_popover,
};
use crate::views::agent_stage::composer::{localized_options, option_label};
use crate::views::agent_stage::timeline::{TimelineBlockContext, TimelineSlot};

pub const BOT_DOCK_MIN_WIDTH: f32 = 380.0;
pub const BOT_DOCK_MAX_WIDTH: f32 = 860.0;
pub const BOT_DOCK_DEFAULT_WIDTH: f32 = 520.0;

pub fn bot_dock_width_bounds(workspace_width: f32) -> (f32, f32) {
    let max_w = (workspace_width * 0.60).clamp(BOT_DOCK_MIN_WIDTH, BOT_DOCK_MAX_WIDTH);
    (BOT_DOCK_MIN_WIDTH.min(max_w), max_w)
}

impl AioApp {
    fn active_bot_session_snapshot(&self) -> Option<SessionViewSnapshot> {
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
        self.active_bot_session_snapshot().is_some_and(|s| {
            matches!(
                s.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            )
        })
    }

    pub fn bot_dock_unread_count(&self) -> usize {
        if self.bot_dock_open {
            return 0;
        }
        let total = self
            .active_bot_session_snapshot()
            .map(|s| s.timeline.len())
            .unwrap_or(0);
        total.saturating_sub(self.bot_dock_seen_timeline_len)
    }

    pub fn sync_bot_dock_seen(&mut self) {
        if let Some(snap) = self.active_bot_session_snapshot() {
            self.bot_session_id = Some(snap.record.id);
            self.bot_dock_seen_timeline_len = snap.timeline.len();
        }
    }

    fn ensure_bot_session_ready(&mut self, cx: &mut Context<Self>) -> Option<String> {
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
            let _ = self.ensure_bot_session_ready(cx);
            self.sync_bot_dock_seen();
            self.bot_timeline_list_state.set_follow_mode(FollowMode::Tail);
            self.bot_timeline_list_state.scroll_to_end();
            self.bot_dock_input.update(cx, |st, cx| {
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
                self.bot_timeline_list_state.set_follow_mode(FollowMode::Tail);
                self.bot_timeline_list_state.scroll_to_end();
                self.connect_session(rec.id, cx);
                self.bot_dock_input.update(cx, |st, cx| {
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

    pub fn submit_bot_dock_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.bot_dock_input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.bot_dock_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        self.send_bot_dock_text(text, cx);
    }

    pub fn send_bot_dock_text(&mut self, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        let Some(sid) = self.ensure_bot_session_ready(cx) else {
            return;
        };
        self.service.spawn_send_prompt_with_sessions(
            sid,
            trimmed.clone(),
            trimmed,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            PromptDelivery::QueueIfBusy,
        );
        self.sync_bot_dock_seen();
        self.bot_timeline_list_state.set_follow_mode(FollowMode::Tail);
        self.bot_timeline_list_state.scroll_to_end();
        cx.notify();
    }

    pub fn cancel_bot_turn(&mut self, cx: &mut Context<Self>) {
        if let Some(sid) = self.active_bot_session_snapshot().map(|s| s.record.id)
            && let Err(err) = self.service.cancel_turn(&sid)
        {
            self.show_toast(format!("停止 Bot 执行失败：{err}"), cx);
        }
        cx.notify();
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
                    format!("正在由 {} 生成交接摘要，完成后自动切换至 {}", from.name(), to.name()),
                    cx,
                );
            }
            Err(err) => {
                self.show_toast(format!("切换 Bot CLI 失败：{err}"), cx);
            }
        }
        cx.notify();
    }

    pub fn set_bot_config(&mut self, key: ConfigKey, value: String, cx: &mut Context<Self>) {
        let Some(sid) = self.ensure_bot_session_ready(cx) else {
            return;
        };
        self.service.spawn_set_config_option(sid, key, value);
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
            view.open_or_select_workspace_path(dir, Some("Bot 空间".to_owned()), window, cx)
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
        let is_running = bot_snap.as_ref().is_some_and(|s| {
            matches!(
                s.record.status,
                SessionStatus::Running | SessionStatus::Connecting | SessionStatus::WaitingPermission
            )
        });
        let needs_reconnect = bot_snap.as_ref().is_some_and(|s| {
            !s.connected
                || matches!(
                    s.record.status,
                    SessionStatus::Interrupted | SessionStatus::Error
                )
        });

        // Collect pending permissions from child coding sessions (Bot's own approvals render inline).
        let mut child_approvals = Vec::new();
        for proj in self.service.list_projects() {
            if is_internal_project_id(&proj.id) {
                continue;
            }
            for sess in self.service.list_sessions(Some(&proj.id)) {
                if sess.archived {
                    continue;
                }
                if let Some(ss) = self.service.session_snapshot(&sess.id) {
                    for perm in ss.pending_permissions {
                        child_approvals.push((
                            proj.name.clone(),
                            sess.id.clone(),
                            sess.title.clone(),
                            perm,
                        ));
                    }
                }
            }
        }

        let header = div()
            .h(px(SUBBAR_HEIGHT))
            .px_3()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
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
                            .text_xs()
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
                                Button::new("bot-dock-reconnect")
                                    .xsmall()
                                    .primary()
                                    .label("重连")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.connect_session(sid_reconn.clone(), cx);
                                        cx.notify();
                                    })),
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
                .border_color(c(0x4A3A18))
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
                                            .text_size(fs(11.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(ACCENT_AMBER))
                                            .truncate()
                                            .child(format!("子会话待审批 · {pname} / {stitle}")),
                                    )
                                    .child(
                                        div()
                                            .text_size(fs(11.0))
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

        // Synchronize & render the real persistent Bot session timeline (identical to Agent stage).
        let (running_status_text, timeline_body): (Option<String>, AnyElement) =
            if let Some(snap) = bot_snap.clone() {
                let (blocks, running_text) =
                    self.sync_timeline_list_for(TimelineSlot::Bot, &snap, is_running);
                if snap.timeline.is_empty() && !is_running {
                    (running_text, self.render_bot_empty_state(cx))
                } else {
                    let snap_rc = Rc::new(snap);
                    let blocks_for_list = Rc::clone(&blocks);
                    let snap_for_list = Rc::clone(&snap_rc);
                    let env_for_list = Rc::clone(&bot_env);
                    let app_entity = cx.entity();
                    let body = div()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(
                            list(
                                self.bot_timeline_list_state.clone(),
                                move |ix, _window, cx| {
                                    let Some(block) = blocks_for_list.get(ix) else {
                                        return div().into_any_element();
                                    };
                                    let total = blocks_for_list.len();
                                    let snap_ref = &snap_for_list;
                                    let content = app_entity.update(cx, |this, cx| {
                                        this.render_timeline_block(
                                            TimelineBlockContext {
                                                slot: TimelineSlot::Bot,
                                                block_ix: ix,
                                                session_id: &snap_ref.record.id,
                                                cwd: &snap_ref.record.cwd,
                                                env: &env_for_list,
                                            },
                                            &snap_ref.timeline,
                                            block,
                                            cx,
                                        )
                                    });
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .overflow_x_hidden()
                                        .px_3p5()
                                        .pt(if ix == 0 { px(14.0) } else { px(0.0) })
                                        .pb(if ix + 1 == total { px(24.0) } else { px(16.0) })
                                        .child(content)
                                        .into_any_element()
                                },
                            )
                            .size_full(),
                        )
                        .vertical_scrollbar(&self.bot_timeline_list_state)
                        .into_any_element();
                    (running_text, body)
                }
            } else {
                (None, self.render_bot_empty_state(cx))
            };

        let composer = self.render_bot_composer(bot_snap.as_ref(), is_running, running_status_text, cx);
        let resizing_this = self.resizing == Some(ResizeTarget::BotDock);

        div()
            .id("global-bot-dock-panel")
            .relative()
            .w(px(width))
            .h_full()
            .flex_shrink_0()
            .child(
                div()
                    .size_full()
                    .bg(c(BG_CANVAS))
                    .border_l_1()
                    .border_color(if resizing_this {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(header)
                    .when_some(approvals_banner, |d, banner| d.child(banner))
                    .child(timeline_body)
                    .child(composer),
            )
            .child(
                div()
                    .id("bot-dock-resize-handle")
                    .absolute()
                    .left(px(-3.0))
                    .top_0()
                    .bottom_0()
                    .w(px(6.0))
                    .cursor_col_resize()
                    .flex()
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
                            .w(px(2.0))
                            .h_full()
                            .when(resizing_this, |d| d.bg(c(ACCENT_BLUE)))
                            .hover(|s| s.bg(c(ACCENT_BLUE))),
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
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child("AIO Bot · 持久化总助（独占 MCP + 微信直通）"),
            )
            .child(
                div()
                    .max_w(px(340.0))
                    .text_center()
                    .text_size(fs(11.5))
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
                                .text_size(fs(11.5))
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

    fn render_bot_composer(
        &self,
        bot_snap: Option<&SessionViewSnapshot>,
        is_running: bool,
        running_status_text: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let agent_settings = self.service.agent_settings();
        let cur_agent = bot_snap
            .map(|s| s.record.agent_kind)
            .unwrap_or(agent_settings.default);
        let provider = self.service.provider(cur_agent);
        let defaults = provider.options();
        let full_access = provider.full_access_mode();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| (k, agent_settings.is_enabled(k)))
            .collect();

        let (mode_options, thought_options, model_options, mode_raw, model_raw, thought_raw) =
            match bot_snap {
                Some(snap) => (
                    localized_options(&snap.config.available_modes, defaults.available_modes),
                    localized_options(
                        &snap.config.available_thought_levels,
                        defaults.available_thought_levels,
                    ),
                    snap.config.available_models.clone(),
                    snap.config
                        .mode
                        .clone()
                        .or_else(|| snap.record.mode_id.clone())
                        .unwrap_or_default(),
                    snap.config
                        .model
                        .clone()
                        .or_else(|| snap.record.model_id.clone())
                        .unwrap_or_default(),
                    snap.config
                        .thought_level
                        .clone()
                        .or_else(|| snap.record.thought_level.clone())
                        .unwrap_or_default(),
                ),
                None => (
                    defaults.available_modes,
                    defaults.available_thought_levels,
                    Vec::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ),
            };

        let mode_label = option_label(&mode_options, &mode_raw, "原生策略");
        let mode_is_full_access = Some(mode_raw.as_str()) == full_access;
        let model_label = if !model_raw.is_empty() {
            model_options
                .iter()
                .find(|o| o.value == model_raw)
                .map(|o| o.name.clone())
                .unwrap_or_else(|| model_raw.clone())
        } else {
            "默认模型".to_owned()
        };
        let thought_label = option_label(&thought_options, &thought_raw, "原生强度");

        let (ctx_used, ctx_size) = bot_snap
            .map(|s| (s.record.context_used, s.record.context_size))
            .unwrap_or((0, 0));
        let ctx_ratio = if ctx_size > 0 {
            (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ctx_color = if ctx_ratio > 0.85 {
            ACCENT_RED
        } else if ctx_ratio > 0.7 {
            ACCENT_AMBER
        } else {
            ACCENT_BLUE
        };
        let ctx_pct_text = if ctx_size > 0 {
            format!("{}%", (ctx_ratio * 100.0).round() as u32)
        } else {
            "--".to_owned()
        };

        let input_empty = self.bot_dock_input.read(cx).value().trim().is_empty();
        let weak_app = cx.entity().downgrade();

        div()
            .px_3()
            .pb_3()
            .pt_1p5()
            .flex_shrink_0()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .gap_2()
            .when_some(running_status_text, |d, status_text| {
                let is_waiting = bot_snap
                    .is_some_and(|s| s.record.status == SessionStatus::WaitingPermission);
                let dot = bot_snap
                    .map(|s| status_color(s.record.status))
                    .unwrap_or_else(|| c(ACCENT_BLUE));
                d.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .px_1p5()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_shrink_0().size(px(6.0)).rounded_full().bg(dot))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(fs(11.5))
                                .text_color(c(if is_waiting {
                                    ACCENT_AMBER
                                } else {
                                    TEXT_SECONDARY
                                }))
                                .child(status_text),
                        ),
                )
            })
            // Telemetry strip matching main Agent stage: Context micro-pill on left, Quota pill on right
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_size(fs(11.0))
                    .child(
                        div()
                            .h(px(22.0))
                            .px_2()
                            .rounded_md()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(28.0))
                                    .h(px(4.0))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .bg(c(BG_CHROME))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(ctx_ratio as f32))
                                            .rounded_full()
                                            .bg(c(ctx_color)),
                                    ),
                            )
                            .child(div().text_color(c(TEXT_MUTED)).whitespace_nowrap().child("上下文"))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if ctx_ratio > 0.7 {
                                        c(ctx_color)
                                    } else {
                                        c(TEXT_PRIMARY)
                                    })
                                    .whitespace_nowrap()
                                    .child(ctx_pct_text),
                            ),
                    )
                    .child(self.render_quota_pill_group(
                        cur_agent,
                        Some(BOT_PROJECT_ID),
                        &model_label,
                        "bot",
                        cx,
                    )),
            )
            // Unified Composer Card matching main Agent stage
            .child(
                composer_card_shell()
                    .child(
                        div()
                            .w_full()
                            .min_h(px(44.0))
                            .child(Textarea::new(&self.bot_dock_input).appearance(false)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                // Left: CLI switcher + Permission mode
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(render_agent_switcher_menu(
                                        AgentSwitcherSpec {
                                            popover_id: "bot-composer-agent-popover",
                                            trigger_id: "bot-composer-agent-trigger",
                                            option_id_prefix: "bot-agent-opt",
                                            cur_agent,
                                            agent_choices,
                                            disabled: is_running,
                                            tooltip: if is_running {
                                                "当前轮次执行中，完成后可切换 Bot CLI"
                                            } else {
                                                "原地切换 Bot 执行 CLI（自动继承上下文）"
                                            },
                                            header_title: "原地切换 Bot CLI",
                                            header_subtitle: "保留 Bot 空间与对话历史，自动增量继承上下文",
                                        },
                                        weak_app.clone(),
                                        |app, kind, _window, cx| app.switch_bot_agent_kind(kind, cx),
                                    ))
                                    .child(render_option_picker_popover(
                                        OptionPickerSpec {
                                            popover_id: "bot-composer-mode-popover",
                                            trigger_id: "bot-composer-mode-trigger",
                                            option_id_prefix: "bot-mode-opt",
                                            anchor: Anchor::BottomLeft,
                                            tooltip: "选择执行权限模式",
                                            header: "执行权限模式",
                                            current_value: mode_raw,
                                            trigger_label: mode_label,
                                            trigger_color: if mode_is_full_access {
                                                ACCENT_AMBER
                                            } else {
                                                TEXT_SECONDARY
                                            },
                                            trigger_max_width: None,
                                            show_chevron: true,
                                            panel_width: 296.0,
                                            scrollable_id: None,
                                            empty_placeholder: None,
                                            danger_value: full_access,
                                            fallback_value_as_desc: false,
                                            options: mode_options,
                                        },
                                        weak_app.clone(),
                                        |app, val, cx| app.set_bot_config(ConfigKey::Mode, val, cx),
                                    )),
                            )
                            .child(
                                // Right: Model + Thought Level + Stop/Send
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(render_option_picker_popover(
                                        OptionPickerSpec {
                                            popover_id: "bot-composer-model-popover",
                                            trigger_id: "bot-composer-model-trigger",
                                            option_id_prefix: "bot-model-opt",
                                            anchor: Anchor::BottomRight,
                                            tooltip: "选择模型",
                                            header: "选择模型",
                                            current_value: model_raw,
                                            trigger_label: model_label,
                                            trigger_color: TEXT_PRIMARY,
                                            trigger_max_width: Some(180.0),
                                            show_chevron: true,
                                            panel_width: 284.0,
                                            scrollable_id: Some("bot-model-popover-scroll"),
                                            empty_placeholder: Some("正在获取可用模型..."),
                                            danger_value: None,
                                            fallback_value_as_desc: true,
                                            options: model_options,
                                        },
                                        weak_app.clone(),
                                        |app, val, cx| app.set_bot_config(ConfigKey::Model, val, cx),
                                    ))
                                    .child(render_option_picker_popover(
                                        OptionPickerSpec {
                                            popover_id: "bot-composer-thought-popover",
                                            trigger_id: "bot-composer-thought-trigger",
                                            option_id_prefix: "bot-thought-opt",
                                            anchor: Anchor::BottomRight,
                                            tooltip: "选择思考深度",
                                            header: "思考深度",
                                            current_value: thought_raw,
                                            trigger_label: thought_label,
                                            trigger_color: TEXT_MUTED,
                                            trigger_max_width: None,
                                            show_chevron: false,
                                            panel_width: 212.0,
                                            scrollable_id: None,
                                            empty_placeholder: None,
                                            danger_value: None,
                                            fallback_value_as_desc: false,
                                            options: thought_options,
                                        },
                                        weak_app,
                                        |app, val, cx| {
                                            app.set_bot_config(ConfigKey::ThoughtLevel, val, cx)
                                        },
                                    ))
                                    .child(if is_running {
                                        Button::new("bot-dock-cancel")
                                            .danger()
                                            .small()
                                            .ml_1()
                                            .size(px(30.0))
                                            .rounded(px(15.0))
                                            .tooltip("中断当前生成")
                                            .icon(IconName::Square)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_bot_turn(cx);
                                            }))
                                    } else {
                                        Button::new("bot-dock-send")
                                            .small()
                                            .primary()
                                            .ml_1()
                                            .size(px(30.0))
                                            .rounded(px(15.0))
                                            .icon(IconName::ArrowUp)
                                            .disabled(input_empty)
                                            .tooltip("发送消息 (Enter · Shift+Enter 换行)")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_bot_dock_input(window, cx);
                                            }))
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }
}
