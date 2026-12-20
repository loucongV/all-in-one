use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::window_corner_radii;

use crate::app_view::{AioApp, DomainTab, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE, IconName, RAIL_WIDTH,
    STATUSBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TITLEBAR_HEIGHT, c, format_tokens,
    icon, status_color, tip,
};

impl AioApp {
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let radii = window_corner_radii(window, cx);
        let report = self.current_report();
        let (kind, _) = self.current_scope();
        let settings = self.service.agent_settings();
        let enabled = settings.agents[&kind].enabled;
        let ready = enabled && report.ready();
        let status = if !enabled {
            "已停用"
        } else if ready {
            report.health.tier_name.as_deref().unwrap_or(report.state())
        } else {
            report.state()
        };
        let tier = if settings.enabled().count() > 1 {
            format!("{} · {status}", kind.name())
        } else {
            status.to_owned()
        };

        div()
            .id("aio-titlebar")
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .bg(c(BG_CHROME))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev, window, _cx| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                // Left brand lockup inside a balanced flex-1 wing so the center search bar stays dead-center
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_start()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_PRIMARY))),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("All-in-One"),
                            ),
                    ),
            )
            .child(
                // Center global command/search trigger (Ctrl+K) — dead-center in titlebar, shrinks on narrow screens
                div()
                    .id("global-search-trigger")
                    .w(px(
                        (f32::from(window.viewport_size().width) - 560.).clamp(160., 360.)
                    ))
                    .min_w(px(160.0))
                    .max_w(px(360.0))
                    .flex_shrink(1.0)
                    .mx_3()
                    .h(px(26.0))
                    .px_2p5()
                    .rounded_md()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .hover(|s| s.border_color(c(BORDER_STRONG)).bg(c(BG_HOVER)))
                    .cursor_pointer()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(icon(IconName::Search, 13.0).text_color(c(TEXT_MUTED)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child("搜索会话、项目、斜杠命令、设置..."),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_sm()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(px(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child("Ctrl K"),
                    ),
            )
            .child(
                // Right wing balanced with left flex-1 wing: account indicator + window controls
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("titlebar-tier-pill")
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_settings(window, cx)
                                    }))
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(
                                        if ready {
                                            c(ACCENT_GREEN)
                                        } else {
                                            c(ACCENT_RED)
                                        },
                                    ))
                                    .child(div().max_w(px(126.)).truncate().child(tier)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("win-minimize-btn")
                                            .w(px(28.0))
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .window_control_area(WindowControlArea::Min)
                                            .tooltip(tip("最小化"))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(|_, window, _| window.minimize_window())
                                            .child(
                                                icon(IconName::Minus, 13.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("win-maximize-btn")
                                            .w(px(28.0))
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .window_control_area(WindowControlArea::Max)
                                            .tooltip(tip(if is_maximized {
                                                "还原"
                                            } else {
                                                "最大化"
                                            }))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(|_, window, _| window.zoom_window())
                                            .child(
                                                icon(
                                                    if is_maximized {
                                                        IconName::Copy
                                                    } else {
                                                        IconName::Square
                                                    },
                                                    11.0,
                                                )
                                                .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("win-close-btn")
                                            .w(px(28.0))
                                            .h(px(24.0))
                                            .rounded_sm()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .cursor_pointer()
                                            .hover(|s| {
                                                s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED))
                                            })
                                            .text_sm()
                                            .text_color(c(TEXT_SECONDARY))
                                            .window_control_area(WindowControlArea::Close)
                                            .tooltip(tip("关闭"))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(|_, window, _| window.remove_window())
                                            .child(
                                                icon(IconName::X, 13.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    ),
                            ),
                    ),
            )
    }

    pub fn render_activity_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let session_count = self
            .service
            .list_sessions(self.selected_project_id.as_deref())
            .len();

        let top_items = [
            (
                DomainTab::Agent,
                "agent",
                IconName::Bot,
                "智能体",
                "Agent 工作台",
                true,
            ),
            (
                DomainTab::Code,
                "code",
                IconName::Code,
                "代码",
                "代码工作台",
                false,
            ),
            (
                DomainTab::Terminal,
                "terminal",
                IconName::Terminal,
                "终端",
                "终端工作区",
                false,
            ),
            (
                DomainTab::Ssh,
                "ssh",
                IconName::Server,
                "主机",
                "SSH 主机",
                false,
            ),
            (
                DomainTab::Sql,
                "sql",
                IconName::Database,
                "数据库",
                "数据库工作台",
                false,
            ),
        ];

        div()
            .w(px(RAIL_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CHROME))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .pt(px(6.0))
            .pb_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .w_full()
                    .px(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .children(top_items.into_iter().map(
                        |(tab, key, ic, short_label, full_tip, show_badge)| {
                            let active = self.domain == tab;
                            div()
                                .id(SharedString::from(format!("rail-{key}")))
                                .relative()
                                .w_full()
                                .py(px(5.0))
                                .rounded_md()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(2.0))
                                .cursor_pointer()
                                .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
                                .border_1()
                                .border_color(if active {
                                    c(BORDER_STRONG)
                                } else {
                                    c(BG_CHROME)
                                })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip(full_tip))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_domain(tab, window, cx);
                                }))
                                .child(icon(ic, 16.0).text_color(if active {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_MUTED)
                                }))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .line_height(px(12.0))
                                        .font_weight(if active {
                                            gpui::FontWeight::MEDIUM
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .text_color(if active {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_MUTED)
                                        })
                                        .child(short_label),
                                )
                                .when(show_badge && session_count > 0, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .top(px(2.0))
                                            .right(px(5.0))
                                            .min_w(px(14.0))
                                            .h(px(14.0))
                                            .px(px(3.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded_full()
                                            .bg(c(ACCENT_BLUE))
                                            .text_color(c(TEXT_PRIMARY))
                                            .text_size(px(9.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .child(session_count.to_string()),
                                    )
                                })
                        },
                    )),
            )
            .child(
                div()
                    .w_full()
                    .px(px(4.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("rail-search-btn")
                            .w_full()
                            .py(px(5.0))
                            .rounded_md()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("全局快捷检索 (Ctrl+K)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child(icon(IconName::Search, 15.0).text_color(c(TEXT_MUTED)))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .line_height(px(12.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("搜索"),
                            ),
                    )
                    .child(
                        div()
                            .id("rail-settings-btn")
                            .w_full()
                            .py(px(5.0))
                            .rounded_md()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(2.0))
                            .cursor_pointer()
                            .bg(if self.domain == DomainTab::Settings {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CHROME)
                            })
                            .border_1()
                            .border_color(if self.domain == DomainTab::Settings {
                                c(BORDER_STRONG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("环境健康、配额与设置"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                            )
                            .child(icon(IconName::Settings, 15.0).text_color(
                                if self.domain == DomainTab::Settings {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_MUTED)
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .line_height(px(12.0))
                                    .text_color(if self.domain == DomainTab::Settings {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child("设置"),
                            ),
                    ),
            )
    }

    pub fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let radii = window_corner_radii(window, cx);
        let report = self.current_report();
        let health = &report.health;
        let ready = report.ready();
        let snap = self.current_snapshot();

        let (conn_dot, conn_text, ctx_lbl) = match &snap {
            Some(s) => {
                let dot = if s.connected {
                    status_color(s.record.status)
                } else {
                    c(TEXT_MUTED)
                };
                let label = if s.connected {
                    format!("已连接 · {}", s.record.status.display_zh())
                } else {
                    format!("未连接 · {}", s.record.status.display_zh())
                };
                let ctx = if s.record.context_size > 0 {
                    let pct = ((s.record.context_used as f64 / s.record.context_size as f64)
                        * 100.0)
                        .round() as u32;
                    format!(
                        "CTX {} / {} ({}%)",
                        format_tokens(s.record.context_used),
                        format_tokens(s.record.context_size),
                        pct
                    )
                } else {
                    "CTX --".to_string()
                };
                (dot, label, ctx)
            }
            None => (
                if ready {
                    c(ACCENT_GREEN)
                } else {
                    c(ACCENT_RED)
                },
                report.state().to_owned(),
                "CTX --".to_string(),
            ),
        };

        let agent_ver = if snap.is_some() {
            health
                .version
                .as_deref()
                .map(|v| format!("{} {v}", self.current_scope().0.name()))
                .unwrap_or_else(|| self.current_scope().0.name().to_string())
        } else {
            "Agent".to_string()
        };
        let pending_perms = snap
            .as_ref()
            .map(|s| s.pending_permissions.len())
            .unwrap_or(0);

        div()
            .h(px(STATUSBAR_HEIGHT))
            .w_full()
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .bg(c(BG_CHROME))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .child(
                // Left telemetry strip
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(conn_dot))
                            .child(div().text_color(c(TEXT_SECONDARY)).child(conn_text)),
                    )
                    .child(div().text_color(c(TEXT_MUTED)).child(agent_ver))
                    .child(div().text_color(c(TEXT_MUTED)).child(ctx_lbl))
                    .when(pending_perms > 0, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .rounded_sm()
                                .bg(c(BG_CARD))
                                .text_color(c(ACCENT_AMBER))
                                .child(format!("待审批 · {pending_perms}")),
                        )
                    })
                    .when_some(self.toast_message.clone(), |d, msg| {
                        d.child(
                            div()
                                .px_2()
                                .py_0p5()
                                .rounded_sm()
                                .bg(c(BG_CARD))
                                .text_color(c(TEXT_PRIMARY))
                                .truncate()
                                .child(msg),
                        )
                    }),
            )
            .child(
                // Right inspector panel toggles (single unified location)
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when(self.domain == DomainTab::Agent, |d| {
                        d.child(self.terminal_toggle(cx))
                    })
                    .child(
                        div()
                            .id("status-pill-preview")
                            .px_2()
                            .h(px(19.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Preview
                                {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CANVAS)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("文件与图片预览"))
                            .text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Preview
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_inspector_tab(InspectorTab::Preview, cx);
                            }))
                            .child(icon(IconName::Eye, 11.0).text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Preview
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .child("预览"),
                    )
                    .child(
                        div()
                            .id("status-pill-changes")
                            .px_2()
                            .h(px(19.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BG_CARD)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("工作区变更 Diff"))
                            .text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_inspector_tab(InspectorTab::Changes, cx);
                            }))
                            .child(icon(IconName::FileDiff, 11.0).text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .child(format!("Diff · {}", self.changed_files.len())),
                    )
                    .child(
                        div()
                            .id("status-pill-telemetry")
                            .px_2()
                            .h(px(19.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Telemetry
                                {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CANVAS)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("监控与遥测面板"))
                            .text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Telemetry
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_inspector_tab(InspectorTab::Telemetry, cx);
                            }))
                            .child(icon(IconName::Activity, 11.0).text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Telemetry
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .child("遥测"),
                    ),
            )
    }
}
