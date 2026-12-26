use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use aio_agent::AgentKind;
use aio_workbench::{QuotaState, SessionRecord};
use chrono::{DateTime, Datelike as _, Duration, Local, NaiveDate};
use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels,
    SharedString, StatefulInteractiveElement, Styled, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, rgba, size,
};

use super::{modal_footer, modal_shell};
use crate::app_view::AioApp;
use crate::charts::{RingGaugeConfig, linear_bar, ring_gauge};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_HOVER, BG_PANEL,
    BORDER_SUBTLE, IconName, ModalSize, RADIUS_LG, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, action_button, agent_icon, c, format_pct, format_pct_int, format_tokens, icon,
    is_light_theme, lh_title, text_caption, text_micro, text_title, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, icon_action_trigger, icon_badge_box, subtle_chip, surface_card,
};
use crate::views::agent_stage::TimelineSlot;
use crate::views::agent_stage::composer::format_quota_time;

const HEATMAP_WEEKS: usize = 51;
const HEATMAP_CELL_PX: f32 = 11.0;
const HEATMAP_GAP_PX: f32 = 3.0;

/// Memoizes the per-agent 51-week token activity aggregation while the Usage modal stays open
/// so tooltip hovers and 50 FPS agent streaming never re-clone/re-parse every session on paint.
#[derive(Default)]
pub struct UsageActivityCache {
    entry: RefCell<Option<(AgentKind, NaiveDate, Rc<TokenActivitySummary>)>>,
}

impl UsageActivityCache {
    pub fn invalidate(&self) {
        *self.entry.borrow_mut() = None;
    }

