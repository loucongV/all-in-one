use std::rc::Rc;

use aio_agent::{AgentKind, ConfigKey, SelectOption};
use gpui::{
    Anchor, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::{Disableable as _, Sizable as _};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_PURPLE, BG_ACTIVE, BG_CANVAS, BG_CARD,
    BG_HOVER, BORDER_STRONG, CTA_BG, CTA_FG, IconName, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon,
};
use crate::ui::{
    card_shadow, menu_divider, menu_hint, menu_item_row, menu_label, menu_panel,
    menu_section_header,
};
use crate::views::agent_stage::TimelineSlot;

/// Unified elevated composer card container shared by Agent sessions, Wiki AI,
/// Code Split Agent, and the global Orchestrator Bot panel (`PromptComposer` surface).
pub(crate) fn composer_card_shell() -> Div {
    div()
        .w_full()
        .min_w_0()
        .rounded(px(crate::theme::RADIUS_LG))
        .bg(c(BG_CARD))
        .border_1()
        .border_color(c(BORDER_STRONG))
        .shadow(card_shadow())
        .px_3p5()
        .pt_3()
        .pb_2p5()
        .flex()
        .flex_col()
        .gap_2()
}

pub(crate) struct OptionPickerSpec {
    pub popover_id: SharedString,
    pub trigger_id: SharedString,
    pub option_id_prefix: SharedString,
    pub anchor: Anchor,
    pub tooltip: &'static str,
    pub header: &'static str,
    pub current_value: String,
    pub trigger_label: String,
    pub trigger_color: u32,
    pub trigger_max_width: Option<f32>,
    pub show_chevron: bool,
    pub compact: bool,
    pub panel_width: f32,
    pub scrollable_id: Option<SharedString>,
    pub empty_placeholder: Option<&'static str>,
    pub danger_value: Option<&'static str>,
    pub fallback_value_as_desc: bool,
    pub options: Vec<SelectOption>,
}

