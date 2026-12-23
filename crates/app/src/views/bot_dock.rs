//! Global right-side docked Orchestrator Bot ("总控管家") workspace panel.
//!
//! Accessible across every domain (Agent, Code, Terminal, SSH, SQL, Vault, Settings) via the
//! titlebar trigger pill, status bar indicator, or `Ctrl+Shift+B`. Docked side-by-side with a
//! resizable left border so it never obscures editors, terminals, or the main Agent composer.

use aio_agent::{AgentKind, ConfigKey};
use aio_workbench::{
    BotChatMessage, BotChatSource, RemoteConnectionState, RemoteControlMode, SessionStatus,
    WIKI_PROJECT_ID,
};
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::Textarea;
use gpui_component::text::TextView;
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
use crate::views::markdown::normalize_cjk_markdown_emphasis;

pub const BOT_DOCK_MIN_WIDTH: f32 = 380.0;
pub const BOT_DOCK_MAX_WIDTH: f32 = 860.0;
pub const BOT_DOCK_DEFAULT_WIDTH: f32 = 520.0;

pub fn bot_dock_width_bounds(workspace_width: f32) -> (f32, f32) {
    let max_w = (workspace_width * 0.60).clamp(BOT_DOCK_MIN_WIDTH, BOT_DOCK_MAX_WIDTH);
    (BOT_DOCK_MIN_WIDTH.min(max_w), max_w)
}

impl AioApp {
    pub fn bot_dock_unread_count(&self) -> usize {
        if self.bot_dock_open {
            return 0;
        }
        let total = self.service.weixin_remote_snapshot().messages.len();
        total.saturating_sub(self.bot_dock_seen_count)
    }

