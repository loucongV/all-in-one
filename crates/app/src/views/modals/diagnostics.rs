use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative,
};

use super::modal_shadow;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, format_pct, format_pct_int, format_tokens, icon,
};
use crate::views::agent_stage::TimelineSlot;
use crate::views::agent_stage::composer::format_quota_time;

impl AioApp {
    pub(super) fn render_usage_modal(
        &self,
        slot: TimelineSlot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let snap = match slot {
            TimelineSlot::Main => self.current_snapshot(),
            TimelineSlot::Bot => self.active_bot_session_snapshot(),
        };
        let (kind, project_id) = self.scope_for(slot);
        let report = self.service.agent_report(kind, project_id.as_deref());
        let quota_state = self
            .service
            .quota_state_for_scope(kind, project_id.as_deref());
        let health = report.health;
        let quota = quota_state.snapshot;
        let probing_quota = quota_state.probing;
        let poll_mins = (quota_state.poll_interval_secs / 60).max(1);
        let refresh_project = project_id.clone();

        let (ctx_used, ctx_size, in_tok, out_tok, thought_tok, cached_tok, sess_title) = match &snap
        {
            Some(s) => (
                s.record.context_used,
                s.record.context_size,
                s.record.total_input_tokens,
                s.record.total_output_tokens,
                s.record.total_thought_tokens,
                s.record.total_cached_tokens,
                Some(s.record.title.clone()),
            ),
            None => (0, 0, 0, 0, 0, 0, None),
        };
        let ctx_ratio = if ctx_size > 0 {
            (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ctx_bar_color = if ctx_ratio > 0.85 {
            c(ACCENT_RED)
        } else if ctx_ratio > 0.65 {
            c(ACCENT_AMBER)
        } else {
            c(ACCENT_BLUE)
        };

        let tier_label = health
            .tier_name
            .clone()
            .unwrap_or_else(|| kind.name().to_string());
        let subtitle = match sess_title {
            Some(title) => Some(format!("{title}  ·  {tier_label}")),
            None => Some(tier_label),
        };
        let fetched_hint = if let Some(q) = quota.as_ref() {
            let status_tail = if probing_quota {
                "正在刷新…"
            } else {
                ""
            };
            if status_tail.is_empty() {
                format!(
                    "更新于 {} · 每 {poll_mins} 分钟自动轮询",
                    format_quota_time(&q.fetched_at)
                )
            } else {
                format!(
                    "更新于 {} · {status_tail}",
                    format_quota_time(&q.fetched_at)
                )
            }
        } else if probing_quota {
            "正在获取最新配额…".to_string()
        } else if let Some(err) = quota_state.error.as_deref() {
            format!("配额刷新失败：{err}")
        } else {
            format!("暂无可用配额 · 每 {poll_mins} 分钟自动轮询")
        };

        let stat_cell = |label: &'static str, value: String| {
            div()
                .flex_1()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(c(BG_PANEL))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(crate::theme::fs(10.0))
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(value),
                )
        };

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "用量与配额",
                subtitle,
                "modal-close-usage",
                cx,
            ))
            .child(
                div()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        // Session Context & Token Summary Card
                        div()
                            .p_4()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("当前会话上下文"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "{} / {}",
                                                        format_tokens(ctx_used),
                                                        if ctx_size > 0 {
                                                            format_tokens(ctx_size)
                                                        } else {
                                                            "1.00M".to_string()
                                                        }
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(format_pct(ctx_ratio)),
                                            ),
                                    ),
                            )
                            .child(usage_bar(ctx_ratio as f32, ctx_bar_color))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(stat_cell("输入 Token", format_tokens(in_tok)))
                                    .child(stat_cell("输出 Token", format_tokens(out_tok)))
                                    .child(stat_cell("思考 Token", format_tokens(thought_tok)))
                                    .child(stat_cell("缓存命中", format_tokens(cached_tok))),
                            ),
                    )
                    .child(
                        // Account Quota Card (fixed min height so loading -> loaded doesn't jump)
                        div()
                            .min_h(px(184.0))
                            .p_4()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("账户配额（剩余可用）"),
                                    )
                                    .child(
                                        div()
                                            .id("usage-modal-refresh-btn")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY))
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.service.refresh_quota_for_scope(
                                                    kind,
                                                    refresh_project.as_deref(),
                                                    true,
                                                );
                                                cx.notify();
                                            }))
                                            .child(
                                                icon(IconName::RefreshCw, 11.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            )
                                            .child(if probing_quota { "刷新中…" } else { "刷新" }),
                                    ),
                            )
                            .when(quota.is_none() && probing_quota, |d| {
                                d.children((0..2).map(|_| {
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .w(px(120.0))
                                                .h(px(10.0))
                                                .rounded_sm()
                                                .bg(c(BG_CARD)),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(c(BG_CARD)),
                                        )
                                }))
                            })
                            .when_some(quota, |d, q| {
                                d.children(q.groups.into_iter().map(|g| {
                                    div()
                                        .p_3()
                                        .rounded_md()
                                        .bg(c(BG_PANEL))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(g.name),
                                        )
                                        .children(g.buckets.into_iter().map(|b| {
                                            let bar_color = if b.remaining_fraction < 0.15 {
                                                c(ACCENT_RED)
                                            } else if b.remaining_fraction < 0.35 {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(ACCENT_GREEN)
                                            };
                                            let reset_label = b
                                                .reset_time
                                                .filter(|s| !s.is_empty())
                                                .map(|r| format!("重置: {r}"));
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .text_size(crate::theme::fs(11.0))
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_2()
                                                                .child(
                                                                    div()
                                                                        .text_color(c(
                                                                            TEXT_SECONDARY,
                                                                        ))
                                                                        .child(b.window),
                                                                )
                                                                .when_some(
                                                                    reset_label,
                                                                    |row, reset| {
                                                                        row.child(
                                                                            div()
                                                                                .text_size(px(
                                                                                    10.0,
                                                                                ))
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child(reset),
                                                                        )
                                                                    },
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .font_weight(
                                                                    gpui::FontWeight::SEMIBOLD,
                                                                )
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(format_pct_int(
                                                                    b.remaining_fraction,
                                                                )),
                                                        ),
                                                )
                                                .child(usage_bar(
                                                    b.remaining_fraction as f32,
                                                    bar_color,
                                                ))
                                        }))
                                }))
                            }),
                    ),
            )
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(fetched_hint),
                    )
                    .child(
                        action_button("modal-close-usage-footer")
                            .label("关闭")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
    }

    pub(super) fn render_mcp_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.current_report();
        let servers = report.servers;
        let count = servers.len();

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.render_modal_header(
                "MCP 服务器",
                Some(format!("{} · 只读原生配置", self.current_scope().0.name())),
                "modal-close-mcp",
                cx,
            ))
            .child(
                div()
                    .h(px(340.0))
                    .id("modal-mcp-scroll")
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(servers.is_empty(), |d| {
                        d.child(
                            div()
                                .h(px(300.0))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .h(px(36.0))
                                        .rounded_lg()
                                        .bg(c(BG_CHROME))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(IconName::Plug, 16.0).text_color(c(TEXT_MUTED))),
                                )
                                .child(div().text_xs().text_color(c(TEXT_SECONDARY)).child(
                                    if report.probing {
                                        "正在探测…"
                                    } else {
                                        "暂无可用 MCP 服务器"
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(crate::theme::fs(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("可前往设置中的 Agent 详情查看探测状态"),
                                ),
                        )
                    })
                    .children(servers.into_iter().map(|srv| {
                        div()
                            .px_3p5()
                            .py_2p5()
                            .rounded_lg()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(6.0))
                                                    .h(px(6.0))
                                                    .rounded_full()
                                                    .bg(c(ACCENT_GREEN)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(srv.name),
                                            )
                                            .child(
                                                div()
                                                    .px_1p5()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(c(BG_CARD))
                                                    .text_size(crate::theme::fs(10.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(srv.transport),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(srv.target),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(srv.source),
                            )
                    })),
            )
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(format!("共 {count} 个已配置 MCP")),
                    )
                    .child(
                        action_button("modal-close-mcp-footer")
                            .label("关闭")
                            .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx))),
                    ),
            )
    }

}

fn usage_bar(fraction: f32, fill: gpui::Hsla) -> impl IntoElement {
    let clamped = fraction.clamp(0.0, 1.0);
    div()
        .w_full()
        .h(px(5.0))
        .rounded_full()
        .bg(c(BG_CARD))
        .overflow_hidden()
        .child(div().h_full().w(relative(clamped)).rounded_full().bg(fill))
}

