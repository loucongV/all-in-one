use aio_agent::{AgentKind, ConfigKey, SelectOption};
use gpui::{
    Anchor, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{Disableable as _, Sizable as _};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_ACTIVE, BG_CARD, BG_HOVER, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
};
use crate::ui::{menu_divider, menu_hint, menu_item_row, menu_label, menu_panel, menu_section_header};

pub(super) struct ConfigPopoverSpec {
    pub popover_id: &'static str,
    pub trigger_id: &'static str,
    pub option_id_prefix: &'static str,
    pub anchor: Anchor,
    pub tooltip: &'static str,
    pub header: &'static str,
    pub config_key: ConfigKey,
    pub current_value: String,
    pub trigger_label: String,
    pub trigger_color: u32,
    pub trigger_max_width: Option<f32>,
    pub show_chevron: bool,
    pub panel_width: f32,
    pub scrollable_id: Option<&'static str>,
    pub empty_placeholder: Option<&'static str>,
    pub danger_value: Option<&'static str>,
    pub fallback_value_as_desc: bool,
    pub options: Vec<SelectOption>,
}

/// Shared upward option-picker Popover used by Mode, Model, and ThoughtLevel controls.
pub(super) fn render_config_option_popover(
    spec: ConfigPopoverSpec,
    weak_app: WeakEntity<AioApp>,
) -> impl IntoElement {
    let ConfigPopoverSpec {
        popover_id,
        trigger_id,
        option_id_prefix,
        anchor,
        tooltip,
        header,
        config_key,
        current_value,
        trigger_label,
        trigger_color,
        trigger_max_width,
        show_chevron,
        panel_width,
        scrollable_id,
        empty_placeholder,
        danger_value,
        fallback_value_as_desc,
        options,
    } = spec;

    Popover::new(popover_id)
        .anchor(anchor)
        .appearance(false)
        .trigger(
            Button::new(trigger_id)
                .ghost()
                .xsmall()
                .compact()
                .tooltip(tooltip)
                .child(
                    div()
                        .when_some(trigger_max_width, |d, mw| d.max_w(px(mw)))
                        .px_1p5()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(c(trigger_color))
                        .child(div().truncate().child(trigger_label))
                        .when(show_chevron, |d| {
                            d.child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED)))
                        }),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let app = weak_app.clone();
            let cur = current_value.clone();
            let mut panel = menu_panel().w(px(panel_width));
            if scrollable_id.is_some() {
                panel = panel.max_h(px(320.0));
            }
            let content = panel
                .child(menu_section_header(header, None))
                .when_some(
                    empty_placeholder.filter(|_| options.is_empty()),
                    |d, empty_msg| {
                        d.child(
                            div()
                                .px_2p5()
                                .py_2()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child(empty_msg),
                        )
                    },
                )
                .children(options.iter().map(move |opt| {
                    let selected = opt.value == cur;
                    let is_danger = danger_value.is_some_and(|dv| opt.value == dv);
                    let val = opt.value.clone();
                    let title = opt.name.clone();
                    let desc = opt
                        .description
                        .clone()
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            (fallback_value_as_desc && opt.value != opt.name)
                                .then(|| opt.value.clone())
                        });
                    let pop_c = pop.clone();
                    let app_c = app.clone();
                    div()
                        .id(SharedString::from(format!("{option_id_prefix}-{val}")))
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(move |_, window, cx| {
                            let v = val.clone();
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| a.set_config(config_key, v, cx));
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(if is_danger {
                                            ACCENT_AMBER
                                        } else {
                                            TEXT_PRIMARY
                                        }))
                                        .truncate()
                                        .child(title),
                                )
                                .when_some(desc, |d, sub| {
                                    d.child(
                                        div()
                                            .text_size(crate::theme::fs(10.0))
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(sub),
                                    )
                                }),
                        )
                        .when(selected, |d| {
                            d.child(icon(IconName::Check, 13.0).text_color(c(TEXT_PRIMARY)))
                        })
                }));

            if let Some(scroll_id) = scrollable_id {
                content.id(scroll_id).overflow_y_scroll().into_any_element()
            } else {
                content.into_any_element()
            }
        })
}

