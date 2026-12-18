use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px,
};

use crate::app_view::{AioApp, DomainTab, InspectorTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BORDER_STRONG, BORDER_SUBTLE, RAIL_WIDTH,
    STATUSBAR_HEIGHT, TABBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TITLEBAR_HEIGHT, c,
    format_tokens, status_color,
};

impl AioApp {
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let is_fullscreen = window.is_fullscreen();
        let health = self.service.cli_health();
        let tier = health.tier_name.unwrap_or_else(|| "Local".to_string());

        div()
            .id("aio-titlebar")
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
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
                // Left brand lockup (minimal monochrome, matching iShell Pro)
                div()
                    .flex()
                    .items_center()
                    .gap_2()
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
                            .text_xs()
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("◈"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("All-in-One"),
                    ),
            )
            .child(
                // Center global command/search trigger (Ctrl+K)
                div()
                    .id("global-search-trigger")
                    .w(px(360.0))
                    .h(px(25.0))
                    .px_2p5()
                    .rounded_md()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .hover(|s| s.border_color(c(BORDER_STRONG)).bg(c(BG_HOVER)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("⌕  搜索会话、项目、斜杠命令、设置..."),
                    )
                    .child(
                        div()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(BG_CHROME))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child("Ctrl K"),
                    ),
            )
            .child(
                // Right account indicator + crisp frameless window controls
                div()
                    .flex()
                    .items_center()
                    .gap_2()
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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.domain = DomainTab::Settings;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(if health.installed {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(ACCENT_RED)
                                    }),
                            )
                            .child(tier),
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
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| window.minimize_window())
                                    .child("─"),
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
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| window.zoom_window())
                                    .child(if is_maximized { "❐" } else { "□" }),
                            )
                            .child(
                                div()
                                    .id("win-fullscreen-btn")
                                    .w(px(28.0))
                                    .h(px(24.0))
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .bg(if is_fullscreen {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_CHROME)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .text_xs()
                                    .text_color(if is_fullscreen {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| window.toggle_fullscreen())
                                    .child("⛶"),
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
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED)))
                                    .text_sm()
                                    .text_color(c(TEXT_SECONDARY))
                                    .window_control_area(WindowControlArea::Close)
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(|_, window, _| window.remove_window())
                                    .child("×"),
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
            (DomainTab::Agent, "AG", true),
            (DomainTab::Terminal, ">_", false),
            (DomainTab::Ssh, "SH", false),
            (DomainTab::Sql, "DB", false),
        ];

        div()
            .w(px(RAIL_WIDTH))
            .h_full()
            .bg(c(BG_CHROME))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        // Sidebar explorer toggle
                        div()
                            .id("rail-sidebar-toggle")
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(if self.sidebar_open && self.domain == DomainTab::Agent {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .text_color(if self.sidebar_open {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_open = !this.sidebar_open;
                                cx.notify();
                            }))
                            .child("☰"),
                    )
                    .child(div().w(px(22.0)).h(px(1.0)).bg(c(BORDER_SUBTLE)).my_0p5())
                    .children(top_items.into_iter().map(|(tab, glyph, show_badge)| {
                        let active = self.domain == tab;
                        div()
                            .id(SharedString::from(format!("rail-{glyph}")))
                            .relative()
                            .w(px(34.0))
                            .h(px(34.0))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
                            .border_1()
                            .border_color(if active {
                                c(BORDER_STRONG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if active {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.domain = tab;
                                cx.notify();
                            }))
                            .child(glyph)
                            .when(show_badge && session_count > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom(px(1.0))
                                        .right(px(1.0))
                                        .px_1()
                                        .rounded_full()
                                        .bg(c(ACCENT_BLUE))
                                        .text_color(c(TEXT_PRIMARY))
                                        .text_size(px(9.0))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .child(session_count.to_string()),
                                )
                            })
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("rail-search-btn")
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_command_palette(window, cx);
                            }))
                            .child("⌕"),
                    )
                    .child(
                        div()
                            .id("rail-settings-btn")
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_md()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(if self.domain == DomainTab::Settings {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_sm()
                            .text_color(if self.domain == DomainTab::Settings {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.domain = DomainTab::Settings;
                                cx.notify();
                            }))
                            .child("⚙"),
                    ),
            )
    }

    pub fn render_workspace_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self
            .service
            .list_sessions(self.selected_project_id.as_deref());

        div()
            .h(px(TABBAR_HEIGHT))
            .w_full()
            .bg(c(BG_CHROME))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .child(
                // Session tabs + quick '+' button (iShell Pro style)
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(sessions.into_iter().take(8).map(|sess| {
                        let active = self.domain == DomainTab::Agent
                            && self.selected_session_id.as_deref() == Some(&sess.id);
                        let sid = sess.id.clone();
                        let sid_close = sess.id.clone();
                        let has_wt = sess.worktree_branch.is_some();
                        let title: String = sess.title.chars().take(20).collect();

                        div()
                            .id(SharedString::from(format!("tab-{}", sess.id)))
                            .h(px(26.0))
                            .px_2p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if active { c(BG_CARD) } else { c(BG_CHROME) })
                            .border_1()
                            .border_color(if active {
                                c(BORDER_SUBTLE)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.domain = DomainTab::Agent;
                                this.select_session(sid.clone(), cx);
                            }))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(status_color(sess.status)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(if active {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if active {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(title),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("tab-close-{}", sess.id)))
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.delete_session(sid_close.clone(), has_wt, cx);
                                    }))
                                    .child("×"),
                            )
                    }))
                    .child(
                        div()
                            .id("tab-add-session")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .text_sm()
                            .text_color(c(TEXT_MUTED))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.domain = DomainTab::Agent;
                                this.create_new_session(cx);
                            }))
                            .child("+"),
                    ),
            )
            .child(
                // Right quick panel toggles (iShell Pro top-right icon cluster)
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("top-toggle-telemetry")
                            .px_2()
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Telemetry
                                {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CHROME)
                                },
                            )
                            .border_1()
                            .border_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Telemetry
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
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
                            .child("监控"),
                    )
                    .child(
                        div()
                            .id("top-toggle-preview")
                            .px_2()
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Preview
                                {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CHROME)
                                },
                            )
                            .border_1()
                            .border_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Preview
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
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
                            .child("预览"),
                    )
                    .child(
                        div()
                            .id("top-toggle-changes")
                            .px_2()
                            .h(px(24.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CHROME)
                                },
                            )
                            .border_1()
                            .border_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                },
                            )
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_xs()
                            .text_color(
                                if self.inspector_open
                                    && self.inspector_tab == InspectorTab::Changes
                                {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_inspector_tab(InspectorTab::Changes, cx);
                            }))
                            .child(format!("变更 · {}", self.changed_files.len())),
                    ),
            )
    }

    pub fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let health = self.service.cli_health();
        let snap = self.current_snapshot();

        let (conn_dot, conn_text, mode_lbl, model_lbl, thought_lbl, ctx_lbl) = match &snap {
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
                let mode = s
                    .config
                    .mode
                    .clone()
                    .or_else(|| s.record.mode_id.clone())
                    .unwrap_or_else(|| "default".to_string());
                let model = s
                    .config
                    .model
                    .clone()
                    .or_else(|| s.record.model_id.clone())
                    .unwrap_or_else(|| "agy".to_string());
                let thought = s
                    .config
                    .thought_level
                    .clone()
                    .or_else(|| s.record.thought_level.clone())
                    .unwrap_or_else(|| "high".to_string());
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
                (dot, label, mode, model, thought, ctx)
            }
            None => (
                if health.installed {
                    c(ACCENT_GREEN)
                } else {
                    c(ACCENT_RED)
                },
                if health.installed {
                    "就绪".to_string()
                } else {
                    "未检测到 agy".to_string()
                },
                "--".to_string(),
                "--".to_string(),
                "--".to_string(),
                "CTX --".to_string(),
            ),
        };

        let acp_ver = health
            .version
            .as_deref()
            .map(|v| format!("ACP {v}"))
            .unwrap_or_else(|| "ACP".to_string());
        let pending_perms = snap
            .as_ref()
            .map(|s| s.pending_permissions.len())
            .unwrap_or(0);

        div()
            .h(px(STATUSBAR_HEIGHT))
            .w_full()
            .bg(c(BG_CHROME))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.0))
            .child(
                // Left telemetry strip (iShell Pro style: status | protocol | clickable mode/model/effort)
                div()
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
                    .child(div().text_color(c(TEXT_MUTED)).child(acp_ver))
                    .child(
                        div()
                            .id("status-cycle-mode")
                            .px_1p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_color(c(ACCENT_AMBER))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_config("mode", cx);
                            }))
                            .child(mode_lbl),
                    )
                    .child(
                        div()
                            .id("status-cycle-model")
                            .px_1p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_config("model", cx);
                            }))
                            .child(model_lbl),
                    )
                    .child(
                        div()
                            .id("status-cycle-thought")
                            .px_1p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cycle_config("thought_level", cx);
                            }))
                            .child(thought_lbl),
                    )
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
                    }),
            )
            .child(
                // Right blue-accent pill switches (modeled on iShell Pro's SFTP / Docker / AI pills)
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("status-pill-changes")
                            .px_2()
                            .h(px(19.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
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
                            .child("遥测"),
                    )
                    .child(
                        div()
                            .id("status-pill-worktree")
                            .px_2()
                            .h(px(19.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(if self.use_worktree_for_new {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CANVAS)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .text_color(if self.use_worktree_for_new {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.use_worktree_for_new = !this.use_worktree_for_new;
                                cx.notify();
                            }))
                            .child(if self.use_worktree_for_new {
                                "Worktree: 开"
                            } else {
                                "Worktree: 关"
                            }),
                    ),
            )
    }

    pub fn render_roadmap_placeholder(&self, title: &str, desc: &str) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(desc.to_string()),
                    ),
            )
    }
}