    fn get_or_compute(
        &self,
        kind: AgentKind,
        today: NaiveDate,
        compute: impl FnOnce() -> TokenActivitySummary,
    ) -> Rc<TokenActivitySummary> {
        if let Some((cached_kind, cached_day, summary)) = self.entry.borrow().as_ref()
            && *cached_kind == kind
            && *cached_day == today
        {
            return Rc::clone(summary);
        }
        let summary = Rc::new(compute());
        *self.entry.borrow_mut() = Some((kind, today, Rc::clone(&summary)));
        summary
    }
}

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
        let (active_kind, project_id) = self.scope_for(slot);
        let now_local = Local::now();
        let today = now_local.date_naive();

        // Collect real session activity strictly for the currently active Agent (memoized per open modal).
        let activity = self.usage_activity_cache.get_or_compute(active_kind, today, || {
            let all_sessions = self.service.list_sessions(None);
            aggregate_token_activity(&all_sessions, active_kind, today)
        });

        let active_report = self
            .service
            .agent_report(active_kind, project_id.as_deref());
        let active_quota = self
            .service
            .quota_state_for_scope(active_kind, project_id.as_deref());
        let poll_mins = (active_quota.poll_interval_secs / 60).max(1);
        let is_probing = active_quota.probing;
        let fetched_at = active_quota.snapshot.as_ref().map(|s| s.fetched_at.as_str());

        let footer_dot_col = if is_probing {
            ACCENT_BLUE
        } else if fetched_at.is_some() {
            ACCENT_GREEN
        } else if active_quota.error.is_some() {
            ACCENT_RED
        } else {
            TEXT_MUTED
        };
        let fetched_hint = if let Some(ts) = fetched_at {
            if is_probing {
                format!("更新于 {} · 正在刷新…", format_quota_time(ts))
            } else {
                format!(
                    "更新于 {} · 每 {poll_mins} 分钟自动轮询",
                    format_quota_time(ts)
                )
            }
        } else if is_probing {
            "正在获取最新配额…".to_string()
        } else if let Some(err) = active_quota.error.as_deref() {
            format!("配额获取失败：{err}")
        } else {
            format!("暂无可用配额 · 每 {poll_mins} 分钟自动轮询")
        };

        let sess_title = snap.as_ref().map(|s| s.record.title.clone());

        modal_shell(820.0)
            .max_w(px(860.0))
            .max_h(px(680.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                // Unified Vibrancy modal header
                div()
                    .h(px(52.0))
                    .px_5()
                    .rounded_t(px(RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(icon_badge_box(28.0, IconName::Gauge, 14.0, ACCENT_BLUE))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("用量与配额"),
                            )
                            .when_some(sess_title, |row, title| {
                                row.child(
                                    subtle_chip()
                                        .max_w(px(220.0))
                                        .h(px(22.0))
                                        .px_2()
                                        .text_size(text_micro())
                                        .child(div().min_w_0().truncate().child(title)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2p5()
                            .child(
                                subtle_chip()
                                    .max_w(px(300.0))
                                    .h(px(24.0))
                                    .px_2p5()
                                    .gap_1p5()
                                    .text_size(text_micro())
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size(px(5.5))
                                            .rounded_full()
                                            .bg(c(footer_dot_col)),
                                    )
                                    .child(div().min_w_0().truncate().child(fetched_hint)),
                            )
                            .child(
                                icon_action_trigger("modal-close-usage", false)
                                    .tooltip(tip("关闭 (Esc)"))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_modal(cx)))
                                    .child(icon(IconName::X, 14.0)),
                            ),
                    ),
            )
            .child(
                // Scrollable overview body: Agent Quota Card + Current Session Context + 51-Week Activity Heatmap
                div()
                    .id("usage-overview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_3p5()
                    .child(
                        // Row 1: Active Agent Quota & 7-Day Activity card
                        render_agent_overview_card(
                            active_kind,
                            active_report.health.tier_name.as_deref(),
                            &active_quota,
                            &activity,
                            now_local,
                        ),
                    )
                    .when_some(snap.as_ref(), |col, s| {
                        col.child(render_current_session_strip(s))
                    })
                    .child(render_activity_heatmap_card(&activity, today)),
            )
    }

    pub(super) fn render_mcp_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let report = self.current_report();
        let servers = report.servers;
        let count = servers.len();

        modal_shell(ModalSize::Md.width_px())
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
                                .child(icon_badge_box(36.0, IconName::Plug, 16.0, TEXT_MUTED))
                                .child(
                                    div()
                                        .text_size(text_caption())
                                        .line_height(crate::theme::lh_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(if report.probing {
                                            "正在探测…"
                                        } else {
                                            "暂无可用 MCP 服务器"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("可前往设置中的 Agent 详情查看探测状态"),
                                ),
                        )
                    })
                    .children(servers.into_iter().map(|srv| {
                        surface_card()
                            .rounded(px(RADIUS_MD))
                            .px_3p5()
                            .py_2p5()
                            .flex_row()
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
                                                    .text_size(text_caption())
                                                    .line_height(crate::theme::lh_caption())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(srv.name),
                                            )
                                            .child(
                                                badge(srv.transport, BadgeTone::Neutral)
                                                    .h(px(18.0))
                                                    .px_1p5(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(srv.target),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(srv.source),
                            )
                    })),
            )
            .child(
                modal_footer()
                    .justify_between()
                    .child(
                        div()
                            .text_size(text_caption())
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

#[derive(Debug, Default, Clone)]
struct TokenActivitySummary {
    total_sessions: usize,
    total_today: u64,
    total_7d: u64,
    /// Daily totals for `[today - 6, ..., today]` (oldest -> newest).
    daily_7d: [u64; 7],
    total_all: u64,
    heatmap_total: u64,
    active_days: usize,
    /// `HEATMAP_WEEKS * 7` cells starting from the Monday of `HEATMAP_WEEKS - 1` weeks ago.
    heatmap_start: NaiveDate,
    heatmap_days: Vec<u64>,
}

fn session_total_tokens(rec: &SessionRecord) -> u64 {
    rec.total_input_tokens
        .saturating_add(rec.total_output_tokens)
        .saturating_add(rec.total_thought_tokens)
}

fn aggregate_token_activity(
    sessions: &[SessionRecord],
    agent_kind: AgentKind,
    today: NaiveDate,
) -> TokenActivitySummary {
    let days_since_monday = today.weekday().num_days_from_monday() as i64;
    let this_monday = today - Duration::days(days_since_monday);
    let heatmap_start = this_monday - Duration::weeks((HEATMAP_WEEKS - 1) as i64);
    let total_cells = HEATMAP_WEEKS * 7;

    let mut summary = TokenActivitySummary {
        heatmap_start,
        heatmap_days: vec![0; total_cells],
        ..TokenActivitySummary::default()
    };
    let mut day_totals: HashMap<NaiveDate, u64> = HashMap::new();

    for rec in sessions.iter().filter(|r| r.agent_kind == agent_kind) {
        summary.total_sessions += 1;
        let tokens = session_total_tokens(rec);
        summary.total_all = summary.total_all.saturating_add(tokens);

        let local_date = DateTime::parse_from_rfc3339(&rec.updated_at)
            .or_else(|_| DateTime::parse_from_rfc3339(&rec.created_at))
            .ok()
            .map(|dt| dt.with_timezone(&Local).date_naive());

        if let Some(day) = local_date {
            if tokens > 0 {
                *day_totals.entry(day).or_insert(0) += tokens;
            }
            let age_days = (today - day).num_days();
            if age_days == 0 {
                summary.total_today = summary.total_today.saturating_add(tokens);
            }
            if (0..7).contains(&age_days) {
                let idx = (6 - age_days) as usize;
                summary.daily_7d[idx] = summary.daily_7d[idx].saturating_add(tokens);
                summary.total_7d = summary.total_7d.saturating_add(tokens);
            }
            let offset = (day - heatmap_start).num_days();
            if offset >= 0 && (offset as usize) < total_cells {
                summary.heatmap_days[offset as usize] =
                    summary.heatmap_days[offset as usize].saturating_add(tokens);
                summary.heatmap_total = summary.heatmap_total.saturating_add(tokens);
            }
        }
    }

    summary.active_days = day_totals.len();
    summary
}

/// Concise Chinese token formatter aligned with Concertino (`22 万`, `1073 万`, `2.93 亿`).
fn format_tokens_cn(count: u64) -> String {
    if count >= 100_000_000 {
        format!("{:.2} 亿", count as f64 / 100_000_000.0)
    } else if count >= 100_000 {
        format!("{} 万", (count as f64 / 10_000.0).round() as u64)
    } else if count >= 10_000 {
        format!("{:.1} 万", count as f64 / 10_000.0)
    } else if count >= 1_000 {
        format!("{:.1}K", count as f64 / 1_000.0)
    } else {
        count.to_string()
    }
}

/// Concise Concertino-style reset label (`16:58 重置` / `12月25日 重置`).
fn format_reset_time_short(raw: &str, now: DateTime<Local>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok(parsed) = DateTime::parse_from_rfc3339(trimmed) else {
        return Some(trimmed.to_owned());
    };
    let local_dt = parsed.with_timezone(&Local);
    if (local_dt - now).num_seconds() <= 0 {
        return Some("即将重置".to_owned());
    }
    if local_dt.date_naive() == now.date_naive() {
        Some(format!("{} 重置", local_dt.format("%H:%M")))
    } else {
        Some(format!("{}月{}日 重置", local_dt.month(), local_dt.day()))
    }
}

/// Single Source of Truth for quota window ordering and concise ring labels.
fn quota_window_meta(raw: &str) -> (u8, String) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("5h")
        || lower.contains("5-hour")
        || lower.contains("5 hour")
        || trimmed.contains("5 小时")
        || trimmed.contains("5小时")
    {
        (0, "5 小时".to_owned())
    } else if lower.contains("day")
        || lower == "1d"
        || lower.contains("daily")
        || trimmed == "1 天"
        || trimmed == "每日"
    {
        (1, "每日".to_owned())
    } else if lower.contains("week")
        || lower == "7d"
        || lower.contains("7-day")
        || trimmed.contains("7 天")
        || trimmed.contains("7天")
        || trimmed.contains("每周")
    {
        (2, "每周".to_owned())
    } else if lower.contains("month") || lower == "30d" || trimmed.contains("30 天") {
        (3, "每月".to_owned())
    } else {
        (4, trimmed.to_owned())
    }
}

fn short_group_title(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("gemini") {
        "Gemini".to_owned()
    } else if lower.contains("claude") && lower.contains("gpt") {
        "Claude/GPT".to_owned()
    } else if lower.contains("claude") {
        "Claude".to_owned()
    } else if lower.contains("gpt") {
        "GPT".to_owned()
    } else if lower.contains("codex") {
        "Codex".to_owned()
    } else {
        raw.trim().to_owned()
    }
}

struct QuotaRingData {
    label: String,
    reset_short: Option<String>,
    remaining_fraction: f64,
    tooltip: String,
}

struct QuotaRingGroup {
    title: Option<String>,
    rings: Vec<QuotaRingData>,
}

fn select_agent_quota_groups(q_state: &QuotaState, now: DateTime<Local>) -> Vec<QuotaRingGroup> {
    let Some(snap) = q_state.snapshot.as_ref() else {
        return Vec::new();
    };
    let show_group_titles = snap.groups.len() > 1;
    let max_per_group = if show_group_titles { 2 } else { 3 };

    snap.groups
        .iter()
        .take(3)
        .filter_map(|g| {
            let mut sorted: Vec<_> = g
                .buckets
                .iter()
                .map(|b| (quota_window_meta(&b.window), b))
                .collect();
            sorted.sort_by_key(|((ord, _), _)| *ord);
            let rings: Vec<QuotaRingData> = sorted
                .into_iter()
                .take(max_per_group)
                .map(|((_, label), b)| {
                    let reset_short = b
                        .reset_time
                        .as_deref()
                        .and_then(|r| format_reset_time_short(r, now));
                    let reset_full = b
                        .reset_time
                        .as_deref()
                        .and_then(|r| format_reset_time_human(r, now));
                    let tooltip = match reset_full {
                        Some(rf) => format!(
                            "{} · 剩余 {} · {rf}",
                            g.name,
                            format_pct_int(b.remaining_fraction)
                        ),
                        None => format!(
                            "{} · 剩余 {}",
                            g.name,
                            format_pct_int(b.remaining_fraction)
                        ),
                    };
                    QuotaRingData {
                        label,
                        reset_short,
                        remaining_fraction: b.remaining_fraction,
                        tooltip,
                    }
                })
                .collect();
            (!rings.is_empty()).then(|| QuotaRingGroup {
                title: show_group_titles.then(|| short_group_title(&g.name)),
                rings,
            })
        })
        .collect()
}

/// Concertino-style smooth vector circular ring gauge with rounded stroke caps.
fn render_quota_ring_gauge(
    diameter: f32,
    fraction: Option<f64>,
    base_accent: u32,
) -> gpui::Div {
    let clamped = fraction.map(|f| f.clamp(0.0, 1.0) as f32);
    let accent = match clamped {
        Some(v) if v < 0.15 => ACCENT_RED,
        Some(v) if v < 0.35 => ACCENT_AMBER,
        _ => base_accent,
    };
    let center_text = clamped
        .map(|v| format_pct_int(f64::from(v)))
        .unwrap_or_else(|| "--".to_owned());

    ring_gauge(
        RingGaugeConfig {
            diameter,
            stroke_width: 5.0,
            segments: 64,
            round_caps: true,
            fraction: clamped,
            active_color: c(accent),
            track_color: c(if is_light_theme() { BG_HOVER } else { BG_ACTIVE }),
            center_text_size: text_caption().into(),
            center_mono: false,
            center_color: c(if clamped.is_some() {
                TEXT_PRIMARY
            } else {
                TEXT_MUTED
            }),
        },
        center_text,
    )
}

fn render_agent_overview_card(
    agent_kind: AgentKind,
    tier_name: Option<&str>,
    q_state: &QuotaState,
    stats: &TokenActivitySummary,
    now: DateTime<Local>,
) -> impl IntoElement + use<> {
    let base_accent = match agent_kind {
        AgentKind::Codex => ACCENT_BLUE,
        AgentKind::Agy => ACCENT_GREEN,
    };
    let ring_groups = select_agent_quota_groups(q_state, now);
    let ring_diameter = if ring_groups.len() > 1 { 56.0 } else { 64.0 };
    let max_7d = stats.daily_7d.iter().copied().max().unwrap_or(0);
    let empty_bar_bg = c(if is_light_theme() { BG_HOVER } else { BG_ACTIVE });
    let kind_slug = agent_kind.name();

    surface_card()
        .w_full()
        .p_4()
        .gap_3p5()
        .child(
            // Card Header: [Agent icon + Name + optional Tier] | Session count
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(agent_icon(agent_kind, 16.0))
                        .child(
                            div()
                                .text_size(text_ui())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child(agent_kind.name()),
                        )
                        .when_some(tier_name, |row, tier| {
                            row.child(
                                badge(
                                    tier.to_owned(),
                                    match agent_kind {
                                        AgentKind::Codex => BadgeTone::Blue,
                                        AgentKind::Agy => BadgeTone::Green,
                                    },
                                )
                                .h(px(19.0))
                                .px_1p5(),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(format!("{} 个会话", stats.total_sessions)),
                ),
        )
        .child(
            // Card Body: Circular Quota Rings (left) + Divider + 7-Day Token Mini Bar Chart (right)
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_6()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_start()
                        .gap_5()
                        .when(ring_groups.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_1()
                                    .child(render_quota_ring_gauge(
                                        ring_diameter,
                                        None,
                                        base_accent,
                                    ))
                                    .child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(if q_state.probing {
                                                "探测中…"
                                            } else {
                                                "暂无配额"
                                            }),
                                    ),
                            )
                        })
                        .children(ring_groups.into_iter().enumerate().map(|(gi, group)| {
                            div()
                                .flex()
                                .items_center()
                                .gap_5()
                                .when(gi > 0, |row| {
                                    row.child(
                                        div()
                                            .w_px()
                                            .h(px(64.0))
                                            .bg(c(BORDER_SUBTLE)),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_start()
                                        .gap_2()
                                        .when_some(group.title, |col, title| {
                                            col.child(
                                                div()
                                                    .text_size(text_caption())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(title),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex()
                                                .items_start()
                                                .gap_5()
                                                .children(group.rings.into_iter().enumerate().map(
                                                    |(ix, ring)| {
                                                        let ring_tip =
                                                            SharedString::from(ring.tooltip);
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "usage-ring-{kind_slug}-{gi}-{ix}"
                                                            )))
                                                            .flex()
                                                            .flex_col()
                                                            .items_center()
                                                            .gap_1()
                                                            .tooltip(move |window, cx| {
                                                                gpui_component::tooltip::Tooltip::new(
                                                                    ring_tip.clone(),
                                                                )
                                                                .build(window, cx)
                                                            })
                                                            .child(render_quota_ring_gauge(
                                                                ring_diameter,
                                                                Some(ring.remaining_fraction),
                                                                base_accent,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_size(text_micro())
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(ring.label),
                                                            )
                                                            .when_some(
                                                                ring.reset_short,
                                                                |col, reset| {
                                                                    col.child(
                                                                        div()
                                                                            .text_size(
                                                                                text_caption(),
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_MUTED,
                                                                            ))
                                                                            .whitespace_nowrap()
                                                                            .child(reset),
                                                                    )
                                                                },
                                                            )
                                                    },
                                                )),
                                        ),
                                )
                        })),
                )
                .child(div().w_px().h(px(74.0)).flex_shrink_0().bg(c(BORDER_SUBTLE)))
                .child(
                    // Right side: Today headline + 7-day rounded bars + 7-day total
                    div()
                        .w(px(236.0))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .child(
                            div()
                                .flex()
                                .items_baseline()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(text_title())
                                        .line_height(lh_title())
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(format_tokens_cn(stats.total_today)),
                                )
                                .child(
                                    div()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child("今天"),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(32.0))
                                .flex()
                                .items_end()
                                .gap(px(5.0))
                                .children(stats.daily_7d.into_iter().enumerate().map(|(di, val)| {
                                    let bar_h = if max_7d > 0 && val > 0 {
                                        (val as f32 / max_7d as f32 * 28.0).max(5.0)
                                    } else {
                                        4.0
                                    };
                                    let is_today = di == 6;
                                    let fill_col = if val == 0 {
                                        empty_bar_bg
                                    } else if is_today {
                                        c(base_accent)
                                    } else {
                                        c(base_accent).opacity(0.62)
                                    };
                                    div()
                                        .flex_1()
                                        .h(px(bar_h))
                                        .rounded(px(3.0))
                                        .bg(fill_col)
                                })),
                        )
                        .child(
                            div()
                                .text_size(text_caption())
                                .text_color(c(TEXT_MUTED))
                                .whitespace_nowrap()
                                .child(format!(
                                    "最近 7 天 {}",
                                    format_tokens_cn(stats.total_7d)
                                )),
                        ),
                ),
        )
}