/// Shared upward option-picker Popover used by Mode, Model, and ThoughtLevel controls across
/// both standard Agent sessions and the global Bot panel.
pub(crate) fn render_role_switcher_popover(
    slot: TimelineSlot,
    active_role: Option<&aio_workbench::RoleDefinition>,
    roles: Vec<aio_workbench::RoleDefinition>,
    compact: bool,
    weak_app: WeakEntity<AioApp>,
) -> impl IntoElement {
    let prefix = slot.id_prefix();
    let active_id = active_role.map(|r| r.meta.id.clone());
    let trigger_label = active_role
        .map(|r| r.meta.name.clone())
        .unwrap_or_else(|| "角色".to_owned());
    let trigger_dot = active_role.map(|r| crate::views::settings::roles::role_color_token(r.meta.color));

    Popover::new(SharedString::from(format!("{prefix}-composer-role-popover")))
        .anchor(Anchor::BottomLeft)
        .appearance(false)
        .trigger(
            Button::new(SharedString::from(format!("{prefix}-composer-role-trigger")))
                .ghost()
                .xsmall()
                .compact()
                .h(px(if compact { 26.0 } else { 28.0 }))
                .rounded(px(crate::theme::RADIUS_MD))
                .tooltip("切换会话角色（自动联动智能体 / 模型 / 权限模式）")
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .max_w(px(if compact { 88.0 } else { 128.0 }))
                        .when(compact, |d| d.px_0p5())
                        .when(!compact, |d| d.px_1p5())
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(if compact {
                            crate::theme::text_caption()
                        } else {
                            crate::theme::text_ui()
                        })
                        .text_color(c(if active_role.is_some() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_SECONDARY
                        }))
                        .when_some(trigger_dot, |d, col| {
                            d.child(
                                div()
                                    .size(px(6.5))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(c(col)),
                            )
                        })
                        .when(trigger_dot.is_none(), |d| {
                            d.child(
                                icon(IconName::Sparkles, 12.0)
                                    .flex_shrink_0()
                                    .text_color(c(TEXT_MUTED)),
                            )
                        })
                        .child(div().min_w_0().truncate().child(trigger_label))
                        .child(
                            icon(IconName::ChevronDown, 12.0)
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        ),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let pop_none = pop.clone();
            let app_none = weak_app.clone();
            let pop_manage = pop.clone();
            let app_manage = weak_app.clone();
            let is_none = active_id.is_none();

            let mut list = div()
                .id(SharedString::from(format!("{prefix}-role-popover-scroll")))
                .max_h(px(300.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .id(SharedString::from(format!("{prefix}-role-opt-none")))
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .when(is_none, |d| d.bg(c(BG_ACTIVE)))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(move |_, window, cx| {
                            pop_none.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = app_none.update(cx, |app, cx| {
                                app.set_session_role_for_current(None, window, cx);
                            });
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(1.0))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child("无角色（通用）"),
                                )
                                .child(
                                    div()
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child("不注入 SOUL/MEMORY，按普通会话对话"),
                                ),
                        )
                        .when(is_none, |d| {
                            d.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                        }),
                );

            for role in &roles {
                let rid = role.meta.id.clone();
                let selected = active_id.as_deref() == Some(rid.as_str());
                let dot = crate::views::settings::roles::role_color_token(role.meta.color);
                let pop_c = pop.clone();
                let app_c = weak_app.clone();
                let mut hints: Vec<String> = vec![role.meta.kind.label_zh().to_owned()];
                if let Some(a) = role.meta.agent {
                    hints.push(a.name().to_owned());
                }
                if let Some(m) = role.meta.mode.as_deref() {
                    hints.push(crate::views::settings::roles::role_mode_label(m).to_owned());
                }
                let subtitle = if role.meta.description.trim().is_empty() {
                    hints.join(" · ")
                } else {
                    format!("{} · {}", hints.join(" · "), role.meta.description)
                };
                list = list.child(
                    div()
                        .id(SharedString::from(format!("{prefix}-role-opt-{rid}")))
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(c(BG_ACTIVE)))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(move |_, window, cx| {
                            pop_c.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = app_c.update(cx, |app, cx| {
                                app.set_session_role_for_current(Some(rid.clone()), window, cx);
                            });
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_start()
                                .gap_2()
                                .child(
                                    div()
                                        .mt(px(5.0))
                                        .size(px(7.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(c(dot)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(role.meta.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(subtitle),
                                        ),
                                ),
                        )
                        .when(selected, |d| {
                            d.child(icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)))
                        }),
                );
            }

            menu_panel()
                .w(px(296.0))
                .child(menu_section_header("会话角色（自动联动配置）", None))
                .child(list)
                .child(menu_divider())
                .child(
                    menu_item_row(SharedString::from(format!("{prefix}-role-manage-btn")), false)
                        .on_click(move |_, window, cx| {
                            pop_manage.update(cx, |p, cx| p.dismiss(window, cx));
                            let _ = app_manage.update(cx, |app, cx| {
                                app.open_roles_settings(cx);
                            });
                        })
                        .child(menu_label(
                            IconName::Settings,
                            TEXT_SECONDARY,
                            "管理角色与记忆…",
                        )),
                )
        })
}