pub(super) fn render_plus_actions_popover(weak_plus: WeakEntity<AioApp>) -> impl IntoElement {
    const AT_TRIGGERS: &[(&str, IconName, u32, &str, &str)] = &[
        (
            "plus-at-session",
            IconName::MessagesSquare,
            0xA78BFA,
            "引用历史会话",
            "@会话",
        ),
        ("plus-at-host", IconName::Server, ACCENT_GREEN, "引用 SSH 主机", "@主机"),
        ("plus-at-db", IconName::Database, ACCENT_BLUE, "引用数据库", "@数据库"),
        ("plus-at-secret", IconName::Lock, ACCENT_AMBER, "引用片段 / 凭据", "@凭据"),
        ("plus-at-file", IconName::AtSign, TEXT_SECONDARY, "引用项目文件", "@"),
    ];

    Popover::new("composer-plus-popover")
        .anchor(Anchor::BottomLeft)
        .appearance(false)
        .trigger(
            Button::new("composer-plus-trigger")
                .ghost()
                .xsmall()
                .compact()
                .tooltip("添加图片、引用主机/数据库/文件/凭据或命令")
                .child(icon(IconName::Plus, 14.0).text_color(c(TEXT_SECONDARY))),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let app = weak_plus.clone();
            let pop_img = pop.clone();
            let app_img = app.clone();
            let pop_paste = pop.clone();
            let app_paste = app.clone();
            let pop_vault = pop.clone();
            let app_vault = app.clone();
            let pop_slash = pop.clone();
            let app_slash = app.clone();

            menu_panel()
                .min_w(px(276.0))
                .child(
                    menu_item_row("plus-attach-img", false)
                        .on_click(move |_, window, cx| {
                            pop_img.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_img.update(cx, |a, cx| a.open_attach_image_modal(cx));
                        })
                        .child(menu_label(IconName::Image, TEXT_SECONDARY, "添加图片附件")),
                )
                .child(
                    menu_item_row("plus-paste-img", false)
                        .on_click(move |_, window, cx| {
                            pop_paste.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_paste.update(cx, |a, cx| {
                                if !a.paste_clipboard_image(cx) {
                                    a.show_toast("剪贴板中未检测到图片", cx);
                                }
                            });
                        })
                        .child(menu_label(
                            IconName::ClipboardPaste,
                            TEXT_SECONDARY,
                            "粘贴剪贴板图片",
                        ))
                        .child(menu_hint("Ctrl+V")),
                )
                .child(menu_divider())
                .children(AT_TRIGGERS.iter().map(|&(id, ic, col, label, trigger)| {
                    let pop_c = pop.clone();
                    let app_c = app.clone();
                    menu_item_row(id, false)
                        .on_click(move |_, window, cx| {
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| a.insert_at_trigger(trigger, window, cx));
                        })
                        .child(menu_label(ic, col, label))
                        .child(menu_hint(trigger))
                }))
                .child(
                    menu_item_row("plus-vault-ref", false)
                        .on_click(move |_, window, cx| {
                            pop_vault.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_vault.update(cx, |a, cx| a.open_vault_picker(window, cx));
                        })
                        .child(menu_label(
                            IconName::KeyRound,
                            TEXT_SECONDARY,
                            "常用片段与凭据",
                        ))
                        .child(menu_hint("Ctrl+Shift+K")),
                )
                .child(menu_divider())
                .child(
                    menu_item_row("plus-slash-cmd", false)
                        .on_click(move |_, window, cx| {
                            pop_slash.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_slash.update(cx, |a, cx| {
                                a.composer.update(cx, |st, cx| {
                                    if st.value().trim().is_empty() {
                                        st.set_value("/", window, cx);
                                    }
                                    st.focus(window, cx);
                                });
                                cx.notify();
                            });
                        })
                        .child(menu_label(IconName::Terminal, TEXT_SECONDARY, "斜杠命令"))
                        .child(menu_hint("/")),
                )
        })
}

pub(super) fn render_agent_switcher_popover(
    cur_agent: AgentKind,
    agent_choices: Vec<(AgentKind, bool)>,
    is_running: bool,
    weak_agent: WeakEntity<AioApp>,
) -> impl IntoElement {
    Popover::new("composer-agent-popover")
        .anchor(Anchor::BottomLeft)
        .appearance(false)
        .trigger(
            Button::new("composer-agent-trigger")
                .ghost()
                .xsmall()
                .compact()
                .disabled(is_running)
                .tooltip(if is_running {
                    "当前轮次执行中，完成后可原地切换 Agent"
                } else {
                    "原地切换执行 Agent（同 Worktree 自动继承上下文）"
                })
                .child(
                    div()
                        .px_1p5()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(crate::theme::agent_icon(cur_agent, 12.5))
                        .child(div().text_xs().text_color(c(TEXT_PRIMARY)).child(cur_agent.name()))
                        .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let app = weak_agent.clone();
            let choices = agent_choices.clone();
            menu_panel()
                .w(px(284.0))
                .child(
                    div()
                        .px_2p5()
                        .pt_1()
                        .pb_0p5()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child("原地切换执行 Agent"),
                        )
                        .child(
                            div()
                                .text_size(crate::theme::fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child("共享同一 Worktree，下条消息自动增量继承上下文"),
                        ),
                )
                .children(choices.into_iter().map(move |(kind, enabled)| {
                    let selected = kind == cur_agent;
                    let pop_c = pop.clone();
                    let app_c = app.clone();
                    div()
                        .id(SharedString::from(format!("composer-agent-opt-{}", kind.id())))
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .cursor_pointer()
                        .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .on_click(move |_, window, cx| {
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| {
                                if enabled {
                                    a.switch_active_session_agent(kind, window, cx);
                                } else {
                                    a.open_settings(window, cx);
                                }
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(crate::theme::agent_icon(kind, 14.0))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(if enabled { TEXT_PRIMARY } else { TEXT_MUTED }))
                                        .child(kind.name()),
                                ),
                        )
                        .child(if selected {
                            icon(IconName::Check, 13.0)
                                .text_color(c(ACCENT_BLUE))
                                .into_any_element()
                        } else if !enabled {
                            div()
                                .text_size(crate::theme::fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child("未启用")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(crate::theme::fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child("切换")
                                .into_any_element()
                        })
                }))
        })
}
