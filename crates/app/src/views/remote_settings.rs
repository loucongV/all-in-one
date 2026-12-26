//! Settings → 远程控制（微信 iLink）view with native GPUI canvas QR code rendering,
//! single-user whitelist status, Bot workspace link, and live remote activity log.

use aio_workbench::{
    QrMatrix, RemoteConnectionState, RemoteDirection, WeixinRemoteSnapshot,
};
use gpui::{
    AnyElement, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Pixels, Point, SharedString, Size, StatefulInteractiveElement, Styled, canvas, div, fill,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Sizable, switch::Switch};

use crate::app_view::{AioApp, DomainTab, SettingsSection};
use crate::theme::*;
use crate::ui::{
    BadgeTone, badge, icon_badge_box, setting_row, setting_row_divider, surface_card,
};

impl AioApp {
    /// Jumps straight to「设置 → 远程控制」from the status bar or command palette.
    pub fn open_remote_settings(&mut self, cx: &mut Context<Self>) {
        self.close_modal(cx);
        self.close_machine_load_popover(cx);
        if self.domain == DomainTab::Ssh {
            self.hosts.update(cx, |view, _| view.on_leave_domain());
        }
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
        let body = self.render_remote_card_body(&snap, mono_font.clone(), cx);

        div()
            .w_full()
            .max_w(px(780.0))
            .mx_auto()
            .px_6()
            .py_6()
            .flex()
            .flex_col()
            .gap_5()
            .child(
                div()
                    .text_size(crate::theme::text_title())
                    .line_height(crate::theme::lh_title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("远程控制"),
            )
            // Main WeChat iLink card
            .child(
                surface_card()
                    .child(
                        div()
                            .px_4()
                            .py_3()
                            .rounded_t(px(RADIUS_LG - 1.0))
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
                                    .gap_2p5()
                                    .min_w_0()
                                    .child(icon_badge_box(
                                        32.0,
                                        IconName::MessagesSquare,
                                        16.0,
                                        ACCENT_GREEN,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .line_height(lh_ui())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("个人微信"),
                                            )
                                            .child(badge(status_label, status_tone)),
                                    ),
                            )
                            .child(header_actions),
                    )
                    .child(body),
            )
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
                compact_button("weixin-cancel-qr")
                    .px_3()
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
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(text_caption())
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
                        .px_2p5()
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
            _ => compact_primary_button("weixin-start-bind")
                .icon(IconName::Link2)
                .label("扫码绑定")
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
        mono_font: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &snap.state {
            RemoteConnectionState::Unbound => div()
                .px_4()
                .py_4()
                .text_size(text_caption())
                .text_color(c(TEXT_SECONDARY))
                .child("扫码绑定个人微信后，即可直接用自然语言与本机 Bot 对话。")
                .into_any_element(),

            RemoteConnectionState::LoadingQr => div()
                .px_4()
                .py_8()
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .text_size(text_caption())
                .text_color(c(TEXT_SECONDARY))
                .child(icon(IconName::RefreshCw, 14.0).text_color(c(ACCENT_BLUE)))
                .child("正在获取绑定二维码…")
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
                    .gap_5()
                    .child(render_qr_code_widget(qr_matrix.clone(), 176.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(220.0))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .line_height(lh_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(if *scanned {
                                        ACCENT_AMBER
                                    } else {
                                        TEXT_PRIMARY
                                    }))
                                    .child(if *scanned {
                                        "已扫码，请在手机微信确认绑定"
                                    } else {
                                        "使用手机微信「扫一扫」绑定"
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("仅绑定账号可发送消息，随时可暂停或解绑。"),
                            )
                            .child(
                                div()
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
                                        compact_button("weixin-copy-qr-url")
                                            .icon(if copied {
                                                IconName::Check
                                            } else {
                                                IconName::Copy
                                            })
                                            .label(if copied { "已复制" } else { "复制链接" })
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
                .py_3p5()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(text_caption())
                        .text_color(c(ACCENT_AMBER))
                        .child(message.clone()),
                )
                .child(
                    compact_primary_button("weixin-rebind-expired")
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
                .py_3p5()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(RADIUS_MD))
                        .bg(c(ACCENT_RED_BG))
                        .border_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(message.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(snap.bound, |row| {
                            row.child(
                                compact_primary_button("weixin-reconnect")
                                    .icon(IconName::RefreshCw)
                                    .label("立即重连")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.service.ensure_weixin_remote_started();
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            compact_button("weixin-rebind-err")
                                .px_3()
                                .label("重新扫码")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.service.start_weixin_qr_bind();
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),

            RemoteConnectionState::Connected
            | RemoteConnectionState::Paused
            | RemoteConnectionState::Connecting => div()
                .flex()
                .flex_col()
                .child(setting_row(
                    "绑定账号",
                    Some(
                        div()
                            .font_family(mono_font.clone())
                            .text_size(text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .truncate()
                            .child(
                                snap.user_id_masked
                                    .clone()
                                    .unwrap_or_else(|| "已绑定".to_owned()),
                            )
                            .into_any_element(),
                    ),
                    compact_button("weixin-rebind-bound")
                        .px_3()
                        .label("重新扫码")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.service.start_weixin_qr_bind();
                            cx.notify();
                        })),
                ))
                .child(setting_row_divider())
                .child({
                    let ws_tip = SharedString::from(snap.bot_workspace_dir.clone());
                    setting_row(
                        "Bot 空间",
                        Some(
                            div()
                                .id("weixin-bot-workspace-path")
                                .min_w_0()
                                .font_family(mono_font)
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .truncate()
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(ws_tip.clone())
                                        .build(window, cx)
                                })
                                .child(snap.bot_workspace_dir.clone())
                                .into_any_element(),
                        ),
                        compact_button("weixin-open-bot-workspace")
                            .icon(IconName::FolderOpen)
                            .label("打开空间")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_bot_workspace_in_code(window, cx);
                            })),
                    )
                })
                .into_any_element(),
        }
    }

    fn render_remote_activity_card(
        &self,
        snap: &WeixinRemoteSnapshot,
        mono_font: SharedString,
    ) -> impl IntoElement {
        surface_card()
            .child(
                div()
                    .px_4()
                    .py_2p5()
                    .rounded_t(px(RADIUS_LG - 1.0))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(text_caption())
                            .line_height(lh_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("最近动态"),
                    )
                    .child(
                        div()
                            .text_size(text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child(format!("{} 条", snap.activities.len())),
                    ),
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
                        let (tag, tone) = match entry.direction {
                            RemoteDirection::Inbound => ("收到", BadgeTone::Blue),
                            RemoteDirection::Outbound => ("回复", BadgeTone::Green),
                            RemoteDirection::System => ("系统", BadgeTone::Neutral),
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(text_caption())
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_font.clone())
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(entry.timestamp.clone()),
                            )
                            .child(badge(tag, tone).h(px(18.0)).px_1p5())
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

/// Renders a crisp, scannable QR code on a pure white quiet-zone container using GPUI `canvas`.
fn render_qr_code_widget(matrix: QrMatrix, size_px: f32) -> impl IntoElement {
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .p(px(12.0))
        .rounded(px(RADIUS_LG))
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