/// Shared upward option-picker Popover used by Mode, Model, and ThoughtLevel controls across
/// both standard Agent sessions and the global Bot panel.
pub(crate) fn render_option_picker_popover(
    spec: OptionPickerSpec,
    weak_app: WeakEntity<AioApp>,
    on_select: impl Fn(&mut AioApp, String, &mut Context<AioApp>) + 'static,
) -> impl IntoElement {
    let OptionPickerSpec {
        popover_id,
        trigger_id,
        option_id_prefix,
        anchor,
        tooltip,
        header,
        current_value,
        trigger_label,
        trigger_color,
        trigger_max_width,
        show_chevron,
        compact,
        panel_width,
        scrollable_id,
        empty_placeholder,
        danger_value,
        fallback_value_as_desc,
        options,
    } = spec;
    let on_select = Rc::new(on_select);

    Popover::new(popover_id)
        .anchor(anchor)
        .appearance(false)
        .trigger(
            Button::new(trigger_id)
                .ghost()
                .xsmall()
                .compact()
                .h(px(if compact { 26.0 } else { 28.0 }))
                .rounded(px(crate::theme::RADIUS_MD))
                .tooltip(tooltip)
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .when_some(trigger_max_width, |d, mw| d.max_w(px(mw)))
                        .when(compact, |d| d.px_0p5())
                        .when(!compact, |d| d.px_1p5())
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(if compact {
                            crate::theme::text_caption()
                        } else {
                            crate::theme::text_ui()
                        })
                        .text_color(c(trigger_color))
                        .child(div().min_w_0().truncate().child(trigger_label))
                        .when(show_chevron, |d| {
                            d.child(
                                icon(IconName::ChevronDown, 12.0)
                                    .flex_shrink_0()
                                    .text_color(c(TEXT_MUTED)),
                            )
                        }),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let app = weak_app.clone();
            let cur = current_value.clone();
            let on_select = Rc::clone(&on_select);
            let opt_prefix = option_id_prefix.clone();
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
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                    let on_select_c = Rc::clone(&on_select);
                    div()
                        .id(SharedString::from(format!("{opt_prefix}-{val}")))
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(c(BG_ACTIVE)))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .on_click(move |_, window, cx| {
                            let v = val.clone();
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| (on_select_c)(a, v, cx));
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
                                        .text_size(crate::theme::text_ui())
                                        .font_weight(if selected {
                                            gpui::FontWeight::SEMIBOLD
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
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
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(sub),
                                    )
                                }),
                        )
                        .when(selected, |d| {
                            d.child(icon(IconName::Check, 14.0).text_color(c(TEXT_PRIMARY)))
                        })
                }));

            if let Some(scroll_id) = scrollable_id.clone() {
                content.id(scroll_id).overflow_y_scroll().into_any_element()
            } else {
                content.into_any_element()
            }
        })
}

/// Shared upward option-picker Popover bound to the target slot's `set_config_for`.
pub(super) fn render_config_option_popover(
    slot: TimelineSlot,
    config_key: ConfigKey,
    spec: OptionPickerSpec,
    weak_app: WeakEntity<AioApp>,
) -> impl IntoElement {
    render_option_picker_popover(spec, weak_app, move |app, value, cx| {
        app.set_config_for(slot, config_key, value, cx)
    })
}

