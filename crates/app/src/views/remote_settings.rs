//! Settings → 远程控制（微信 iLink）view with native GPUI canvas QR code rendering,
//! single-user whitelist status, session target sync, and live remote activity log.

use aio_workbench::{
    QrMatrix, RemoteConnectionState, RemoteControlMode, RemoteDirection, WeixinRemoteSnapshot,
};
use gpui::{
    AnyElement, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, SharedString, Size, StatefulInteractiveElement, Styled, canvas, div, fill,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Sizable,
    button::{Button, ButtonVariants},
    switch::Switch,
};

use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::*;
use crate::ui::{BadgeTone, badge};

impl AioApp {
    /// Jumps straight to「设置 → 远程控制」from the status bar or command palette.
    pub fn open_remote_settings(&mut self, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.settings_section = SettingsSection::Remote;
        self.domain = DomainTab::Settings;
        cx.notify();
    }

    pub fn render_remote_settings_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.service.weixin_remote_snapshot();
        let mono_font = cx.theme().mono_font_family.clone();

        let (status_label, status_tone) = match &snap.state {
            RemoteConnectionState::Unbound => ("未绑定", BadgeTone::Neutral),
            RemoteConnectionState::LoadingQr => ("获取二维码…", BadgeTone::Blue),
            RemoteConnectionState::AwaitingQrScan { scanned: false, .. } => {
                ("等待扫码", BadgeTone::Blue)
            }
            RemoteConnectionState::AwaitingQrScan { scanned: true, .. } => {
                ("已扫码 · 待确认", BadgeTone::Amber)
            }
            RemoteConnectionState::QrExpired { .. } => ("二维码已过期", BadgeTone::Amber),
            RemoteConnectionState::Connecting => ("连接中…", BadgeTone::Blue),
            RemoteConnectionState::Connected => ("已连接", BadgeTone::Green),
            RemoteConnectionState::Paused => ("已暂停", BadgeTone::Neutral),
            RemoteConnectionState::SessionExpired { .. } => ("授权已失效", BadgeTone::Red),
            RemoteConnectionState::Error { .. } => ("连接异常", BadgeTone::Red),
        };

        let header_actions = self.render_remote_header_actions(&snap, cx);
        let body = self.render_remote_card_body(&snap, cx);

