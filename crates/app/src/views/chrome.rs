use aio_workbench::SessionStatus;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::window_corner_radii;

use super::workspace_sidebar::{SidebarFrame, SidebarLayout};
use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CHROME, BG_HOVER, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, SUBBAR_HEIGHT, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, TITLEBAR_HEIGHT, c, icon, tip,
};
use crate::ui::{
    ghost_pill_trigger, icon_action_trigger, kbd_hint, menu_divider, menu_item_row, menu_label,
    menu_panel, rail_icon_button, search_pill_trigger, sidebar_selectable_row,
};

const NAV_DOMAINS: [(DomainTab, &str, IconName, &str, &str); 6] = [
    (DomainTab::Agent, "agent", IconName::Bot, "智能体", "智能体 · Agent 工作台"),
    (DomainTab::Code, "code", IconName::FolderOpen, "工作区", "工作区 · Code"),
    (DomainTab::Terminal, "terminal", IconName::Terminal, "终端", "终端 · Terminal"),
    (DomainTab::Ssh, "ssh", IconName::Server, "主机", "主机 · SSH"),
    (DomainTab::Sql, "sql", IconName::Database, "数据库", "数据库 · SQL"),
    (DomainTab::Vault, "vault", IconName::BookOpen, "知识库", "知识库与凭据 (Ctrl+Shift+K)"),
];

fn domain_meta(domain: DomainTab) -> (IconName, &'static str) {
    match domain {
        DomainTab::Agent => (IconName::Bot, "智能体"),
        DomainTab::Code => (IconName::FolderOpen, "工作区"),
        DomainTab::Terminal => (IconName::Terminal, "终端"),
        DomainTab::Ssh => (IconName::Server, "主机"),
        DomainTab::Sql => (IconName::Database, "数据库"),
        DomainTab::Vault => (IconName::BookOpen, "知识库"),
        DomainTab::Settings => (IconName::Settings, "设置"),
    }
}