pub(super) fn render_plus_actions_popover(
    slot: TimelineSlot,
    compact: bool,
    weak_plus: WeakEntity<AioApp>,
) -> impl IntoElement {
    const AT_TRIGGERS: &[(&str, IconName, u32, &str, &str)] = &[
        (
            "plus-at-session",
            IconName::MessagesSquare,
            ACCENT_PURPLE,
            "引用历史会话",
            "@会话",
        ),
        ("plus-at-host", IconName::Server, ACCENT_GREEN, "引用 SSH 主机", "@主机"),
        ("plus-at-db", IconName::Database, ACCENT_BLUE, "引用数据库", "@数据库"),
        ("plus-at-secret", IconName::Lock, ACCENT_AMBER, "引用片段 / 凭据", "@凭据"),
        ("plus-at-file", IconName::AtSign, TEXT_SECONDARY, "引用空间文件", "@"),
    ];
    let prefix = slot.id_prefix();

    Popover::new(SharedString::from(format!("{prefix}-composer-plus-popover")))
        .anchor(Anchor::BottomLeft)
        .appearance(false)
        .trigger(
            Button::new(SharedString::from(format!("{prefix}-composer-plus-trigger")))
                .ghost()
                .xsmall()
                .compact()
                .w(px(if compact { 26.0 } else { 28.0 }))
                .h(px(if compact { 26.0 } else { 28.0 }))
                .rounded(px(crate::theme::RADIUS_MD))
                .tooltip("添加图片、引用主机/数据库/文件/凭据或命令")
                .child(
                    icon(IconName::Plus, if compact { 14.0 } else { 16.0 })
                        .text_color(c(TEXT_SECONDARY)),
                ),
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
                    menu_item_row(SharedString::from(format!("{prefix}-plus-attach-img")), false)
                        .on_click(move |_, window, cx| {
                            pop_img.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_img.update(cx, |a, cx| a.open_attach_image_modal_for(slot, cx));
                        })
                        .child(menu_label(IconName::Image, TEXT_SECONDARY, "添加图片附件")),
                )
                .child(
                    menu_item_row(SharedString::from(format!("{prefix}-plus-paste-img")), false)
                        .on_click(move |_, window, cx| {
                            pop_paste.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_paste.update(cx, |a, cx| {
                                if !a.paste_clipboard_image_for(slot, cx) {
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
                    menu_item_row(SharedString::from(format!("{prefix}-{id}")), false)
                        .on_click(move |_, window, cx| {
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| {
                                a.insert_at_trigger_for(slot, trigger, window, cx)
                            });
                        })
                        .child(menu_label(ic, col, label))
                        .child(menu_hint(trigger))
                }))
                .child(
                    menu_item_row(SharedString::from(format!("{prefix}-plus-vault-ref")), false)
                        .on_click(move |_, window, cx| {
                            pop_vault.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_vault.update(cx, |a, cx| {
                                a.open_vault_picker_for(slot, window, cx)
                            });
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
                    menu_item_row(SharedString::from(format!("{prefix}-plus-slash-cmd")), false)
                        .on_click(move |_, window, cx| {
                            pop_slash.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_slash.update(cx, |a, cx| {
                                a.composer_input_for(slot).clone().update(cx, |st, cx| {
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

pub(crate) struct AgentSwitcherSpec {
    pub popover_id: SharedString,
    pub trigger_id: SharedString,
    pub option_id_prefix: SharedString,
    pub cur_agent: AgentKind,
    pub agent_choices: Vec<(AgentKind, bool)>,
    pub disabled: bool,
    pub compact: bool,
    pub tooltip: &'static str,
    pub header_title: &'static str,
    pub header_subtitle: &'static str,
}

/// Shared CLI (`Agy` / `Codex`) switcher Popover used by both Agent sessions and the global Bot.
pub(crate) fn render_agent_switcher_menu(
    spec: AgentSwitcherSpec,
    weak_agent: WeakEntity<AioApp>,
    on_select: impl Fn(&mut AioApp, AgentKind, &mut Window, &mut Context<AioApp>) + 'static,
) -> impl IntoElement {
    let AgentSwitcherSpec {
        popover_id,
        trigger_id,
        option_id_prefix,
        cur_agent,
        agent_choices,
        disabled,
        compact,
        tooltip,
        header_title,
        header_subtitle,
    } = spec;
    let on_select = Rc::new(on_select);

    Popover::new(popover_id)
        .anchor(Anchor::BottomLeft)
        .appearance(false)
        .trigger(
            Button::new(trigger_id)
                .ghost()
                .xsmall()
                .compact()
                .h(px(if compact { 26.0 } else { 28.0 }))
                .rounded(px(crate::theme::RADIUS_MD))
                .disabled(disabled)
                .tooltip(tooltip)
                .child(
                    div()
                        .when(compact, |d| d.px_0p5().gap_1())
                        .when(!compact, |d| d.px_1p5().gap_1p5())
                        .flex()
                        .items_center()
                        .child(crate::theme::agent_icon(
                            cur_agent,
                            if compact { 12.0 } else { 14.0 },
                        ))
                        .child(
                            div()
                                .text_size(if compact {
                                    crate::theme::text_caption()
                                } else {
                                    crate::theme::text_ui()
                                })
                                .text_color(c(TEXT_PRIMARY))
                                .child(cur_agent.name()),
                        )
                        .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let app = weak_agent.clone();
            let choices = agent_choices.clone();
            let on_select = Rc::clone(&on_select);
            let opt_prefix = option_id_prefix.clone();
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
                                .text_size(crate::theme::text_caption())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child(header_title),
                        )
                        .child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(header_subtitle),
                        ),
                )
                .children(choices.into_iter().map(move |(kind, enabled)| {
                    let selected = kind == cur_agent;
                    let pop_c = pop.clone();
                    let app_c = app.clone();
                    let on_select_c = Rc::clone(&on_select);
                    div()
                        .id(SharedString::from(format!("{opt_prefix}-{}", kind.id())))
                        .px_3()
                        .py_2()
                        .rounded(px(crate::theme::RADIUS_MD))
                        .cursor_pointer()
                        .when(selected, |d| d.bg(c(BG_ACTIVE)))
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .on_click(move |_, window, cx| {
                            pop_c.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = app_c.update(cx, |a, cx| {
                                if enabled {
                                    (on_select_c)(a, kind, window, cx);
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
                                .child(crate::theme::agent_icon(kind, 16.0))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_ui())
                                        .font_weight(if selected {
                                            gpui::FontWeight::SEMIBOLD
                                        } else {
                                            gpui::FontWeight::NORMAL
                                        })
                                        .text_color(c(if enabled { TEXT_PRIMARY } else { TEXT_MUTED }))
                                        .child(kind.name()),
                                ),
                        )
                        .child(if selected {
                            icon(IconName::Check, 14.0)
                                .text_color(c(ACCENT_BLUE))
                                .into_any_element()
                        } else if !enabled {
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("未启用")
                                .into_any_element()
                        } else {
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("切换")
                                .into_any_element()
                        })
                }))
        })
}

pub(super) fn render_agent_switcher_popover(
    slot: TimelineSlot,
    cur_agent: AgentKind,
    agent_choices: Vec<(AgentKind, bool)>,
    is_running: bool,
    compact: bool,
    weak_agent: WeakEntity<AioApp>,
) -> impl IntoElement {
    let prefix = slot.id_prefix();
    let (tooltip, header_title, header_subtitle) = match slot {
        TimelineSlot::Main => (
            if is_running {
                "当前轮次执行中，完成后可原地切换 Agent"
            } else {
                "原地切换执行 Agent（同 Worktree 自动继承上下文）"
            },
            "原地切换执行 Agent",
            "共享同一 Worktree，下条消息自动增量继承上下文",
        ),
        TimelineSlot::Bot => (
            if is_running {
                "当前轮次执行中，完成后可切换 Bot CLI"
            } else {
                "原地切换 Bot 执行 CLI（自动继承上下文）"
            },
            "原地切换 Bot CLI",
            "保留 Bot 空间与对话历史，自动增量继承上下文",
        ),
    };
    render_agent_switcher_menu(
        AgentSwitcherSpec {
            popover_id: SharedString::from(format!("{prefix}-composer-agent-popover")),
            trigger_id: SharedString::from(format!("{prefix}-composer-agent-trigger")),
            option_id_prefix: SharedString::from(format!("{prefix}-composer-agent-opt")),
            cur_agent,
            agent_choices,
            disabled: is_running,
            compact,
            tooltip,
            header_title,
            header_subtitle,
        },
        weak_agent,
        move |app, kind, window, cx| app.switch_agent_for(slot, kind, window, cx),
    )
}

/// Codex-Desktop-style compact split primary submit button shown while a turn is running
/// and the user has typed a follow-up draft. Left half executes the user's preferred busy
/// delivery (`QueueIfBusy` or `SteerImmediate`); right `▾` chevron opens a minimal 2-action
/// menu (`加入待发送队列` / `立即插话`) plus a one-click default-behavior switch.
pub(super) fn render_busy_split_submit_button(
    slot: TimelineSlot,
    default_delivery: aio_workbench::PromptDelivery,
    supports_live_steer: bool,
    compact: bool,
    weak_app: WeakEntity<AioApp>,
    cx: &mut Context<AioApp>,
) -> impl IntoElement + use<> {
    use aio_workbench::PromptDelivery;

    let prefix = slot.id_prefix();
    let btn_h = px(if compact { 28.0 } else { 30.0 });
    let effective_default = if supports_live_steer {
        default_delivery
    } else {
        PromptDelivery::QueueIfBusy
    };
    let (main_icon, main_tooltip) = match effective_default {
        PromptDelivery::QueueIfBusy => (
            IconName::ArrowUp,
            "加入待发送队列，当前轮次完成后自动发送 (Enter)",
        ),
        PromptDelivery::SteerImmediate => (
            IconName::Zap,
            "立即插话到当前执行轮次 (Enter)",
        ),
    };

    if !supports_live_steer {
        return Button::new(SharedString::from(format!("{prefix}-busy-queue-only-btn")))
            .primary()
            .small()
            .h(btn_h)
            .w(px(if compact { 28.0 } else { 32.0 }))
            .px_0()
            .rounded(px(RADIUS_MD))
            .tooltip(main_tooltip)
            .icon(main_icon)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.submit_prompt_for(slot, PromptDelivery::QueueIfBusy, window, cx);
            }))
            .into_any_element();
    }

    let queue_hint = if default_delivery == PromptDelivery::QueueIfBusy {
        "Enter"
    } else {
        "Alt+M"
    };
    let steer_hint = if default_delivery == PromptDelivery::SteerImmediate {
        "Enter"
    } else {
        "Alt+M"
    };

    let main_btn = Button::new(SharedString::from(format!("{prefix}-busy-submit-main-btn")))
        .primary()
        .small()
        .h(btn_h)
        .w(px(if compact { 28.0 } else { 32.0 }))
        .px_0()
        .rounded_none()
        .rounded_l(px(RADIUS_MD))
        .tooltip(main_tooltip)
        .icon(main_icon)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.submit_prompt_for(slot, effective_default, window, cx);
        }));

    let dropdown = Popover::new(SharedString::from(format!(
        "{prefix}-busy-delivery-popover"
    )))
    .anchor(Anchor::BottomRight)
    .appearance(false)
    .trigger(
        Button::new(SharedString::from(format!(
            "{prefix}-busy-delivery-trigger"
        )))
        .primary()
        .small()
        .h(btn_h)
        .w(px(if compact { 20.0 } else { 22.0 }))
        .px_0()
        .rounded_none()
        .rounded_r(px(RADIUS_MD))
        .tooltip("选择运行中发送方式（排队 / 插话）")
        .child(icon(IconName::ChevronDown, 11.5).text_color(c(CTA_FG))),
    )
    .content(move |_, _, cx| {
        let pop = cx.entity();
        let pop_q = pop.clone();
        let app_q = weak_app.clone();
        let pop_s = pop.clone();
        let app_s = weak_app.clone();
        let pop_def = pop;
        let app_def = weak_app.clone();
        let next_default = default_delivery.opposite();

        menu_panel()
            .w(px(236.0))
            .child(
                menu_item_row(
                    SharedString::from(format!("{prefix}-busy-opt-queue")),
                    default_delivery == PromptDelivery::QueueIfBusy,
                )
                .on_click(move |_, window, cx| {
                    pop_q.update(cx, |st, cx| st.dismiss(window, cx));
                    let _ = app_q.update(cx, |a, cx| {
                        a.submit_prompt_for(slot, PromptDelivery::QueueIfBusy, window, cx);
                    });
                })
                .child(menu_label(
                    IconName::ArrowUp,
                    TEXT_SECONDARY,
                    PromptDelivery::QueueIfBusy.menu_label_zh(),
                ))
                .child(menu_hint(queue_hint)),
            )
            .child(
                menu_item_row(
                    SharedString::from(format!("{prefix}-busy-opt-steer")),
                    default_delivery == PromptDelivery::SteerImmediate,
                )
                .on_click(move |_, window, cx| {
                    pop_s.update(cx, |st, cx| st.dismiss(window, cx));
                    let _ = app_s.update(cx, |a, cx| {
                        a.submit_prompt_for(slot, PromptDelivery::SteerImmediate, window, cx);
                    });
                })
                .child(menu_label(
                    IconName::Zap,
                    ACCENT_BLUE,
                    PromptDelivery::SteerImmediate.menu_label_zh(),
                ))
                .child(menu_hint(steer_hint)),
            )
            .child(menu_divider())
            .child(
                menu_item_row(
                    SharedString::from(format!("{prefix}-busy-toggle-default")),
                    false,
                )
                .on_click(move |_, window, cx| {
                    pop_def.update(cx, |st, cx| st.dismiss(window, cx));
                    let _ = app_def.update(cx, |a, cx| {
                        a.set_busy_submit_delivery(next_default, cx);
                    });
                })
                .child(
                    div()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(format!(
                            "默认按 Enter：{}",
                            default_delivery.short_label_zh()
                        )),
                )
                .child(
                    div()
                        .text_size(crate::theme::text_micro())
                        .text_color(c(ACCENT_BLUE))
                        .child(format!("改为{}", next_default.short_label_zh())),
                ),
            )
    });

    div()
        .h(btn_h)
        .rounded(px(RADIUS_MD))
        .bg(c(CTA_BG))
        .flex()
        .items_center()
        .child(main_btn)
        .child(
            div()
                .w(px(1.0))
                .h(px(14.0))
                .bg(c(BG_CANVAS))
                .opacity(0.22),
        )
        .child(dropdown)
        .into_any_element()
}