        div()
            .w_full()
            .max_w(px(760.0))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            // Page title
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(fs(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("远程控制"),
                    )
                    .child(
                        div()
                            .text_size(fs(12.0))
                            .text_color(c(TEXT_MUTED))
                            .child("通过微信官方 iLink 通道（纯出向 HTTPS 长轮询，免公网 IP）在手机微信中遥控本机 AI 智能体。"),
                    ),
            )
            // Main WeChat iLink card
            .child(
                div()
                    .w_full()
                    .rounded_xl()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_4()
                            .py_3p5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(34.0))
                                            .h(px(34.0))
                                            .rounded_lg()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                icon(IconName::MessagesSquare, 17.0)
                                                    .text_color(c(ACCENT_GREEN)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child("个人微信（ClawBot / iLink）"),
                                                    )
                                                    .child(badge(status_label, status_tone)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(fs(11.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("单账号白名单校验 · Token 加密存于本机系统凭据库"),
                                            ),
                                    ),
                            )
                            .child(header_actions),
                    )
                    .child(body),
            )
            // Command quick-reference card
            .child(self.render_remote_commands_card(mono_font.clone()))
            // Recent activity card
            .when(!snap.activities.is_empty(), |d| {
                d.child(self.render_remote_activity_card(&snap, mono_font))
            })
            .into_any_element()
    }

    fn render_remote_header_actions(
        &self,
        snap: &WeixinRemoteSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &snap.state {
            RemoteConnectionState::LoadingQr | RemoteConnectionState::AwaitingQrScan { .. } => {
                action_button("weixin-cancel-qr")
                    .ghost()
                    .label("取消")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.service.cancel_weixin_qr_bind();
                        cx.notify();
                    }))
                    .into_any_element()
            }
            _ if snap.bound => div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_SECONDARY))
                                .child(if snap.enabled { "已启用" } else { "已暂停" }),
                        )
                        .child(
                            Switch::new("weixin-remote-enabled")
                                .small()
                                .accessibility_label("启用微信远程控制")
                                .checked(snap.enabled)
                                .on_change(cx.listener(|this, enabled: &bool, _, cx| {
                                    if let Err(err) =
                                        this.service.set_weixin_remote_enabled(*enabled)
                                    {
                                        this.show_toast(format!("切换微信远程控制失败：{err}"), cx);
                                    }
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    compact_danger_button("weixin-unbind")
                        .label("解绑")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Err(err) = this.service.unbind_weixin_remote() {
                                this.show_toast(format!("解绑微信失败：{err}"), cx);
                            } else {
                                this.show_toast("已解绑微信并清除本地 Token", cx);
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
            _ => action_button("weixin-start-bind")
                .primary()
                .icon(IconName::Link2)
                .label("扫码绑定微信")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.service.start_weixin_qr_bind();
                    cx.notify();
                }))
                .into_any_element(),
        }
    }

    fn render_remote_card_body(
        &self,
        snap: &WeixinRemoteSnapshot,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &snap.state {
            RemoteConnectionState::Unbound => div()
                .px_4()
                .py_4()
                .flex()
                .flex_col()
                .gap_2p5()
                .children([
                    (IconName::ShieldCheck, "严格单账号白名单：仅响应扫码绑定者本人的微信消息，陌生人消息自动丢弃。"),
                    (IconName::Lock, "凭据隔离：`bot_token` 仅写入操作系统安全凭据库（DPAPI / Keyring），不落 SQLite 明文。"),
                    (IconName::Zap, "完整任务与审批闭环：在微信直接发任务、切项目/会话，高危操作实时推送审批，回复数字即可放行。"),
                ]
                .into_iter()
                .map(|(ic, text)| {
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .text_size(fs(12.0))
                        .text_color(c(TEXT_SECONDARY))
                        .child(
                            icon(ic, 13.5)
                                .mt(px(2.0))
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        )
                        .child(div().flex_1().min_w_0().child(text))
                }))
                .into_any_element(),

            RemoteConnectionState::LoadingQr => div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .text_size(fs(12.5))
                .text_color(c(TEXT_SECONDARY))
                .child(icon(IconName::RefreshCw, 14.0).text_color(c(ACCENT_BLUE)))
                .child("正在向微信 iLink 服务请求绑定二维码…")
                .into_any_element(),

            RemoteConnectionState::AwaitingQrScan {
                qrcode_url,
                qr_matrix,
                scanned,
            } => {
                let copy_url = qrcode_url.clone();
                let copy_key = "weixin-qr-url".to_owned();
                let copied = self.copied_key.as_deref() == Some(copy_key.as_str());
                div()
                    .px_5()
                    .py_5()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_6()
                    .child(render_qr_code_widget(qr_matrix.clone(), 184.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.0))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if *scanned { ACCENT_AMBER } else { TEXT_PRIMARY }))
                                    .child(if *scanned {
                                        "已扫码，请在手机微信上点击「确认绑定」"
                                    } else {
                                        "请使用手机微信「扫一扫」扫描左侧二维码"
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .text_size(fs(12.0))
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("1. 扫码确认后，微信通讯录将出现专属 AI 联系人")
                                    .child("2. 直接向该联系人发消息即可遥控本机 AIO 执行任务")
                                    .child("3. 仅本人微信可发送指令，可随时在设置页暂停或解绑"),
                            )
                            .child(
                                div()
                                    .pt_1()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        compact_button("weixin-refresh-qr")
                                            .icon(IconName::RefreshCw)
                                            .label("刷新二维码")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.service.start_weixin_qr_bind();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        Button::new("weixin-copy-qr-url")
                                            .xsmall()
                                            .ghost()
                                            .icon(if copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            })
                                            .label("复制授权链接")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.copy_text_with_feedback(
                                                    copy_key.clone(),
                                                    copy_url.clone(),
                                                    Some("已复制微信授权链接"),
                                                    cx,
                                                );
                                            })),
                                    ),
                            ),
                    )
                    .into_any_element()
            }

            RemoteConnectionState::QrExpired { message }
            | RemoteConnectionState::SessionExpired { message } => div()
                .px_4()
                .py_4()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(fs(12.0))
                        .text_color(c(ACCENT_AMBER))
                        .child(message.clone()),
                )
                .child(
                    action_button("weixin-rebind-expired")
                        .primary()
                        .icon(IconName::RefreshCw)
                        .label("重新扫码")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service.start_weixin_qr_bind();
                            cx.notify();
                        })),
                )
                .into_any_element(),

            RemoteConnectionState::Error { message } => div()
                .px_4()
                .py_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .bg(c(ACCENT_RED_BG))
                        .text_size(fs(12.0))
                        .text_color(c(ACCENT_RED))
                        .child(message.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(snap.bound, |row| {
                            row.child(
                                compact_button("weixin-reconnect")
                                    .icon(IconName::RefreshCw)
                                    .label("立即重连")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.service.ensure_weixin_remote_started();
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            compact_ghost_button("weixin-rebind-err")
                                .label("重新扫码绑定")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.service.start_weixin_qr_bind();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),

            RemoteConnectionState::Connected
            | RemoteConnectionState::Paused
            | RemoteConnectionState::Connecting => {
                let target_project_name = snap
                    .active_project_id
                    .as_deref()
                    .and_then(|pid| self.service.get_project(pid))
                    .map(|p| format!("{} ({})", p.name, p.env.label()))
                    .unwrap_or_else(|| "自动跟随首个项目".to_owned());
                let target_session_name = snap
                    .active_session_id
                    .as_deref()
                    .and_then(|sid| self.service.session_snapshot(sid))
                    .map(|s| format!("{} · {}", s.record.title, s.record.agent_kind.name()))
                    .unwrap_or_else(|| "自动匹配或新建会话".to_owned());
                let desktop_has_target = self.selected_project_id.is_some();

                let mode_switcher = div()
                    .p(px(2.0))
                    .rounded_lg()
                    .bg(c(BG_CANVAS))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .children(
                        [
                            (RemoteControlMode::Orchestrator, "总控 Bot"),
                            (RemoteControlMode::DirectSession, "直通会话"),
                        ]
                        .into_iter()
                        .map(|(m, label)| {
                            let active = snap.mode == m;
                            div()
                                .id(SharedString::from(format!("weixin-mode-{m:?}")))
                                .px_2p5()
                                .py(px(3.5))
                                .rounded_md()
                                .cursor_pointer()
                                .bg(if active { c(BG_CARD) } else { c(BG_CANVAS) })
                                .when(!active, |s| s.hover(|h| h.bg(c(BG_HOVER))))
                                .text_size(fs(11.5))
                                .font_weight(if active {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(c(if active {
                                    TEXT_PRIMARY
                                } else {
                                    TEXT_MUTED
                                }))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(err) = this.service.set_weixin_remote_mode(m) {
                                        this.show_toast(format!("切换模式失败：{err}"), cx);
                                    }
                                    cx.notify();
                                }))
                                .child(label)
                        }),
                    )
                    .into_any_element();

                div()
                    .flex()
                    .flex_col()
                    .child(remote_meta_row(
                        "交互模式",
                        match snap.mode {
                            RemoteControlMode::Orchestrator => {
                                "总控管家 Bot（支持语音跨项目调度与长回复摘要）".to_owned()
                            }
                            RemoteControlMode::DirectSession => {
                                "直通当前会话（零中转延迟，直接发给焦点会话）".to_owned()
                            }
                        },
                        Some("微信内也可随时发「专注模式」或「回总控」切换".to_owned()),
                        mode_switcher,
                    ))
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(remote_meta_row(
                        "已绑定微信账号",
                        snap.user_id_masked
                            .clone()
                            .unwrap_or_else(|| "已绑定".to_owned()),
                        Some("仅允许该账号发送远程指令".to_owned()),
                        div().into_any_element(),
                    ))
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(remote_meta_row(
                        "默认路由目标",
                        format!("{target_project_name} / {target_session_name}"),
                        Some("也可在微信中通过 /use、/session、/new 随时切换".to_owned()),
                        if desktop_has_target {
                            compact_button("weixin-sync-desktop-target")
                                .label("同步为当前会话")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.service.set_weixin_remote_target(
                                        this.selected_project_id.clone(),
                                        this.selected_session_id.clone(),
                                    );
                                    this.show_toast("已将微信默认目标同步为当前桌面会话", cx);
                                    cx.notify();
                                }))
                                .into_any_element()
                        } else {
                            div().into_any_element()
                        },
                    ))
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(remote_meta_row(
                        "凭据与通信安全",
                        "iLink HTTPS 长轮询 · 系统凭据库加密保管".to_owned(),
                        Some("24 小时无互动后在微信先发一句即可恢复上下文".to_owned()),
                        compact_ghost_button("weixin-rebind-bound")
                            .label("重新扫码")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service.start_weixin_qr_bind();
                                cx.notify();
                            }))
                            .into_any_element(),
                    ))
                    .into_any_element()
            }
        }
    }

    fn render_remote_commands_card(&self, mono_font: SharedString) -> impl IntoElement {
        let commands = [
            ("🎙️ 直接说语音", "「看下几个项目都在跑啥 / 有没待审批」"),
            ("🎙️ 语音跨项目派活", "「给 finance 用 Codex 开会话查报错」"),
            ("🎙️ 语音追问进度", "「刚才那个改了啥文件，总结给我」"),
            ("看全文 / 最近", "长回复自动提炼摘要，发「看全文」看原文"),
            ("项目 / 会话 / 模型", "发列表后直接回数字秒切（无需敲 /）"),
            ("@项目名 任务", "文字版跨项目一键派活"),
            ("专注模式 / 回总控", "切换直通单会话或总控 Bot 调度"),
            ("改动 / 状态 / 停止", "查看 Git 变更、状态或中止运行中任务"),
            ("1 / 允许 / 拒绝", "审批回复（语音放行/中止自动二次确认）"),
            ("帮助 / ?", "在微信内随时查看完整指令卡片"),
        ];

        div()
            .w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("微信端快捷指令"),
                    )
                    .child(
                        div()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child("直接发自然语言即向当前会话派发任务"),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_wrap()
                    .gap_2p5()
                    .children(commands.into_iter().map(|(cmd, desc)| {
                        div()
                            .w(px(330.0))
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_md()
                                    .bg(c(BG_CANVAS))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .font_family(mono_font.clone())
                                    .text_size(fs(11.0))
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(cmd),
                            )
                            .child(
                                div()
                                    .text_size(fs(11.5))
                                    .text_color(c(TEXT_SECONDARY))
                                    .truncate()
                                    .child(desc),
                            )
                    })),
            )
    }

    fn render_remote_activity_card(
        &self,
        snap: &WeixinRemoteSnapshot,
        mono_font: SharedString,
    ) -> impl IntoElement {
        div()
            .w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_4()
                    .py_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("最近远程动态"),
            )
            .child(
                div()
                    .id("weixin-remote-activity-list")
                    .max_h(px(180.0))
                    .overflow_y_scroll()
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(snap.activities.iter().map(|entry| {
                        let (tag, col) = match entry.direction {
                            RemoteDirection::Inbound => ("收到", ACCENT_BLUE),
                            RemoteDirection::Outbound => ("回复", ACCENT_GREEN),
                            RemoteDirection::System => ("系统", TEXT_MUTED),
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(fs(11.5))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_font.clone())
                                    .text_size(fs(10.5))
                                    .text_color(c(TEXT_MUTED))
                                    .child(entry.timestamp.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(fs(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(col))
                                    .child(tag),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(entry.summary.clone()),
                            )
                    })),
            )
    }
}