impl AioApp {
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let radii = window_corner_radii(window, cx);
        let can_toggle = !self.onboarding.visible && self.can_toggle_sidebar(cx);
        let sidebar_hidden = !self.onboarding.visible && !self.sidebars.is_open(self.domain);
        let (cur_dom_icon, cur_dom_label) = domain_meta(self.domain);
        let cur_domain = self.domain;
        let weak_app = cx.entity().downgrade();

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
                    )
                    .when(can_toggle, |d| {
                        let toggle_tip = if sidebar_hidden {
                            "展开左侧栏 (Ctrl+B)"
                        } else {
                            "收起左侧栏 (Ctrl+B)"
                        };
                        d.child(
                            icon_action_trigger("titlebar-sidebar-toggle", false)
                                .ml_2()
                                .h(px(26.0))
                                .w(px(28.0))
                                .flex_shrink_0()
                                .tooltip(tip(toggle_tip))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
                                .child(
                                    icon(IconName::PanelLeft, 16.0)
                                        .text_color(c(TEXT_SECONDARY)),
                                ),
                        )
                    })
                    .when(sidebar_hidden, |d| {
                        let weak_nav = weak_app.clone();
                        d.child(
                            div()
                                .ml_1()
                                .flex_shrink_0()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Popover::new("titlebar-domain-switcher")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("titlebar-domain-switcher-btn")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .h(px(26.0))
                                                .px_2()
                                                .rounded(px(RADIUS_MD))
                                                .tooltip("切换工作台模块")
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(
                                                            icon(cur_dom_icon, 14.0)
                                                                .text_color(c(TEXT_SECONDARY)),
                                                        )
                                                        .child(cur_dom_label)
                                                        .child(
                                                            icon(IconName::ChevronDown, 12.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let pop = cx.entity();
                                            let app_ref = weak_nav.clone();
                                            let pop_set = pop.clone();
                                            let app_set = app_ref.clone();
                                            menu_panel()
                                                .w(px(192.0))
                                                .children(NAV_DOMAINS.into_iter().map(
                                                    move |(tab, key, ic, label, _)| {
                                                        let selected = cur_domain == tab;
                                                        let pop_c = pop.clone();
                                                        let app_c = app_ref.clone();
                                                        menu_item_row(
                                                            SharedString::from(format!(
                                                                "titlebar-dom-{key}"
                                                            )),
                                                            selected,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_c.update(cx, |p, cx| {
                                                                p.dismiss(window, cx)
                                                            });
                                                            let _ = app_c.update(cx, |a, cx| {
                                                                a.select_domain(tab, window, cx);
                                                            });
                                                        })
                                                        .child(menu_label(
                                                            ic,
                                                            if selected {
                                                                TEXT_PRIMARY
                                                            } else {
                                                                TEXT_SECONDARY
                                                            },
                                                            label,
                                                        ))
                                                    },
                                                ))
                                                .child(menu_divider())
                                                .child(
                                                    menu_item_row(
                                                        "titlebar-dom-settings",
                                                        cur_domain == DomainTab::Settings,
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        pop_set.update(cx, |p, cx| {
                                                            p.dismiss(window, cx)
                                                        });
                                                        let _ = app_set.update(cx, |a, cx| {
                                                            a.open_settings(window, cx);
                                                        });
                                                    })
                                                    .child(menu_label(
                                                        IconName::Settings,
                                                        if cur_domain == DomainTab::Settings {
                                                            TEXT_PRIMARY
                                                        } else {
                                                            TEXT_SECONDARY
                                                        },
                                                        "设置",
                                                    )),
                                                )
                                        }),
                                ),
                        )
                    }),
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

    /// Codex-style upper domain navigation list rendered at the top of the Agent workspace
    /// sidebar (`工作区 / 终端 / 主机 / 数据库 / 知识库`), eliminating the separate Activity Rail.
    pub fn render_agent_domain_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .px_2p5()
            .pt_1()
            .pb_1p5()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(NAV_DOMAINS.into_iter().skip(1).map(|(tab, key, ic, label, full_tip)| {
                sidebar_selectable_row(SharedString::from(format!("sidebar-nav-{key}")), false)
                    .h(px(32.0))
                    .px_2p5()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .tooltip(tip(full_tip))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_domain(tab, window, cx);
                    }))
                    .child(icon(ic, 16.0).flex_shrink_0().text_color(c(TEXT_SECONDARY)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_ui())
                            .text_color(c(TEXT_PRIMARY))
                            .child(label),
                    )
            }))
    }

    /// Compact 1-row 6-icon domain quick-switcher mounted at the top of non-Agent sidebars
    /// (`Code`, `Ssh`, `Sql`, `Vault`, `Settings`), preserving maximum vertical height for
    /// file trees and schema explorers while keeping 1-click domain switching intact.
    pub fn render_compact_domain_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

        div()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(2.0))
                    .children(NAV_DOMAINS.into_iter().map(|(tab, key, ic, _, full_tip)| {
                        let active = self.domain == tab;
                        let show_badge = tab == DomainTab::Agent && active_session_count > 0;
                        rail_icon_button(SharedString::from(format!("rail-{key}")), active)
                            .tooltip(tip(full_tip))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.select_domain(tab, window, cx);
                            }))
                            .child(icon(ic, 16.0).text_color(if active {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            }))
                            .when(show_badge, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(1.0))
                                        .right(px(1.0))
                                        .min_w(px(13.0))
                                        .h(px(13.0))
                                        .px(px(2.5))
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
                                        .text_size(crate::theme::fs(9.0))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .child(active_session_count.to_string()),
                                )
                            })
                    })),
            )
            .child(div().mx_2p5().h_px().bg(c(BORDER_SUBTLE)))
    }

    /// Pinned bottom footer row (`⚙ 设置`) shared across the unified left sidebar.
    pub fn render_sidebar_settings_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings_active = self.domain == DomainTab::Settings;
        div()
            .flex_shrink_0()
            .px_2p5()
            .pt_1()
            .pb_2()
            .child(
                sidebar_selectable_row("rail-settings-btn", settings_active)
                    .h(px(32.0))
                    .px_2p5()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .tooltip(tip("设置与环境健康"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))
                    .child(
                        icon(IconName::Settings, 16.0)
                            .flex_shrink_0()
                            .text_color(if settings_active {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_SECONDARY)
                            }),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_ui())
                            .font_weight(if settings_active {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if settings_active {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .child("设置"),
                    ),
            )
    }

    /// Builds the unified `SidebarFrame` (top 1-row quick-switcher + bottom Settings footer)
    /// for all non-Agent domains (`Code`, `Ssh`, `Sql`, `Vault`, `Settings`).
    pub(crate) fn sidebar_frame(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> SidebarFrame {
        SidebarFrame::new(
            layout,
            self.render_compact_domain_strip(cx).into_any_element(),
            self.render_sidebar_settings_footer(cx).into_any_element(),
        )
    }
}
