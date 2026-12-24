use aio_workbench::SessionStatus;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::window_corner_radii;

use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CHROME, BG_HOVER, BORDER_SUBTLE, IconName, RADIUS_SM, RAIL_WIDTH, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, TITLEBAR_HEIGHT, c, icon, tip,
};
use crate::ui::{ghost_pill_trigger, kbd_hint, rail_icon_button, search_pill_trigger};

impl AioApp {
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let radii = window_corner_radii(window, cx);

        div()
            .id("aio-titlebar")
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .bg(c(BG_CHROME))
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
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_ACTIVE))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_PRIMARY))),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("All-in-One"),
                            )
                            .when_some(aio_platform::profile::profile_badge(), |d, badge| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .py(px(1.5))
                                        .rounded(px(RADIUS_SM))
                                        .bg(c(crate::theme::ACCENT_AMBER_BG))
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_micro())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(ACCENT_AMBER))
                                        .child(badge),
                                )
                            }),
                    ),
            )
            .when(!self.onboarding.visible, |d| {
                d.child(
                    // Center global command/search trigger (Ctrl+K) — recessed borderless capsule
                    search_pill_trigger("global-search-trigger")
                        .w(px(
                            (f32::from(window.viewport_size().width) - 560.).clamp(160., 360.)
                        ))
                        .min_w(px(160.0))
                        .max_w(px(360.0))
                        .flex_shrink(1.0)
                        .mx_3()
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
                                .text_size(crate::theme::text_ui())
                                .text_color(c(TEXT_MUTED))
                                .child(icon(IconName::Search, 14.0).text_color(c(TEXT_MUTED)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child("搜索会话、项目、斜杠命令、设置..."),
                                ),
                        )
                        .child(kbd_hint("Ctrl K")),
                )
            })
            .child(
                // Right wing balanced with left flex-1 wing: global Orchestrator Bot trigger + window controls
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(!self.onboarding.visible, |row| {
                        let snap = self.service.weixin_remote_snapshot();
                        let unread = self.bot_dock_unread_count();
                        let bot_busy = self.is_bot_session_running();
                        let wx_dot = match snap.state {
                            aio_workbench::RemoteConnectionState::Connected => Some(ACCENT_GREEN),
                            aio_workbench::RemoteConnectionState::SessionExpired { .. }
                            | aio_workbench::RemoteConnectionState::Error { .. }
                                if snap.bound =>
                            {
                                Some(ACCENT_AMBER)
                            }
                            _ => None,
                        };
                        let active = self.bot_dock_open;
                        let is_light = self.theme_mode == aio_workbench::UiThemeMode::Light;
                        row.child(
                            ghost_pill_trigger("titlebar-theme-toggle", false)
                                .w(px(28.0))
                                .h(px(26.0))
                                .flex_shrink_0()
                                .justify_center()
                                .tooltip(tip(if is_light {
                                    "切换深色主题 · Graphite Dark"
                                } else {
                                    "切换亮色主题 · Pure Light"
                                }))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_theme_mode(cx);
                                }))
                                .child(
                                    icon(
                                        if is_light {
                                            IconName::Moon
                                        } else {
                                            IconName::Sun
                                        },
                                        14.0,
                                    )
                                    .text_color(c(TEXT_SECONDARY)),
                                ),
                        )
                        .child(
                            ghost_pill_trigger("titlebar-bot-dock-btn", active)
                                .h(px(26.0))
                                .px_2()
                                .flex_shrink_0()
                                .when(active, |d| d.bg(c(ACCENT_BLUE_BG)))
                                .tooltip(tip("展开 / 收起 Bot 总控 (Ctrl+Shift+B)"))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_bot_dock(window, cx);
                                }))
                                .child(icon(IconName::Sparkles, 14.0).text_color(
                                    if active || bot_busy {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(if active {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .whitespace_nowrap()
                                        .child("Bot"),
                                )
                                .when_some(wx_dot, |d, col| {
                                    d.child(div().size(px(6.0)).rounded_full().bg(c(col)))
                                })
                                .when(unread > 0, |d| {
                                    d.child(
                                        div()
                                            .px_1p5()
                                            .rounded_full()
                                            .bg(c(ACCENT_BLUE))
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::text_micro())
                                            .text_color(c(crate::theme::TEXT_ON_PRIMARY))
                                            .child(unread.to_string()),
                                    )
                                }),
                        )
                        .child(div().w_px().h(px(14.0)).bg(c(BORDER_SUBTLE)))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("win-minimize-btn")
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(px(RADIUS_SM))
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
                                                icon(IconName::Minus, 14.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("win-maximize-btn")
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(px(RADIUS_SM))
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
                                                    12.0,
                                                )
                                                .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("win-close-btn")
                                            .w(px(28.0))
                                            .h(px(26.0))
                                            .rounded(px(RADIUS_SM))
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
                                                icon(IconName::X, 14.0)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            ),
                                    ),
                            ),
                    ),
            )
    }

    pub fn render_activity_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self.service.list_sessions(None);
        let active_session_count = sessions
            .iter()
            .filter(|s| {
                matches!(
                    s.status,
                    SessionStatus::Connecting
                        | SessionStatus::Running
                        | SessionStatus::WaitingPermission
                )
            })
            .count();
        let waiting_permission = sessions
            .iter()
            .any(|s| s.status == SessionStatus::WaitingPermission);

        let primary_items = [
            (
                DomainTab::Agent,
                "agent",
                IconName::MessageSquareCode,
                "智能体 · Agent 工作台",
                true,
            ),
            (
                DomainTab::Code,
                "code",
                IconName::FolderCode,
                "工作区 · Code",
                false,
            ),
            (
                DomainTab::Terminal,
                "terminal",
                IconName::SquareTerminal,
                "终端 · Terminal",
                false,
            ),
        ];
        let secondary_items = [
            (DomainTab::Ssh, "ssh", IconName::Server, "主机 · SSH", false),
            (DomainTab::Sql, "sql", IconName::Database, "数据库 · SQL", false),
            (
                DomainTab::Vault,
                "vault",
                IconName::Library,
                "知识库与凭据 (Ctrl+Shift+K)",
                false,
            ),
        ];

        let render_rail_row = |active: bool, button: gpui::Stateful<gpui::Div>| {
            div()
                .relative()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .when(active, |row| {
                    row.child(
                        div()
                            .absolute()
                            .left_0()
                            .w(px(3.0))
                            .h(px(14.0))
                            .rounded_r_full()
                            .bg(c(TEXT_PRIMARY)),
                    )
                })
                .child(button)
        };

        let render_rail_item =
            |(tab, key, ic, full_tip, show_badge): (DomainTab, &str, IconName, &'static str, bool),
             cx: &mut Context<Self>| {
                let active = self.domain == tab;
                let btn = rail_icon_button(SharedString::from(format!("rail-{key}")), active)
                    .tooltip(tip(full_tip))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_domain(tab, window, cx);
                    }))
                    .child(icon(ic, 16.0).text_color(if active {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_MUTED)
                    }))
                    .when(show_badge && active_session_count > 0, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(1.0))
                                .right(px(1.0))
                                .min_w(px(14.0))
                                .h(px(14.0))
                                .px(px(3.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(c(if waiting_permission {
                                    ACCENT_AMBER
                                } else {
                                    ACCENT_BLUE
                                }))
                                .font_family("JetBrains Mono")
                                .text_color(c(crate::theme::TEXT_ON_PRIMARY))
                                .text_size(crate::theme::fs(9.5))
                                .font_weight(gpui::FontWeight::BOLD)
                                .child(active_session_count.to_string()),
                        )
                    });
                render_rail_row(active, btn)
            };

        let settings_active = self.domain == DomainTab::Settings;

        div()
            .relative()
            .w(px(RAIL_WIDTH))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CHROME))
            .pt(px(4.0))
            .pb_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                // Subtle inset vertical hairline anchoring the 46px rail without harsh T-junctions
                div()
                    .absolute()
                    .top(px(8.0))
                    .bottom(px(8.0))
                    .right_0()
                    .w_px()
                    .bg(c(BORDER_SUBTLE)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .children(primary_items.into_iter().map(|item| render_rail_item(item, cx)))
                    .child(div().w(px(16.0)).h_px().my_1p5().bg(c(BORDER_SUBTLE)))
                    .children(
                        secondary_items
                            .into_iter()
                            .map(|item| render_rail_item(item, cx)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(render_rail_row(
                        settings_active,
                        rail_icon_button("rail-settings-btn", settings_active)
                            .tooltip(tip("设置与环境健康"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                            )
                            .child(icon(IconName::Settings, 16.0).text_color(if settings_active {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })),
                    )),
            )
    }
}
