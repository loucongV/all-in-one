use chrono::{DateTime, Local};
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px, relative,
};

use super::modal_shadow;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG,
    ACCENT_BLUE_BORDER, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER, BG_ACTIVE,
    BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize,
    RADIUS_LG, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, format_pct,
    format_pct_int, format_tokens, icon, is_light_theme, text_caption, text_micro, text_ui,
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
        let (ctx_fill_tok, ctx_partial_bg_tok, ctx_partial_border_tok) = if ctx_ratio > 0.85 {
            (ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER)
        } else if ctx_ratio > 0.65 {
            (ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER)
        } else {
            (ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_BORDER)
        };
        let ctx_free = ctx_size.saturating_sub(ctx_used);
        let ctx_free_ratio = (1.0 - ctx_ratio).clamp(0.0, 1.0);
        let card_bg = if is_light_theme() { BG_CARD } else { BG_CHROME };
        let empty_cell_bg = if is_light_theme() { BG_HOVER } else { BG_ACTIVE };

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

        let stat_pair = |label: &'static str, value: String| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(text_ui())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(TEXT_PRIMARY))
                        .child(value),
                )
        };
        let now_local = Local::now();

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .rounded(px(RADIUS_LG))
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
                    .gap_5()
                    .child(
                        // Section 1: Compact 10×10 true-square Context Matrix (left) + clean telemetry (right)
                        div()
                            .p_4()
                            .rounded(px(RADIUS_LG))
                            .bg(c(card_bg))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_5()
                            .child(
                                // Left: compact 10×10 miniature true-square grid (107×107px, 1 cell = 1%)
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_2()
                                    .child(render_context_square_grid(
                                        ctx_ratio,
                                        ctx_fill_tok,
                                        ctx_partial_bg_tok,
                                        ctx_partial_border_tok,
                                        empty_cell_bg,
                                    ))
                                    .child(
                                        div()
                                            .font_family("JetBrains Mono")
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child("100 格 · 每格 1%"),
                                    ),
                            )
                            .child(
                                // Right: Hero context percentage + calm 2×2 cumulative token stats
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("当前会话上下文"),
                                            )
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_title())
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(if ctx_ratio > 0.65 {
                                                        ctx_fill_tok
                                                    } else {
                                                        TEXT_PRIMARY
                                                    }))
                                                    .child(format_pct(ctx_ratio)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .text_size(text_caption())
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_color(c(TEXT_SECONDARY))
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
                                            .when(ctx_size > 0, |row| {
                                                row.child(
                                                    div()
                                                        .font_family("JetBrains Mono")
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format!(
                                                            "剩余 {} ({})",
                                                            format_tokens(ctx_free),
                                                            format_pct(ctx_free_ratio)
                                                        )),
                                                )
                                            }),
                                    )
                                    .child(div().w_full().h_px().bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_2p5()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_4()
                                                    .child(stat_pair(
                                                        "输入 Token",
                                                        format_tokens(in_tok),
                                                    ))
                                                    .child(stat_pair(
                                                        "输出 Token",
                                                        format_tokens(out_tok),
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_4()
                                                    .child(stat_pair(
                                                        "思考 Token",
                                                        format_tokens(thought_tok),
                                                    ))
                                                    .child(stat_pair(
                                                        "缓存命中",
                                                        format_tokens(cached_tok),
                                                    )),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        // Section 2: Account Quota (serene single-card list with whisper-thin 4px smooth bars)
                        div()
                            .min_h(px(148.0))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .px_0p5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_baseline()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(text_ui())
                                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("账户配额"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("剩余可用"),
                                            ),
                                    )
                                    .child(
                                        crate::ui::ghost_pill_trigger(
                                            "usage-modal-refresh-btn",
                                            false,
                                        )
                                        .h(px(26.0))
                                        .px_2()
                                        .text_size(text_caption())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.service.refresh_quota_for_scope(
                                                kind,
                                                refresh_project.as_deref(),
                                                true,
                                            );
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(IconName::RefreshCw, 12.0)
                                                .text_color(c(TEXT_SECONDARY)),
                                        )
                                        .child(if probing_quota { "刷新中…" } else { "刷新" }),
                                    ),
                            )
                            .when(quota.is_none() && probing_quota, |d| {
                                d.child(
                                    div()
                                        .p_4()
                                        .rounded(px(RADIUS_LG))
                                        .bg(c(card_bg))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_3()
                                        .child(
                                            div()
                                                .w(px(136.0))
                                                .h(px(12.0))
                                                .rounded(px(4.0))
                                                .bg(c(empty_cell_bg)),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .h(px(4.0))
                                                .rounded_full()
                                                .bg(c(empty_cell_bg)),
                                        ),
                                )
                            })
                            .when_some(quota, |d, q| {
                                d.child(
                                    div()
                                        .rounded(px(RADIUS_LG))
                                        .bg(c(card_bg))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .children(q.groups.into_iter().enumerate().map(
                                            |(group_ix, g)| {
                                                let mut buckets: Vec<(
                                                    u8,
                                                    String,
                                                    f64,
                                                    Option<String>,
                                                )> = g
                                                    .buckets
                                                    .into_iter()
                                                    .map(|b| {
                                                        let (order, label) =
                                                            quota_window_display(&b.window);
                                                        let reset = b
                                                            .reset_time
                                                            .as_deref()
                                                            .and_then(|raw| {
                                                                format_reset_time_human(
                                                                    raw, now_local,
                                                                )
                                                            });
                                                        (order, label, b.remaining_fraction, reset)
                                                    })
                                                    .collect();
                                                buckets.sort_by_key(|(order, _, _, _)| *order);

                                                div()
                                                    .px_4()
                                                    .py_3p5()
                                                    .when(group_ix > 0, |row| {
                                                        row.border_t_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .gap_2p5()
                                                    .child(
                                                        div()
                                                            .text_size(text_ui())
                                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(g.name),
                                                    )
                                                    .children(buckets.into_iter().map(
                                                        |(_, window_label, rem, reset_label)| {
                                                            let fill_tok = if rem < 0.15 {
                                                                ACCENT_RED
                                                            } else if rem < 0.35 {
                                                                ACCENT_AMBER
                                                            } else {
                                                                ACCENT_GREEN
                                                            };
                                                            div()
                                                                .flex()
                                                                .flex_col()
                                                                .gap_1p5()
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_baseline()
                                                                        .justify_between()
                                                                        .gap_2()
                                                                        .child(
                                                                            div()
                                                                                .min_w_0()
                                                                                .flex()
                                                                                .items_baseline()
                                                                                .gap_2()
                                                                                .child(
                                                                                    div()
                                                                                        .flex_shrink_0()
                                                                                        .text_size(
                                                                                            text_caption(),
                                                                                        )
                                                                                        .text_color(c(
                                                                                            TEXT_SECONDARY,
                                                                                        ))
                                                                                        .child(
                                                                                            window_label,
                                                                                        ),
                                                                                )
                                                                                .when_some(
                                                                                    reset_label,
                                                                                    |row, reset| {
                                                                                        row.child(
                                                                                            div()
                                                                                                .truncate()
                                                                                                .text_size(
                                                                                                    text_caption(),
                                                                                                )
                                                                                                .text_color(
                                                                                                    c(TEXT_MUTED),
                                                                                                )
                                                                                                .child(
                                                                                                    reset,
                                                                                                ),
                                                                                        )
                                                                                    },
                                                                                ),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .flex_shrink_0()
                                                                                .font_family(
                                                                                    "JetBrains Mono",
                                                                                )
                                                                                .text_size(
                                                                                    text_caption(),
                                                                                )
                                                                                .font_weight(
                                                                                    gpui::FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(c(
                                                                                    if rem < 0.35 {
                                                                                        fill_tok
                                                                                    } else {
                                                                                        TEXT_PRIMARY
                                                                                    },
                                                                                ))
                                                                                .child(
                                                                                    format_pct_int(
                                                                                        rem,
                                                                                    ),
                                                                                ),
                                                                        ),
                                                                )
                                                                .child(render_smooth_quota_bar(
                                                                    rem,
                                                                    fill_tok,
                                                                    empty_cell_bg,
                                                                ))
                                                        },
                                                    ))
                                            },
                                        )),
                                )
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
                            .font_family("JetBrains Mono")
                            .text_size(text_caption())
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

const CONTEXT_GRID_COLS: usize = 10;
const CONTEXT_GRID_ROWS: usize = 10;
const CONTEXT_GRID_TOTAL: usize = CONTEXT_GRID_COLS * CONTEXT_GRID_ROWS;

/// Splits a `[0.0, 1.0]` context occupancy ratio into `(full_cells, has_partial, free_cells)`
/// over 100 discrete percentage cells (`10 × 10` true-square matrix).
fn context_grid_cell_counts(ratio: f64) -> (usize, bool, usize) {
    // Quantize to 0.1% so displayed percentage (`29.0%`) and cell count never disagree on
    // binary floating-point boundaries like `0.29 * 100.0 == 28.999999999999996`.
    let tenths = (ratio.clamp(0.0, 1.0) * (CONTEXT_GRID_TOTAL as f64 * 10.0)).round() as usize;
    let max_tenths = CONTEXT_GRID_TOTAL * 10;
    let clamped = tenths.min(max_tenths);
    let full = clamped / 10;
    let partial = full < CONTEXT_GRID_TOTAL && (clamped % 10) >= 2;
    let free = CONTEXT_GRID_TOTAL.saturating_sub(full + usize::from(partial));
    (full, partial, free)
}

/// Compact 10×10 (`100` true `9×9px` squares, `3px` gap = `117×117px`) Claude Code-style
/// Context Matrix tile.
fn render_context_square_grid(
    ratio: f64,
    fill_tok: u32,
    partial_bg_tok: u32,
    partial_border_tok: u32,
    empty_bg_tok: u32,
) -> impl IntoElement {
    let (full, has_partial, _) = context_grid_cell_counts(ratio);
    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .children((0..CONTEXT_GRID_ROWS).map(move |row_ix| {
            let row_start = row_ix * CONTEXT_GRID_COLS;
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .children((0..CONTEXT_GRID_COLS).map(move |col_ix| {
                    let cell_ix = row_start + col_ix;
                    if cell_ix < full {
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded(px(2.0))
                            .bg(c(fill_tok))
                    } else if has_partial && cell_ix == full {
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded(px(2.0))
                            .bg(c(partial_bg_tok))
                            .border_1()
                            .border_color(c(partial_border_tok))
                    } else {
                        div()
                            .w(px(9.0))
                            .h(px(9.0))
                            .rounded(px(2.0))
                            .bg(c(empty_bg_tok))
                    }
                }))
        }))
}

/// Whisper-thin `4px` continuous smooth progress bar for account quota windows.
fn render_smooth_quota_bar(
    remaining_fraction: f64,
    fill_tok: u32,
    empty_bg_tok: u32,
) -> impl IntoElement {
    let clamped = remaining_fraction.clamp(0.0, 1.0) as f32;
    div()
        .w_full()
        .h(px(4.0))
        .rounded_full()
        .bg(c(empty_bg_tok))
        .overflow_hidden()
        .child(div().h_full().w(relative(clamped)).rounded_full().bg(c(fill_tok)))
}

fn quota_window_display(raw: &str) -> (u8, String) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("5h")
        || lower.contains("5-hour")
        || lower.contains("5 hour")
        || trimmed.contains("5 小时")
        || trimmed.contains("5小时")
    {
        (0, "5 小时窗口".to_owned())
    } else if lower.contains("day")
        || lower == "1d"
        || lower.contains("daily")
        || trimmed == "1 天"
        || trimmed == "每日"
    {
        (1, "每日窗口".to_owned())
    } else if lower.contains("week")
        || lower == "7d"
        || lower.contains("7-day")
        || trimmed.contains("7 天")
        || trimmed.contains("7天")
        || trimmed.contains("每周")
    {
        (2, "每周窗口".to_owned())
    } else if lower.contains("month") || lower == "30d" || trimmed.contains("30 天") {
        (3, "每月窗口".to_owned())
    } else {
        (4, trimmed.to_owned())
    }
}

/// Converts raw RFC3339 reset timestamps (`2026-12-30T13:48:39Z`) into human-readable local
/// countdown labels (`4 小时 38 分后重置 · 13:58` / `6 天后重置 · 12/30 21:48`).
fn format_reset_time_human(raw: &str, now: DateTime<Local>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) else {
        return Some(format!("重置：{trimmed}"));
    };
    let local_dt = parsed.with_timezone(&Local);
    let secs = (local_dt - now).num_seconds();
    if secs <= 0 {
        return Some("即将重置".to_owned());
    }
    let mins = secs / 60;
    let hours = mins / 60;
    let days = hours / 24;
    if days >= 1 {
        let clock = local_dt.format("%m/%d %H:%M");
        Some(format!("{days} 天后重置 · {clock}"))
    } else if hours >= 1 {
        let rem_mins = mins % 60;
        let clock = local_dt.format("%H:%M");
        if rem_mins > 0 {
            Some(format!("{hours} 小时 {rem_mins} 分后重置 · {clock}"))
        } else {
            Some(format!("{hours} 小时后重置 · {clock}"))
        }
    } else {
        let m = mins.max(1);
        let clock = local_dt.format("%H:%M");
        Some(format!("{m} 分钟后重置 · {clock}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn context_grid_cells_always_sum_to_100() {
        assert_eq!(context_grid_cell_counts(0.0), (0, false, 100));
        assert_eq!(context_grid_cell_counts(0.29), (29, false, 71));
        assert_eq!(context_grid_cell_counts(0.294), (29, true, 70));
        assert_eq!(context_grid_cell_counts(1.0), (100, false, 0));
        assert_eq!(context_grid_cell_counts(1.4), (100, false, 0));
    }

    #[test]
    fn quota_windows_sort_short_before_long() {
        let (o5, l5) = quota_window_display("5h");
        let (ow, lw) = quota_window_display("weekly");
        assert!(o5 < ow);
        assert_eq!(l5, "5 小时窗口");
        assert_eq!(lw, "每周窗口");
    }

    #[test]
    fn reset_time_formats_rfc3339_to_human_countdown() {
        let now = Local.with_ymd_and_hms(2026, 12, 24, 9, 20, 0).unwrap();
        let target = (now + chrono::Duration::hours(4) + chrono::Duration::minutes(38)).to_rfc3339();
        let formatted = format_reset_time_human(&target, now).unwrap();
        assert!(formatted.starts_with("4 小时 38 分后重置 · "));
        assert_eq!(
            format_reset_time_human("明天 08:00", now).as_deref(),
            Some("重置：明天 08:00")
        );
    }
}