fn remote_meta_row(
    title: &'static str,
    value: String,
    hint: Option<String>,
    trailing: AnyElement,
) -> gpui::Div {
    div()
        .px_4()
        .py_3()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(fs(11.5))
                        .text_color(c(TEXT_MUTED))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(fs(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_PRIMARY))
                        .truncate()
                        .child(value),
                )
                .when_some(hint, |d, h| {
                    d.child(
                        div()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(h),
                    )
                }),
        )
        .child(div().flex_shrink_0().child(trailing))
}

/// Renders a crisp, scannable QR code on a pure white quiet-zone container using GPUI `canvas`.
fn render_qr_code_widget(matrix: QrMatrix, size_px: f32) -> impl IntoElement {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .p(px(12.0))
        .rounded_xl()
        .bg(c(0xFFFFFF))
        .border_1()
        .border_color(c(BORDER_STRONG))
        .child(
            canvas(
                move |_bounds, _window, _cx| {},
                move |bounds: Bounds<Pixels>, _, window, _cx| {
                    let count = matrix.width;
                    if count == 0 {
                        return;
                    }
                    let side = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
                    let cell = side / count as f32;
                    let offset_x =
                        f32::from(bounds.origin.x) + (f32::from(bounds.size.width) - side) * 0.5;
                    let offset_y =
                        f32::from(bounds.origin.y) + (f32::from(bounds.size.height) - side) * 0.5;
                    let dark = c(0x0E0F12);
                    for row in 0..count {
                        for col in 0..count {
                            if matrix.modules.get(row * count + col).copied().unwrap_or(false) {
                                // Overlap subpixel seams slightly (+0.35px) so HiDPI scaling never shows white hairlines.
                                let x = offset_x + col as f32 * cell;
                                let y = offset_y + row as f32 * cell;
                                window.paint_quad(fill(
                                    Bounds {
                                        origin: Point::new(px(x), px(y)),
                                        size: Size::new(px(cell + 0.35), px(cell + 0.35)),
                                    },
                                    dark,
                                ));
                            }
                        }
                    }
                },
            )
            .size_full(),
        )
}