    pub fn toggle_bot_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_dock_open = !self.bot_dock_open;
        if self.bot_dock_open {
            self.service.ensure_bot_model_catalog();
            let snap = self.service.weixin_remote_snapshot();
            self.service
                .refresh_agent(snap.bot_agent_kind, snap.active_project_id.clone(), false);
            self.bot_dock_seen_count = snap.messages.len();
            self.bot_dock_scroll.scroll_to_bottom();
            self.bot_dock_input.update(cx, |st, cx| {
                st.focus(window, cx);
            });
        }
        cx.notify();
    }

    pub fn set_bot_agent_kind(&mut self, kind: AgentKind, cx: &mut Context<Self>) {
        if let Err(err) = self.service.set_bot_agent_kind(kind) {
            self.show_toast(format!("切换 Bot CLI 失败：{err}"), cx);
        } else {
            let pid = self.service.weixin_remote_snapshot().active_project_id;
            self.service.refresh_agent(kind, pid, false);
        }
        cx.notify();
    }

    pub fn set_bot_config(&mut self, key: ConfigKey, value: String, cx: &mut Context<Self>) {
        if let Err(err) = self.service.set_bot_config_option(key, value) {
            self.show_toast(format!("保存 Bot 配置失败：{err}"), cx);
        }
        cx.notify();
    }

    pub fn close_bot_dock(&mut self, cx: &mut Context<Self>) {
        if self.bot_dock_open {
            self.bot_dock_open = false;
            cx.notify();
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
        self.service.spawn_desktop_bot_message(trimmed);
        let snap = self.service.weixin_remote_snapshot();
        self.bot_dock_seen_count = snap.messages.len();
        self.bot_dock_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub fn jump_to_bot_session(&mut self, sid: String, cx: &mut Context<Self>) {
        if let Some(rec) = self.service.session_record(&sid) {
            self.service
                .set_weixin_remote_target(Some(rec.project_id), Some(sid.clone()));
        }
        self.domain = DomainTab::Agent;
        self.select_session(sid, cx);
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

    /// Renders the full-height right-side docked Orchestrator Bot workspace panel with a
    /// razor-sharp 1px left seam and overlaid resize grab strip (zero gap between subbars).
    pub fn render_bot_dock(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.service.weixin_remote_snapshot();
        let wx_badge = match snap.state {
            RemoteConnectionState::Connected => Some(("微信", BadgeTone::Green)),
            RemoteConnectionState::SessionExpired { .. }
            | RemoteConnectionState::Error { .. }
                if snap.bound =>
            {
                Some(("微信异常", BadgeTone::Amber))
            }
            _ => None,
        };

        let projects = self.service.list_projects();
        let mut session_chips = Vec::new();
        let mut pending_approvals: Vec<(String, Option<String>, String, aio_agent::PermissionRequest)> =
            Vec::new();
        if let Some(bot_perm) = snap.bot_pending_permission.clone() {
            pending_approvals.push((
                "Bot 空间".to_owned(),
                None,
                "默认工作空间".to_owned(),
                bot_perm,
            ));
        }

        for proj in &projects {
            if proj.id == WIKI_PROJECT_ID {
                continue;
            }
            let sessions: Vec<_> = self
                .service
                .list_sessions(Some(&proj.id))
                .into_iter()
                .filter(|s| !s.archived)
                .collect();
            for sess in sessions {
                let is_focused = snap.active_session_id.as_deref() == Some(sess.id.as_str())
                    || (snap.active_session_id.is_none()
                        && snap.active_project_id.as_deref() == Some(proj.id.as_str()));
                if let Some(ss) = self.service.session_snapshot(&sess.id) {
                    for perm in ss.pending_permissions {
                        pending_approvals.push((
                            proj.name.clone(),
                            Some(sess.id.clone()),
                            sess.title.clone(),
                            perm,
                        ));
                    }
                }
                session_chips.push((
                    proj.id.clone(),
                    proj.name.clone(),
                    sess.id.clone(),
                    sess.title.clone(),
                    sess.status,
                    is_focused,
                ));
            }
        }
        session_chips.sort_by_key(|(_, _, _, _, status, focused)| {
            (
                !*focused,
                !matches!(
                    status,
                    SessionStatus::WaitingPermission | SessionStatus::Running
                ),
            )
        });
        session_chips.truncate(8);

        let input_empty = self.bot_dock_input.read(cx).value().trim().is_empty();
        let has_messages = !snap.messages.is_empty();
        let is_orchestrator = snap.mode == RemoteControlMode::Orchestrator;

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
                    .child(
                        // Segmented mode switcher: Orchestrator (multi-project) vs Direct session
                        div()
                            .p(px(2.0))
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("bot-mode-orchestrator")
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if is_orchestrator {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_CANVAS)
                                    })
                                    .text_size(fs(10.5))
                                    .text_color(if is_orchestrator {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .tooltip(tip("总控模式：跨项目查进度、调度多会话"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Err(err) = this
                                            .service
                                            .set_weixin_remote_mode(RemoteControlMode::Orchestrator)
                                        {
                                            this.show_toast(format!("切换失败：{err}"), cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child("总控"),
                            )
                            .child(
                                div()
                                    .id("bot-mode-direct")
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if !is_orchestrator {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_CANVAS)
                                    })
                                    .text_size(fs(10.5))
                                    .text_color(if !is_orchestrator {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .tooltip(tip("直连模式：消息直接发往当前焦点会话"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Err(err) = this
                                            .service
                                            .set_weixin_remote_mode(RemoteControlMode::DirectSession)
                                        {
                                            this.show_toast(format!("切换失败：{err}"), cx);
                                        }
                                        cx.notify();
                                    }))
                                    .child("直连"),
                            ),
                    )
                    .when(has_messages, |r| {
                        r.child(
                            Button::new("bot-dock-clear")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Trash)
                                .tooltip("清空总控对话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.service.clear_bot_messages();
                                    this.bot_dock_seen_count = 0;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("bot-dock-workspace")
                            .xsmall()
                            .ghost()
                            .icon(IconName::FolderOpen)
                            .tooltip("打开 Bot 默认空间（MEMORY.md / NOTES.md / scratch）")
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
                            .tooltip("收起 (Ctrl+Shift+B / Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_bot_dock(cx);
                            })),
                    ),
            );

        // Only show target-session selector in Direct mode; Orchestrator mode routes globally
        // across all projects without requiring a manual focus pick.
        let direct_target_strip = (!is_orchestrator && !session_chips.is_empty()).then(|| {
            div()
                .px_3p5()
                .py_2()
                .flex_shrink_0()
                .bg(c(BG_PANEL))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(fs(10.5))
                        .text_color(c(TEXT_MUTED))
                        .child("直连目标会话（右侧箭头跳转）")
                        .child(format!("{} 个", session_chips.len())),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1p5()
                        .children(session_chips.into_iter().enumerate().map(
                            |(idx, (pid, pname, sid, stitle, status, is_focused))| {
                                let pid_focus = pid.clone();
                                let sid_focus = sid.clone();
                                let sid_jump = sid.clone();
                                let chip_tip = SharedString::from(format!(
                                    "{pname} · {stitle}（点击设为直连目标）"
                                ));
                                let dot_col = status_color(status);
                                div()
                                    .id(SharedString::from(format!("bot-focus-chip-{idx}")))
                                    .max_w(px(195.0))
                                    .pl_2()
                                    .pr_1()
                                    .py(px(3.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if is_focused {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .border_1()
                                    .border_color(if is_focused {
                                        c(0x2B4C7E)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .hover(|s| {
                                        s.bg(if is_focused {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(BG_HOVER)
                                        })
                                        .border_color(c(BORDER_STRONG))
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .tooltip(move |window, cx| {
                                        gpui_component::tooltip::Tooltip::new(chip_tip.clone())
                                            .build(window, cx)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.service.set_weixin_remote_target(
                                            Some(pid_focus.clone()),
                                            Some(sid_focus.clone()),
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(dot_col),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(fs(11.0))
                                            .text_color(if is_focused {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .child(format!("{pname} · {stitle}")),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "bot-jump-session-{idx}"
                                            )))
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .flex_shrink_0()
                                            .rounded_sm()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.bg(c(BG_ACTIVE)))
                                            .tooltip(tip("跳转到该会话"))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.jump_to_bot_session(sid_jump.clone(), cx);
                                            }))
                                            .child(
                                                icon(IconName::ArrowRight, 11.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    )
                            },
                        )),
                )
        });

        // Live pending approvals banner across ALL projects/sessions (1-click Allow / Reject).
        let approvals_banner = (!pending_approvals.is_empty()).then(|| {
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
                .children(pending_approvals.into_iter().enumerate().map(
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
                                            .child(format!("待审批 · {pname} / {stitle}")),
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
                                                "bot-perm-allow-{idx}"
                                            )))
                                            .label("允许")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let outcome = match &sid_allow {
                                                    Some(sid) => this.service.respond_permission(
                                                        sid,
                                                        req_allow.clone(),
                                                        &opt_id,
                                                    ),
                                                    None => this.service.respond_bot_permission(
                                                        req_allow.clone(),
                                                        &opt_id,
                                                    ),
                                                };
                                                match outcome {
                                                    Ok(()) => {
                                                        this.show_toast("已放行审批".to_owned(), cx);
                                                    }
                                                    Err(err) => {
                                                        this.show_toast(
                                                            format!("放行失败：{err}"),
                                                            cx,
                                                        );
                                                    }
                                                }
                                                cx.notify();
                                            })),
                                        )
                                    })
                                    .when_some(reject_opt, |r, opt_id| {
                                        r.child(
                                            compact_danger_button(SharedString::from(format!(
                                                "bot-perm-reject-{idx}"
                                            )))
                                            .label("拒绝")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let outcome = match &sid_reject {
                                                    Some(sid) => this.service.respond_permission(
                                                        sid,
                                                        req_reject.clone(),
                                                        &opt_id,
                                                    ),
                                                    None => this.service.respond_bot_permission(
                                                        req_reject.clone(),
                                                        &opt_id,
                                                    ),
                                                };
                                                match outcome {
                                                    Ok(()) => {
                                                        this.show_toast("已拒绝审批".to_owned(), cx);
                                                    }
                                                    Err(err) => {
                                                        this.show_toast(
                                                            format!("拒绝失败：{err}"),
                                                            cx,
                                                        );
                                                    }
                                                }
                                                cx.notify();
                                            })),
                                        )
                                    }),
                            )
                    },
                ))
        });

        let body = div()
            .id("bot-dock-messages-scroll")
            .track_scroll(&self.bot_dock_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_3p5()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .when(!has_messages && !snap.busy, |d| {
                d.child(
                    div()
                        .flex_1()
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
                                .child("AIO Bot · 跨项目总控与微信同步"),
                        )
                        .child(
                            div()
                                .max_w(px(310.0))
                                .text_center()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_MUTED))
                                .child("无需手动切换项目，直接对话即可查全局进度、跨项目派活、排查问题或处理审批。"),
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
                                        "汇总各项目最近完成的工作",
                                        "查看焦点项目的工作区改动",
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
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER))
                                                    .border_color(c(BORDER_STRONG))
                                            })
                                            .text_size(fs(11.5))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.send_bot_dock_text(prompt_s.clone(), cx);
                                            }))
                                            .child(prompt)
                                    }),
                                ),
                        ),
                )
            })
            .children(
                snap.messages
                    .iter()
                    .map(|msg| self.render_bot_message_bubble(msg, cx)),
            )
            .when(snap.busy, |d| {
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(fs(11.5))
                        .text_color(c(TEXT_SECONDARY))
                        .child(div().size(px(6.0)).rounded_full().bg(c(ACCENT_BLUE)))
                        .child("总控管家正在调度处理…"),
                )
            });

        // Unified Carbon multi-line composer card matching the main Agent composer:
        // top strip = quick chips + active CLI/model quota pill;
        // bottom bar = [CLI ▾][权限模式 ▾] on left, [模型 ▾][思考深度][↑] on right.
        let cur_bot_agent = snap.bot_agent_kind;
        let bot_provider = self.service.provider(cur_bot_agent);
        let bot_full_access = bot_provider.full_access_mode();
        let bot_provider_defaults = bot_provider.options();
        let agent_settings = self.service.agent_settings();
        let agent_choices: Vec<(AgentKind, bool)> = AgentKind::ALL
            .into_iter()
            .map(|k| (k, agent_settings.is_enabled(k)))
            .collect();

        let bot_mode_options = localized_options(
            &snap.bot_available_modes,
            bot_provider_defaults.available_modes,
        );
        let bot_mode_raw = snap.bot_mode_id.clone().unwrap_or_default();
        let bot_mode_label = option_label(&bot_mode_options, &bot_mode_raw, "原生策略");
        let bot_mode_is_full_access = Some(bot_mode_raw.as_str()) == bot_full_access;

        let bot_model_options = snap.bot_available_models.clone();
        let bot_model_raw = snap.bot_model_id.clone().unwrap_or_default();
        let bot_model_label = if !bot_model_raw.is_empty() {
            bot_model_options
                .iter()
                .find(|o| o.value == bot_model_raw)
                .map(|o| o.name.clone())
                .unwrap_or_else(|| bot_model_raw.clone())
        } else {
            "默认模型".to_owned()
        };
        let bot_thought_options = localized_options(
            &snap.bot_available_thought_levels,
            bot_provider_defaults.available_thought_levels,
        );
        let bot_thought_raw = snap
            .bot_thought_level
            .clone()
            .unwrap_or_else(|| "low".to_owned());
        let bot_thought_label = option_label(&bot_thought_options, &bot_thought_raw, "低");
        let quota_project_id = snap
            .active_project_id
            .clone()
            .or_else(|| self.selected_project_id.clone());
        let weak_app = cx.entity().downgrade();

        let mut quick_actions: Vec<(&'static str, &'static str)> = vec![
            ("全局进度", "帮我汇总下当前所有项目和活跃会话的进度与待审批"),
            ("工作区改动", "改动"),
        ];
        if snap.has_full_reply {
            quick_actions.push(("展开全文", "看全文"));
        }

        let composer = div()
            .px_3()
            .pb_3()
            .pt_2()
            .flex_shrink_0()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1p5()
                            .children(quick_actions.into_iter().enumerate().map(
                                |(i, (label, cmd))| {
                                    let cmd_s = cmd.to_owned();
                                    div()
                                        .id(SharedString::from(format!("bot-quick-chip-{i}")))
                                        .h(px(22.0))
                                        .px_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .hover(|s| {
                                            s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                        })
                                        .flex()
                                        .items_center()
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.send_bot_dock_text(cmd_s.clone(), cx);
                                        }))
                                        .child(label)
                                },
                            )),
                    )
                    .child(self.render_quota_pill_group(
                        cur_bot_agent,
                        quota_project_id.as_deref(),
                        &bot_model_label,
                        "bot",
                        cx,
                    )),
            )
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
                                // Left controls: CLI switcher + Permission Mode (matches Agent composer)
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(render_agent_switcher_menu(
                                        AgentSwitcherSpec {
                                            popover_id: "bot-composer-agent-popover",
                                            trigger_id: "bot-composer-agent-trigger",
                                            option_id_prefix: "bot-agent-opt",
                                            cur_agent: cur_bot_agent,
                                            agent_choices,
                                            disabled: snap.busy,
                                            tooltip: "切换总助底层 CLI（Agy / Codex）",
                                            header_title: "选择总助执行 CLI",
                                            header_subtitle: "桌面总控与微信远程均使用此 CLI 与模型",
                                        },
                                        weak_app.clone(),
                                        |app, kind, _window, cx| app.set_bot_agent_kind(kind, cx),
                                    ))
                                    .child(render_option_picker_popover(
                                        OptionPickerSpec {
                                            popover_id: "bot-composer-mode-popover",
                                            trigger_id: "bot-composer-mode-trigger",
                                            option_id_prefix: "bot-mode-opt",
                                            anchor: Anchor::BottomLeft,
                                            tooltip: "选择执行权限模式",
                                            header: "执行权限模式",
                                            current_value: bot_mode_raw,
                                            trigger_label: bot_mode_label,
                                            trigger_color: if bot_mode_is_full_access {
                                                ACCENT_AMBER
                                            } else {
                                                TEXT_SECONDARY
                                            },
                                            trigger_max_width: None,
                                            show_chevron: true,
                                            panel_width: 296.0,
                                            scrollable_id: None,
                                            empty_placeholder: None,
                                            danger_value: bot_full_access,
                                            fallback_value_as_desc: false,
                                            options: bot_mode_options,
                                        },
                                        weak_app.clone(),
                                        |app, val, cx| app.set_bot_config(ConfigKey::Mode, val, cx),
                                    )),
                            )
                            .child(
                                // Right controls: Model + Thought Level + Send (matches Agent composer)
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
                                            current_value: bot_model_raw,
                                            trigger_label: bot_model_label,
                                            trigger_color: TEXT_PRIMARY,
                                            trigger_max_width: Some(180.0),
                                            show_chevron: true,
                                            panel_width: 284.0,
                                            scrollable_id: Some("bot-model-popover-scroll"),
                                            empty_placeholder: Some(if snap.bot_config_loading {
                                                "正在获取可用模型..."
                                            } else {
                                                "暂无模型列表，发送首条消息或连接会话后自动加载"
                                            }),
                                            danger_value: None,
                                            fallback_value_as_desc: true,
                                            options: bot_model_options,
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
                                            current_value: bot_thought_raw,
                                            trigger_label: bot_thought_label,
                                            trigger_color: TEXT_MUTED,
                                            trigger_max_width: None,
                                            show_chevron: false,
                                            panel_width: 212.0,
                                            scrollable_id: None,
                                            empty_placeholder: None,
                                            danger_value: None,
                                            fallback_value_as_desc: false,
                                            options: bot_thought_options,
                                        },
                                        weak_app,
                                        |app, val, cx| {
                                            app.set_bot_config(ConfigKey::ThoughtLevel, val, cx)
                                        },
                                    ))
                                    .child(
                                        Button::new("bot-dock-send")
                                            .small()
                                            .primary()
                                            .ml_1()
                                            .size(px(30.0))
                                            .rounded(px(15.0))
                                            .icon(IconName::ArrowUp)
                                            .disabled(snap.busy || input_empty)
                                            .tooltip("发送消息 (Enter · Shift+Enter 换行)")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_bot_dock_input(window, cx);
                                            })),
                                    ),
                            ),
                    ),
            );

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
                    .when_some(direct_target_strip, |d, strip| d.child(strip))
                    .when_some(approvals_banner, |d, banner| d.child(banner))
                    .child(body)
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

    fn render_bot_message_bubble(
        &self,
        msg: &BotChatMessage,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let copy_key = format!("bot-msg-{}", msg.id);
        let copied = self.copied_key.as_deref() == Some(copy_key.as_str());
        let copy_text = msg.text.clone();
        let source_label = msg.source.label_zh();

        if msg.is_user {
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_end()
                .gap_0p5()
                .child(
                    div()
                        .max_w_full()
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(c(BG_ACTIVE))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(12.5))
                        .text_color(c(TEXT_PRIMARY))
                        .child(msg.text.clone()),
                )
                .child(
                    div()
                        .px_1()
                        .text_size(fs(10.0))
                        .text_color(c(TEXT_MUTED))
                        .child(format!("{source_label} · {}", msg.timestamp)),
                )
                .into_any_element()
        } else {
            let is_report = msg.source == BotChatSource::SystemReport;
            let md = normalize_cjk_markdown_emphasis(&msg.text);
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_start()
                .gap_1()
                .child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2p5()
                        .rounded_xl()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(if is_report {
                            c(BORDER_STRONG)
                        } else {
                            c(BORDER_SUBTLE)
                        })
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .w_full()
                                .text_size(fs(12.5))
                                .text_color(c(TEXT_PRIMARY))
                                .child(
                                    TextView::markdown(
                                        SharedString::from(format!("bot-md-{}", msg.id)),
                                        md,
                                    )
                                    .selectable(true),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(fs(10.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(format!(
                                            "{} · {}",
                                            if is_report { "会话回报" } else { "总控管家" },
                                            msg.timestamp
                                        )),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "bot-copy-{}",
                                        msg.id
                                    )))
                                    .xsmall()
                                    .ghost()
                                    .icon(if copied {
                                        IconName::Check
                                    } else {
                                        IconName::Copy
                                    })
                                    .tooltip("复制全文")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.copy_text_with_feedback(
                                            copy_key.clone(),
                                            copy_text.clone(),
                                            Some("已复制"),
                                            cx,
                                        );
                                    })),
                                ),
                        ),
                )
                .into_any_element()
        }
    }
}