/// Compact horizontal strip preserving current session's live context window & token breakdown.
fn render_current_session_strip(snap: &aio_workbench::SessionViewSnapshot) -> impl IntoElement {
    let ctx_used = snap.record.context_used;
    let ctx_size = snap.record.context_size;
    let ctx_ratio = if ctx_size > 0 {
        (ctx_used as f64 / ctx_size as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar_color = if ctx_ratio > 0.85 {
        ACCENT_RED
    } else if ctx_ratio > 0.65 {
        ACCENT_AMBER
    } else {
        ACCENT_BLUE
    };
    let track_bg = if is_light_theme() { BG_HOVER } else { BG_ACTIVE };

    surface_card()
        .px_4()
        .py_2p5()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_4()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .text_size(text_caption())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(c(TEXT_SECONDARY))
                        .whitespace_nowrap()
                        .child("当前会话上下文"),
                )
                .child(div().w(px(72.0)).child(linear_bar(
                    ctx_ratio as f32,
                    5.0,
                    c(track_bg),
                    c(bar_color),
                )))
                .child(
                    div()
                        .text_size(text_caption())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(if ctx_ratio > 0.65 {
                            bar_color
                        } else {
                            TEXT_PRIMARY
                        }))
                        .whitespace_nowrap()
                        .child(format_pct(ctx_ratio)),
                )
                .when(ctx_size > 0, |row| {
                    row.child(
                        div()
                            .text_size(text_micro())
                            .text_color(c(TEXT_MUTED))
                            .whitespace_nowrap()
                            .child(format!(
                                "{} / {}",
                                format_tokens(ctx_used),
                                format_tokens(ctx_size)
                            )),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_2p5()
                .text_size(text_micro())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_color(c(TEXT_MUTED)).child("输入/输出"))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(format!(
                                    "{} / {}",
                                    format_tokens(snap.record.total_input_tokens),
                                    format_tokens(snap.record.total_output_tokens)
                                )),
                        ),
                )
                .child(div().w_px().h(px(10.0)).bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(div().text_color(c(TEXT_MUTED)).child("缓存"))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(format_tokens(snap.record.total_cached_tokens)),
                        ),
                )
                .when_some(snap.generation_speed.tokens_per_sec, |row, tps| {
                    row.child(div().w_px().h(px(10.0)).bg(c(BORDER_SUBTLE)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(icon(IconName::Zap, 11.0).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(crate::theme::format_tok_per_sec(tps)),
                                ),
                        )
                }),
        )
}

