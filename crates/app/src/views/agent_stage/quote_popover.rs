use std::rc::Rc;

use aio_workbench::SessionStatus;
use gpui::{
    Anchor, AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, BG_ACTIVE, BG_CARD, BG_HOVER, BG_PANEL, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon, status_color,
};
use crate::ui::{menu_panel, menu_section_header, popover_shadow};

/// Session entry rendered inside the shared "引用到会话" floating picker popover.
#[derive(Debug, Clone)]
pub struct QuoteSessionItem {
    pub id: String,
    pub title: String,
    pub project_name: String,
    pub agent_name: &'static str,
    pub status: SessionStatus,
    pub matches_workspace: bool,
    pub is_active: bool,
}

/// Configuration for the shared "引用到会话" trigger & target-session picker popover
/// used identically across Code Workbench and Terminal Workspace.
pub struct QuoteSessionPopoverSpec {
    pub popover_id: SharedString,
    pub trigger_id: SharedString,
    pub list_id: SharedString,
    pub item_id_prefix: &'static str,
    pub new_session_id: SharedString,
    pub tooltip: &'static str,
    pub badge_icon: IconName,
    pub header_badge: String,
    pub matching_group_label: &'static str,
    pub compact_breadcrumb: bool,
}

/// Renders the unified "✨ 引用到会话 v" floating popover trigger + session picker menu.
/// `load_sessions` is invoked lazily only when the popover opens.
pub fn render_quote_to_session_popover(
    spec: QuoteSessionPopoverSpec,
    load_sessions: impl Fn(&App) -> Vec<QuoteSessionItem> + 'static,
    on_select_session: impl Fn(String, &mut Window, &mut App) + 'static,
    on_new_session: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let QuoteSessionPopoverSpec {
        popover_id,
        trigger_id,
        list_id,
        item_id_prefix,
        new_session_id,
        tooltip,
        badge_icon,
        header_badge,
        matching_group_label,
        compact_breadcrumb,
    } = spec;
    let trigger_h = if compact_breadcrumb { 20.0 } else { 28.0 };
    let load_sessions = Rc::new(load_sessions);
    let on_select_session = Rc::new(on_select_session);
    let on_new_session = Rc::new(on_new_session);

    Popover::new(popover_id)
        .anchor(Anchor::TopLeft)
        .appearance(false)
        .trigger(
            Button::new(trigger_id)
                .ghost()
                .xsmall()
                .compact()
                .h(px(trigger_h))
                .px(px(if compact_breadcrumb { 6.0 } else { 10.0 }))
                .rounded(px(if compact_breadcrumb { 4.0 } else { 8.0 }))
                .bg(if compact_breadcrumb {
                    c(BG_CARD)
                } else {
                    c(BG_PANEL)
                })
                .border_1()
                .border_color(if compact_breadcrumb {
                    c(BORDER_SUBTLE)
                } else {
                    c(ACCENT_BLUE)
                })
                .when(!compact_breadcrumb, |b| b.shadow(popover_shadow()))
                .tooltip(tooltip)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(if compact_breadcrumb {
                            fs(10.5)
                        } else {
                            crate::theme::text_caption()
                        })
                        .font_weight(if compact_breadcrumb {
                            gpui::FontWeight::NORMAL
                        } else {
                            gpui::FontWeight::SEMIBOLD
                        })
                        .text_color(if compact_breadcrumb {
                            c(TEXT_SECONDARY)
                        } else {
                            c(TEXT_PRIMARY)
                        })
                        .child(
                            icon(
                                IconName::Sparkles,
                                if compact_breadcrumb { 11.0 } else { 12.0 },
                            )
                            .text_color(c(ACCENT_BLUE)),
                        )
                        .child("引用到会话")
                        .child(icon(IconName::ChevronDown, 12.0).text_color(c(TEXT_MUTED))),
                ),
        )
        .content(move |_, _, cx| {
            let pop = cx.entity();
            let sessions = (load_sessions)(cx);
            let (matching, others): (Vec<_>, Vec<_>) =
                sessions.into_iter().partition(|sess| sess.matches_workspace);

            let render_group =
                |group_label: &'static str, group_sessions: &[QuoteSessionItem]| {
                    let rows: Vec<_> = group_sessions
                        .iter()
                        .map(|sess| {
                            let pop_item = pop.clone();
                            let on_select = Rc::clone(&on_select_session);
                            let sid = sess.id.clone();
                            let title = sess.title.clone();
                            let subtitle = if sess.project_name.is_empty() {
                                sess.agent_name.to_string()
                            } else {
                                format!("{} · {}", sess.project_name, sess.agent_name)
                            };
                            let is_active = sess.is_active;
                            let status = sess.status;
                            div()
                                .id(SharedString::from(format!("{item_id_prefix}{}", sess.id)))
                                .w_full()
                                .px_2p5()
                                .py_1p5()
                                .rounded_lg()
                                .cursor_pointer()
                                .bg(if is_active {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_CARD)
                                })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(move |_, window, cx| {
                                    pop_item.update(cx, |st, cx| {
                                        st.dismiss(window, cx);
                                    });
                                    (on_select)(sid.clone(), window, cx);
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(7.0))
                                                .h(px(7.0))
                                                .rounded_full()
                                                .bg(status_color(status)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_xs()
                                                        .font_weight(if is_active {
                                                            gpui::FontWeight::SEMIBOLD
                                                        } else {
                                                            gpui::FontWeight::NORMAL
                                                        })
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(title),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(fs(10.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(subtitle),
                                                ),
                                        ),
                                )
                                .when(is_active, |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .text_size(fs(9.5))
                                            .text_color(c(ACCENT_BLUE))
                                            .child("当前"),
                                    )
                                })
                        })
                        .collect();

                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(menu_section_header(group_label, None))
                        .children(rows)
                };

            let pop_new = pop.clone();
            let on_new = Rc::clone(&on_new_session);
            let empty = matching.is_empty() && others.is_empty();

            menu_panel()
                .w(px(308.0))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(icon(badge_icon, 12.0).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(fs(11.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(header_badge.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(fs(10.0))
                                .text_color(c(TEXT_MUTED))
                                .child("选择目标会话"),
                        ),
                )
                .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .id(list_id.clone())
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .when(!matching.is_empty(), |d| {
                            d.child(render_group(matching_group_label, &matching))
                        })
                        .when(!others.is_empty(), |d| {
                            d.child(render_group(
                                if matching.is_empty() {
                                    "全部会话"
                                } else {
                                    "其他工作区会话"
                                },
                                &others,
                            ))
                        })
                        .when(empty, |d| {
                            d.child(
                                div()
                                    .px_2p5()
                                    .py_3()
                                    .text_xs()
                                    .text_color(c(TEXT_MUTED))
                                    .child("暂无可选会话，请点击下方新建"),
                            )
                        }),
                )
                .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                .child(
                    div()
                        .id(new_session_id.clone())
                        .w_full()
                        .px_2p5()
                        .py_1p5()
                        .rounded_lg()
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c(ACCENT_BLUE))
                        .on_click(move |_, window, cx| {
                            pop_new.update(cx, |st, cx| {
                                st.dismiss(window, cx);
                            });
                            (on_new)(window, cx);
                        })
                        .child(icon(IconName::Plus, 12.0).text_color(c(ACCENT_BLUE)))
                        .child("新建会话并引用"),
                )
        })
        .into_any_element()
}
