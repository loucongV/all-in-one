//! Global bottom-right floating Orchestrator Bot ("总控管家") launcher & chat panel.
//!
//! Accessible from every workspace domain (Agent, Code, Terminal, SSH, SQL, Vault, Settings)
//! and bidirectionally synchronized with the WeChat iLink Bot conversation history.

use aio_workbench::{BotChatMessage, BotChatSource, RemoteConnectionState};
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Disableable, Sizable,
    button::{Button, ButtonVariants},
};

use crate::app_view::AioApp;
use crate::theme::*;
use crate::ui::{BadgeTone, badge, modal_shadow};

impl AioApp {
    pub fn toggle_bot_dock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bot_dock_open = !self.bot_dock_open;
        if self.bot_dock_open {
            let snap = self.service.weixin_remote_snapshot();
            self.bot_dock_seen_count = snap.messages.len();
            self.bot_dock_scroll.scroll_to_bottom();
            self.bot_dock_input.update(cx, |st, cx| {
                st.focus(window, cx);
            });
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

    /// Renders either the compact bottom-right floating launcher button or the expanded
    /// global Orchestrator Bot panel anchored above the status bar.
    pub fn render_bot_dock(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.service.weixin_remote_snapshot();
        let weixin_dot = match snap.state {
            RemoteConnectionState::Connected => Some(ACCENT_GREEN),
            RemoteConnectionState::SessionExpired { .. }
            | RemoteConnectionState::Error { .. }
                if snap.bound =>
            {
                Some(ACCENT_AMBER)
            }
            _ => None,
        };
        let has_unread = !self.bot_dock_open && snap.messages.len() > self.bot_dock_seen_count;

        if !self.bot_dock_open {
            return div()
                .id("global-bot-dock-fab")
                .absolute()
                .right(px(16.0))
                .bottom(px(36.0))
                .w(px(38.0))
                .h(px(38.0))
                .rounded_xl()
                .cursor_pointer()
                .bg(c(BG_CARD))
                .border_1()
                .border_color(if has_unread || snap.busy {
                    c(ACCENT_BLUE)
                } else {
                    c(BORDER_STRONG)
                })
                .shadow(modal_shadow())
                .hover(|s| s.bg(c(BG_HOVER)).border_color(c(ACCENT_BLUE)))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(tip("总控管家 Bot（跨项目调度 · 同步微信）"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_bot_dock(window, cx);
                }))
                .child(
                    icon(IconName::Sparkles, 16.0).text_color(if has_unread || snap.busy {
                        c(ACCENT_BLUE)
                    } else {
                        c(TEXT_PRIMARY)
                    }),
                )
                .when_some(weixin_dot, |d, col| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(-2.0))
                            .bottom(px(-2.0))
                            .size(px(9.0))
                            .rounded_full()
                            .bg(c(col))
                            .border_2()
                            .border_color(c(BG_CANVAS)),
                    )
                })
                .when(has_unread, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(-2.0))
                            .top(px(-2.0))
                            .size(px(9.0))
                            .rounded_full()
                            .bg(c(ACCENT_BLUE))
                            .border_2()
                            .border_color(c(BG_CANVAS)),
                    )
                })
                .into_any_element();
        }

        let max_panel_h = (f32::from(window.viewport_size().height) - 110.0).clamp(320.0, 560.0);
        let (wx_label, wx_tone) = match snap.state {
            RemoteConnectionState::Connected => ("微信在线", BadgeTone::Green),
            RemoteConnectionState::Paused if snap.bound => ("微信已暂停", BadgeTone::Neutral),
            RemoteConnectionState::SessionExpired { .. }
            | RemoteConnectionState::Error { .. }
                if snap.bound =>
            {
                ("微信异常", BadgeTone::Amber)
            }
            _ => ("未绑微信", BadgeTone::Neutral),
        };
        let input_empty = self.bot_dock_input.read(cx).value().trim().is_empty();
        let has_messages = !snap.messages.is_empty();

        let header = div()
            .h(px(44.0))
            .px_3p5()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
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
                    .gap_2()
                    .min_w_0()
                    .child(icon(IconName::Sparkles, 14.0).text_color(c(ACCENT_BLUE)))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("总控管家"),
                    )
                    .child(
                        div()
                            .id("bot-dock-wx-badge")
                            .cursor_pointer()
                            .tooltip(tip("点击进入「设置 → 远程控制」配置微信"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_remote_settings(cx);
                            }))
                            .child(badge(wx_label, wx_tone)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(has_messages, |r| {
                        r.child(
                            Button::new("bot-dock-clear")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Trash)
                                .tooltip("清空总控对话记录")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.service.clear_bot_messages();
                                    this.bot_dock_seen_count = 0;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("bot-dock-settings")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Settings)
                            .tooltip("远程控制与微信设置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.open_remote_settings(cx);
                            })),
                    )
                    .child(
                        Button::new("bot-dock-close")
                            .xsmall()
                            .ghost()
                            .icon(IconName::X)
                            .tooltip("收起 (Esc)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close_bot_dock(cx);
                            })),
                    ),
            );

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
            .gap_2p5()
            .when(!has_messages && !snap.busy, |d| {
                d.child(
                    div()
                        .flex_1()
                        .py_6()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_3()
                        .child(
                            div()
                                .w(px(36.0))
                                .h(px(36.0))
                                .rounded_xl()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(IconName::Bot, 18.0).text_color(c(TEXT_SECONDARY))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child("跨项目总控管家 · 与微信双向同步"),
                        )
                        .child(
                            div()
                                .max_w(px(300.0))
                                .text_center()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_MUTED))
                                .child("直接提问查全局进度、跨项目新建/派发任务、审批放行或查看改动。"),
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
                                        "查看工作区改动",
                                        "项目",
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, prompt)| {
                                        let prompt_s = prompt.to_owned();
                                        div()
                                            .id(SharedString::from(format!("bot-starter-{i}")))
                                            .px_2p5()
                                            .py(px(4.0))
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER))
                                                    .border_color(c(BORDER_STRONG))
                                            })
                                            .text_size(fs(11.0))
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

        let quick_bar = div()
            .px_3()
            .pt_2()
            .pb_1()
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .children(
                [
                    ("全局进度", "帮我汇总下当前所有项目和活跃会话的进度与待审批"),
                    ("项目", "项目"),
                    ("会话", "会话"),
                    ("改动", "改动"),
                    ("看全文", "看全文"),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, (label, cmd))| {
                    let cmd_s = cmd.to_owned();
                    div()
                        .id(SharedString::from(format!("bot-quick-chip-{i}")))
                        .px_2()
                        .py(px(2.0))
                        .rounded_md()
                        .cursor_pointer()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .text_size(fs(10.5))
                        .text_color(c(TEXT_SECONDARY))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_bot_dock_text(cmd_s.clone(), cx);
                        }))
                        .child(label)
                }),
            );

        let footer = div()
            .px_3()
            .pb_3()
            .pt_1()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w_0().child(field_input(&self.bot_dock_input)))
            .child(
                Button::new("bot-dock-send")
                    .small()
                    .primary()
                    .w(px(32.0))
                    .h(px(32.0))
                    .px_0()
                    .rounded(px(6.0))
                    .icon(IconName::ArrowUp)
                    .disabled(snap.busy || input_empty)
                    .tooltip("发送 (Enter)")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.submit_bot_dock_input(window, cx);
                    })),
            );

        div()
            .id("global-bot-dock-panel")
            .absolute()
            .right(px(16.0))
            .bottom(px(36.0))
            .w(px(420.0))
            .h(px(max_panel_h))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(body)
            .child(quick_bar)
            .child(footer)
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
                        .max_w(px(320.0))
                        .px_3()
                        .py_2()
                        .rounded_xl()
                        .bg(c(BG_ACTIVE))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(12.0))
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
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_start()
                .gap_0p5()
                .child(
                    div()
                        .w_full()
                        .px_3()
                        .py_2()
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
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(fs(12.0))
                                .text_color(c(TEXT_PRIMARY))
                                .child(msg.text.clone()),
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
                                    .tooltip("复制内容")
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