fn heatmap_level_colors() -> [gpui::Hsla; 5] {
    if is_light_theme() {
        [
            rgba(0xE2E8F0FF).into(),
            rgba(0xC7D2FEFF).into(),
            rgba(0xA5B4FCFF).into(),
            rgba(0x818CF8FF).into(),
            rgba(0x6366F1FF).into(),
        ]
    } else {
        [
            c(BG_ACTIVE),
            rgba(0x6366F142).into(),
            rgba(0x6366F17A).into(),
            rgba(0x6366F1B8).into(),
            rgba(0x818CF8FF).into(),
        ]
    }
}

fn render_activity_heatmap_card(
    activity: &TokenActivitySummary,
    today: NaiveDate,
) -> impl IntoElement {
    let palette = heatmap_level_colors();
    let max_day = activity.heatmap_days.iter().copied().max().unwrap_or(0);
    let levels: Vec<u8> = activity
        .heatmap_days
        .iter()
        .map(|&v| {
            if v == 0 || max_day == 0 {
                0
            } else {
                let ratio = v as f64 / max_day as f64;
                if ratio > 0.72 {
                    4
                } else if ratio > 0.42 {
                    3
                } else if ratio > 0.18 {
                    2
                } else {
                    1
                }
            }
        })
        .collect();

    let pitch = HEATMAP_CELL_PX + HEATMAP_GAP_PX;
    let grid_w = HEATMAP_WEEKS as f32 * HEATMAP_CELL_PX + (HEATMAP_WEEKS - 1) as f32 * HEATMAP_GAP_PX;
    let grid_h = 7.0 * HEATMAP_CELL_PX + 6.0 * HEATMAP_GAP_PX;

    // Collect month transition labels positioned at the column where each month begins.
    let mut month_labels: Vec<(f32, String)> = Vec::new();
    let mut last_month = 0u32;
    for w in 0..HEATMAP_WEEKS {
        let week_day = activity.heatmap_start + Duration::weeks(w as i64);
        let m = week_day.month();
        if m != last_month {
            let x = w as f32 * pitch;
            if month_labels
                .last()
                .is_none_or(|(prev_x, _)| x - *prev_x >= 34.0)
            {
                month_labels.push((x, format!("{m}月")));
            }
            last_month = m;
        }
    }

    let levels_for_paint = levels;
    let today_offset = (today - activity.heatmap_start).num_days();
    let heatmap_canvas = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let origin_x = f32::from(bounds.origin.x);
            let origin_y = f32::from(bounds.origin.y);
            for w in 0..HEATMAP_WEEKS {
                for r in 0..7usize {
                    let idx = w * 7 + r;
                    if (idx as i64) > today_offset {
                        continue;
                    }
                    let lvl = levels_for_paint.get(idx).copied().unwrap_or(0) as usize;
                    let x = origin_x + w as f32 * pitch;
                    let y = origin_y + r as f32 * pitch;
                    window.paint_quad(
                        fill(
                            Bounds::new(
                                point(px(x), px(y)),
                                size(px(HEATMAP_CELL_PX), px(HEATMAP_CELL_PX)),
                            ),
                            palette[lvl],
                        )
                        .corner_radii(px(2.5)),
                    );
                }
            }
        },
    )
    .w(px(grid_w))
    .h(px(grid_h));

    let kpi = |label: &'static str, value: String| {
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(label),
            )
            .child(
                div()
                    .text_size(text_ui())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(value),
            )
    };

    surface_card()
        .p_4()
        .gap_3()
        .child(
            // Top KPI strip
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_6()
                        .child(kpi(
                            "今天",
                            format!("{} token", format_tokens_cn(activity.total_today)),
                        ))
                        .child(kpi(
                            "最近 7 天",
                            format!("{} token", format_tokens_cn(activity.total_7d)),
                        ))
                        .child(kpi(
                            "累计总量",
                            format!("{} token", format_tokens_cn(activity.total_all)),
                        )),
                )
                .child(
                    subtle_chip()
                        .h(px(24.0))
                        .px_2p5()
                        .text_size(text_micro())
                        .child(format!(
                            "{} 个会话 · {} 天活跃",
                            activity.total_sessions, activity.active_days
                        )),
                ),
        )
        .child(
            // Sub-header: activity summary + 5-step intensity legend
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child("合计活动"),
                        )
                        .child(
                            div()
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child(format!(
                                    "近 {HEATMAP_WEEKS} 周共 {} token",
                                    format_tokens_cn(activity.heatmap_total)
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("少")
                        .children(palette.into_iter().map(|col| {
                            div()
                                .size(px(9.0))
                                .rounded(px(2.0))
                                .bg(col)
                        }))
                        .child("多"),
                ),
        )
        .child(
            // 51-week rounded-square contribution heatmap + month axis
            div()
                .w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap_1p5()
                .child(heatmap_canvas)
                .child(
                    div()
                        .relative()
                        .w(px(grid_w))
                        .h(px(14.0))
                        .children(month_labels.into_iter().map(|(x, lbl)| {
                            div()
                                .absolute()
                                .left(px(x))
                                .top_0()
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .whitespace_nowrap()
                                .child(lbl)
                        })),
                ),
        )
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
    fn quota_windows_sort_short_before_long() {
        let (o5, l5) = quota_window_meta("5h");
        let (od, ld) = quota_window_meta("1 天");
        let (ow, lw) = quota_window_meta("weekly");
        let (om, lm) = quota_window_meta("30 天");
        assert!(o5 < od && od < ow && ow < om);
        assert_eq!(l5, "5 小时");
        assert_eq!(ld, "每日");
        assert_eq!(lw, "每周");
        assert_eq!(lm, "每月");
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

    #[test]
    fn chinese_token_formatter_and_short_reset_time_match_overview_spec() {
        assert_eq!(format_tokens_cn(0), "0");
        assert_eq!(format_tokens_cn(850), "850");
        assert_eq!(format_tokens_cn(4_200), "4.2K");
        assert_eq!(format_tokens_cn(35_000), "3.5 万");
        assert_eq!(format_tokens_cn(220_000), "22 万");
        assert_eq!(format_tokens_cn(293_000_000), "2.93 亿");

        let now = Local.with_ymd_and_hms(2026, 12, 24, 9, 20, 0).unwrap();
        let same_day = Local.with_ymd_and_hms(2026, 12, 24, 16, 58, 0).unwrap();
        let next_day = Local.with_ymd_and_hms(2026, 12, 25, 16, 58, 0).unwrap();
        assert_eq!(
            format_reset_time_short(&same_day.to_rfc3339(), now).as_deref(),
            Some("16:58 重置")
        );
        assert_eq!(
            format_reset_time_short(&next_day.to_rfc3339(), now).as_deref(),
            Some("12月25日 重置")
        );
    }

    #[test]
    fn token_activity_aggregates_per_agent_7d_and_heatmap_buckets() {
        let now = Local.with_ymd_and_hms(2026, 12, 24, 12, 0, 0).unwrap();
        let today = now.date_naive();
        let mk = |id: &str, kind: AgentKind, days_ago: i64, in_t: u64, out_t: u64| SessionRecord {
            id: id.into(),
            project_id: "p1".into(),
            agent_kind: kind,
            native_session_id: None,
            title: id.into(),
            cwd: "/tmp".into(),
            worktree_branch: None,
            status: aio_workbench::SessionStatus::Idle,
            model_id: None,
            thought_level: None,
            mode_id: None,
            context_used: 0,
            context_size: 0,
            total_input_tokens: in_t,
            total_output_tokens: out_t,
            total_thought_tokens: 0,
            total_cached_tokens: 0,
            last_error: None,
            pinned: false,
            archived: false,
            title_locked: false,
            created_at: (now - Duration::days(days_ago)).to_rfc3339(),
            updated_at: (now - Duration::days(days_ago)).to_rfc3339(),
        };
        let sessions = vec![
            mk("s1", AgentKind::Codex, 0, 120_000, 100_000),
            mk("s2", AgentKind::Codex, 3, 50_000, 10_000),
            mk("s3", AgentKind::Agy, 0, 100_000, 60_000),
            mk("s4", AgentKind::Agy, 14, 40_000, 10_000),
        ];
        let codex = aggregate_token_activity(&sessions, AgentKind::Codex, today);
        assert_eq!(codex.total_sessions, 2);
        assert_eq!(codex.total_today, 220_000);
        assert_eq!(codex.total_7d, 280_000);
        assert_eq!(codex.daily_7d[6], 220_000);
        assert_eq!(codex.daily_7d[3], 60_000);
        assert_eq!(codex.total_all, 280_000);
        assert_eq!(codex.active_days, 2);

        let agy = aggregate_token_activity(&sessions, AgentKind::Agy, today);
        assert_eq!(agy.total_sessions, 2);
        assert_eq!(agy.total_today, 160_000);
        assert_eq!(agy.total_7d, 160_000);
        assert_eq!(agy.total_all, 210_000);
        assert_eq!(agy.active_days, 2);
    }
}

