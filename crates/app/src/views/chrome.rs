use gpui::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::window_corner_radii;

use crate::app_view::{AioApp, DomainTab};
use crate::theme::{
    ACCENT_AMBER, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CONTROL_HOVER,
    BG_HOVER, BG_INPUT, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, TITLEBAR_HEIGHT, c, icon, is_light_theme, tip,
};
use crate::ui::{control_inset_shadow, icon_action_trigger, kbd_hint, tactile_shadow};

impl AioApp {
    /// Unified desktop top bar (Aether ADE VibrancyShell architecture):
    /// - Left: Brand wordmark + sidebar toggle + domain switcher (`对话 | 工作区 | 终端 | 主机 | 数据 | 知识库`)
    /// - Middle: Contextual Code workspace slot (Project + Branch + Git actions)
    /// - Right: `命令面板 Ctrl K` trigger, `Bot` dock pill, Theme & Settings capsule, and window controls
    pub fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();
        let is_macos = cfg!(target_os = "macos");
        let macos_traffic_light_pad = is_macos && !window.is_fullscreen();
        let radii = window_corner_radii(window, cx);
        let light = is_light_theme();

        div()
            .id("aio-titlebar")
            .h(px(TITLEBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_4()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev, window, _cx| {
                if ev.click_count >= 2 {
                    window.zoom_window();
                } else {
                    window.start_window_move();
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_shrink_0()
                    .when(macos_traffic_light_pad, |d| d.pl(px(68.0)))
                    .child(self.render_titlebar_brand(light, cx))
                    .when(!self.onboarding.visible, |left| {
                        left.child(self.render_titlebar_sidebar_toggle(is_macos, cx))
                            .child(self.render_titlebar_domain_nav(is_macos, light, cx))
                    }),
            )
            // Contextual middle slot (Code domain: Project + Branch + Pull/Push/Log);
            // surrounding empty space stays draggable via parent WindowControlArea::Drag.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_start()
                    .overflow_hidden()
                    .when(
                        !self.onboarding.visible && self.domain == DomainTab::Code,
                        |slot| {
                            slot.child(
                                self.code
                                    .read(cx)
                                    .render_titlebar_context(self.code.clone()),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .flex_shrink_0()
                    .when(!self.onboarding.visible, |row| {
                        row.child(self.render_titlebar_actions(is_macos, light, cx))
                            .when(!is_macos, |row| {
                                row.child(div().w_px().h(px(14.0)).bg(c(BORDER_SUBTLE)))
                            })
                    })
                    .when(!is_macos, |row| {
                        row.child(render_window_controls(is_maximized))
                    }),
            )
    }

    fn render_titlebar_brand(&self, light: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let load_open = self.machine_popover.is_open();
        div()
            .id("brand-machine-load-trigger")
            .h(px(30.0))
            .px_1p5()
            .ml(px(-6.0))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(if load_open {
                c(BORDER_STRONG)
            } else {
                gpui::transparent_black()
            })
            .when(load_open, |d| {
                d.bg(c(if light { BG_CARD } else { BG_ACTIVE }))
                    .shadow(if light {
                        tactile_shadow()
                    } else {
                        control_inset_shadow()
                    })
            })
            .when(!load_open, |d| d.hover(|s| s.bg(c(BG_HOVER))))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .tooltip(tip("本机负载与资源监控"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_machine_load_popover(cx);
            }))
            .child(
                div()
                    .size(px(22.0))
                    .rounded(px(RADIUS_SM + 1.0))
                    .bg(c(if light { BG_CARD } else { BG_ACTIVE }))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(control_inset_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(IconName::Sparkles, 12.0).text_color(c(TEXT_PRIMARY))),
            )
            .child(
                div()
                    .text_size(crate::theme::text_ui())
                    .font_weight(FontWeight::SEMIBOLD)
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
                        .border_1()
                        .border_color(c(crate::theme::ACCENT_AMBER_BORDER))
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_micro())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT_AMBER))
                        .child(badge),
                )
            })
    }

    fn render_titlebar_sidebar_toggle(
        &self,
        is_macos: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let sidebar_supported = self.domain != DomainTab::Terminal;
        let sidebar_can_toggle = self.can_toggle_sidebar(cx);
        let sidebar_open = self.sidebars.is_open(self.domain);
        let sidebar_tip = if !sidebar_supported {
            "当前页面无左侧边栏"
        } else if self.domain == DomainTab::Code {
            if sidebar_open {
                "收起左侧面板 (Alt+1)"
            } else {
                "展开左侧面板 (Alt+1)"
            }
        } else if is_macos {
            if sidebar_open {
                "收起侧栏 (⌘B)"
            } else {
                "展开侧栏 (⌘B)"
            }
        } else if sidebar_open {
            "收起侧栏 (Ctrl+B)"
        } else {
            "展开侧栏 (Ctrl+B)"
        };

        div()
            .flex()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(if sidebar_supported {
                icon_action_trigger("titlebar-sidebar-toggle", sidebar_open)
                    .tooltip(tip(sidebar_tip))
                    .when(!sidebar_can_toggle, |d| d.opacity(0.45).cursor_default())
                    .when(sidebar_can_toggle, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_sidebar(cx);
                        }))
                    })
                    .child(icon(IconName::PanelLeft, 15.0))
            } else {
                div()
                    .id("titlebar-sidebar-toggle-disabled")
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(RADIUS_MD))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.32)
                    .text_color(c(TEXT_MUTED))
                    .tooltip(tip(sidebar_tip))
                    .child(icon(IconName::PanelLeft, 15.0))
            })
            .child(div().w_px().h(px(14.0)).bg(c(BORDER_SUBTLE)))
    }

    fn render_titlebar_domain_nav(
        &self,
        is_macos: bool,
        light: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (active_session_count, waiting_permission) = self.service.session_activity_summary();
        let nav_items: [(DomainTab, &str, &str, &'static str, bool); 6] = [
            (DomainTab::Agent, "agent", "对话", "智能体 · Agent 工作台", true),
            (DomainTab::Code, "code", "工作区", "工作区 · Code & Diff", false),
            (DomainTab::Terminal, "terminal", "终端", "终端 · Terminal", false),
            (DomainTab::Ssh, "ssh", "主机", "主机 · SSH 运维", false),
            (DomainTab::Sql, "sql", "数据", "数据库 · SQL & Redis", false),
            (
                DomainTab::Vault,
                "vault",
                "知识库",
                if is_macos {
                    "知识库与凭据 (⌘⇧K)"
                } else {
                    "知识库与凭据 (Ctrl+Shift+K)"
                },
                false,
            ),
        ];

        div()
            .id("titlebar-nav-capsule")
            .flex()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(nav_items.into_iter().map(
                |(tab, key, label, full_tip, show_status)| {
                    let active = self.domain == tab;
                    div()
                        .id(SharedString::from(format!("nav-tab-{key}")))
                        .h(px(28.0))
                        .px_2p5()
                        .rounded(px(RADIUS_MD))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(crate::theme::text_caption())
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(c(if active {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        }))
                        .when(active && light, |d| {
                            d.bg(c(BG_CARD))
                                .border_color(c(BORDER_SUBTLE))
                                .shadow(tactile_shadow())
                        })
                        .when(active && !light, |d| {
                            d.bg(c(BG_ACTIVE))
                                .border_color(c(BORDER_STRONG))
                                .shadow(control_inset_shadow())
                        })
                        .when(!active, |d| {
                            d.hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                        })
                        .tooltip(tip(full_tip))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_domain(tab, window, cx);
                        }))
                        .child(label)
                        .when(show_status && active_session_count > 0, |d| {
                            d.child(
                                div()
                                    .size(px(6.0))
                                    .rounded_full()
                                    .bg(c(if waiting_permission {
                                        ACCENT_AMBER
                                    } else {
                                        ACCENT_GREEN
                                    })),
                            )
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(if waiting_permission {
                                        ACCENT_AMBER
                                    } else {
                                        TEXT_MUTED
                                    }))
                                    .child(active_session_count.to_string()),
                            )
                        })
                },
            ))
    }

    fn render_titlebar_actions(
        &self,
        is_macos: bool,
        light: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let unread = self.bot_dock_unread_count();
        let bot_busy = self.is_bot_session_running();
        let wx_dot = match self.service.weixin_remote_indicator() {
            aio_workbench::WeixinRemoteIndicator::Connected => Some(ACCENT_GREEN),
            aio_workbench::WeixinRemoteIndicator::Attention => Some(ACCENT_AMBER),
            aio_workbench::WeixinRemoteIndicator::None => None,
        };
        let bot_active = self.bot_dock_open;
        let settings_active = self.domain == DomainTab::Settings;
        let kbd_label = if is_macos { "⌘K" } else { "Ctrl K" };

        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("titlebar-command-palette-btn")
                    .h(px(30.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(control_inset_shadow())
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(c(BG_CONTROL_HOVER))
                            .border_color(c(BORDER_STRONG))
                            .text_color(c(TEXT_PRIMARY))
                    })
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_SECONDARY))
                    .tooltip(tip(if is_macos {
                        "打开命令面板 (⌘K)"
                    } else {
                        "打开命令面板 (Ctrl+K)"
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_command_palette(window, cx);
                    }))
                    .child("命令面板")
                    .child(kbd_hint(kbd_label)),
            )
            .child(
                div()
                    .id("titlebar-bot-dock-btn")
                    .h(px(30.0))
                    .px_2p5()
                    .rounded(px(RADIUS_MD))
                    .bg(if bot_active { c(BG_ACTIVE) } else { c(BG_INPUT) })
                    .border_1()
                    .border_color(if bot_active {
                        c(BORDER_STRONG)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .shadow(control_inset_shadow())
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if bot_active {
                            c(BG_ACTIVE)
                        } else {
                            c(BG_CONTROL_HOVER)
                        })
                        .border_color(c(BORDER_STRONG))
                        .text_color(c(TEXT_PRIMARY))
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(if bot_active {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    }))
                    .tooltip(tip(if is_macos {
                        "展开 / 收起 Bot 总控 (⌘⇧B)"
                    } else {
                        "展开 / 收起 Bot 总控 (Ctrl+Shift+B)"
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_bot_dock(window, cx);
                    }))
                    .child(
                        icon(IconName::Sparkles, 13.0).text_color(if bot_active || bot_busy {
                            c(TEXT_PRIMARY)
                        } else {
                            c(TEXT_SECONDARY)
                        }),
                    )
                    .child("Bot")
                    .when_some(wx_dot, |d, col| {
                        d.child(div().size(px(6.0)).rounded_full().bg(c(col)))
                    })
                    .when(unread > 0, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .rounded_full()
                                .bg(c(ACCENT_AMBER))
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_micro())
                                .text_color(c(crate::theme::CTA_FG))
                                .child(unread.to_string()),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(30.0))
                    .p(px(2.0))
                    .rounded(px(RADIUS_MD))
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(control_inset_shadow())
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("titlebar-theme-toggle")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(RADIUS_SM))
                            .cursor_pointer()
                            .text_color(c(TEXT_SECONDARY))
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip(if light {
                                "切换深色主题 · Vibrancy Obsidian"
                            } else {
                                "切换亮色主题 · Neutral Alabaster"
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_theme_mode(cx);
                            }))
                            .child(icon(
                                if light {
                                    IconName::Moon
                                } else {
                                    IconName::Sun
                                },
                                13.5,
                            )),
                    )
                    .child(div().w_px().h(px(12.0)).bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("titlebar-settings-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(RADIUS_SM))
                            .cursor_pointer()
                            .text_color(c(if settings_active {
                                TEXT_PRIMARY
                            } else {
                                TEXT_SECONDARY
                            }))
                            .when(settings_active, |d| d.bg(c(BG_ACTIVE)))
                            .when(!settings_active, |d| {
                                d.hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("设置与环境健康"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window, cx);
                            }))
                            .child(icon(IconName::Settings, 13.5)),
                    ),
            )
    }
}

fn render_window_controls(is_maximized: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap_0p5()
        .flex_shrink_0()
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
                .text_color(c(TEXT_SECONDARY))
                .window_control_area(WindowControlArea::Min)
                .tooltip(tip("最小化"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(|_, window, _| window.minimize_window())
                .child(icon(IconName::Minus, 14.0)),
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
                .text_color(c(TEXT_SECONDARY))
                .window_control_area(WindowControlArea::Max)
                .tooltip(tip(if is_maximized { "还原" } else { "最大化" }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(|_, window, _| window.zoom_window())
                .child(icon(
                    if is_maximized {
                        IconName::Copy
                    } else {
                        IconName::Square
                    },
                    12.0,
                )),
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
                .hover(|s| s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED)))
                .text_color(c(TEXT_SECONDARY))
                .window_control_area(WindowControlArea::Close)
                .tooltip(tip("关闭"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_click(|_, window, _| window.remove_window())
                .child(icon(IconName::X, 14.0)),
        )
}
