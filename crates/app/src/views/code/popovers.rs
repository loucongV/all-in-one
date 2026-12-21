//! Interactive popovers for `CodeWorkbenchView`: all-open-tabs switcher and explicit
//! Agent session picker when quoting code snippets.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, hsla, point, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, BG_ACTIVE, BG_CARD, BG_HOVER, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon,
    status_color,
};

use super::icons::{file_name_of, render_file_icon};
use super::{CodeAgentSessionOption, CodeWorkbenchView, EditorPane};

struct TabOverflowEntry {
    path: PathBuf,
    label: String,
    raw_name: String,
    relative_path: String,
    dirty: bool,
    is_active: bool,
}

impl CodeWorkbenchView {
    pub(super) fn render_tab_overflow_popover(
        &self,
        pane: EditorPane,
        tabs: &[PathBuf],
        tab_labels: &HashMap<PathBuf, String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_path = self.active_file_in_pane(pane).cloned();
        let ws_root = self.active_workspace().map(|w| w.root());
        let weak_view = cx.entity().downgrade();
        let tab_count = tabs.len();
        let entries: Vec<TabOverflowEntry> = tabs
            .iter()
            .map(|path| {
                let buf = self.buffers.get(path);
                let label = buf
                    .and_then(|b| b.display_title.clone())
                    .or_else(|| tab_labels.get(path).cloned())
                    .unwrap_or_else(|| file_name_of(path));
                let raw_name = file_name_of(path);
                let relative_path = ws_root
                    .as_ref()
                    .and_then(|root| super::strip_workspace_prefix(path, root))
                    .unwrap_or_else(|| super::format_clean_host_path(path));
                let dirty = buf.is_some_and(|b| b.dirty);
                let is_active = active_path.as_ref() == Some(path);
                TabOverflowEntry {
                    path: path.clone(),
                    label,
                    raw_name,
                    relative_path,
                    dirty,
                    is_active,
                }
            })
            .collect();

        Popover::new(SharedString::from(format!("code-tab-overflow-{pane:?}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(
                Button::new(SharedString::from(format!("code-tab-overflow-btn-{pane:?}")))
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(22.0))
                    .px_1p5()
                    .rounded_sm()
                    .tooltip("查看全部打开的标签页（也可在标签栏滚动鼠标滚轮）")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("{tab_count}"))
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                div()
                    .w(px(290.0))
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.52),
                        offset: point(px(0.0), px(8.0)),
                        blur_radius: px(24.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child(format!("已打开标签页 ({tab_count})"))
                            .child("滚轮可横向滚动"),
                    )
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id(SharedString::from(format!("code-tab-overflow-list-{pane:?}")))
                            .max_h(px(340.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(entries.iter().enumerate().map(|(ix, entry)| {
                                let open_path = entry.path.clone();
                                let close_path = entry.path.clone();
                                let pop_open = pop.clone();
                                let pop_close = pop.clone();
                                let view_open = weak_view.clone();
                                let view_close = weak_view.clone();
                                div()
                                    .id(SharedString::from(format!(
                                        "code-tab-overflow-item-{pane:?}-{ix}"
                                    )))
                                    .w_full()
                                    .px_2()
                                    .py_1p5()
                                    .rounded_lg()
                                    .cursor_pointer()
                                    .bg(if entry.is_active {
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
                                        pop_open.update(cx, |st, cx| st.dismiss(window, cx));
                                        let _ = view_open.update(cx, |this, cx| {
                                            this.open_file(
                                                open_path.clone(),
                                                pane,
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        });
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(render_file_icon(
                                                &entry.raw_name,
                                                entry.raw_name.starts_with('.'),
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .text_xs()
                                                                    .font_weight(if entry.is_active {
                                                                        gpui::FontWeight::SEMIBOLD
                                                                    } else {
                                                                        gpui::FontWeight::NORMAL
                                                                    })
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(entry.label.clone()),
                                                            )
                                                            .when(entry.dirty, |d| {
                                                                d.child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .w(px(5.0))
                                                                        .h(px(5.0))
                                                                        .rounded_full()
                                                                        .bg(c(ACCENT_AMBER)),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(fs(10.0))
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(entry.relative_path.clone()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "code-tab-overflow-close-{pane:?}-{ix}"
                                            )))
                                            .flex_shrink_0()
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_PANEL)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(move |_, window, cx| {
                                                pop_close
                                                    .update(cx, |st, cx| st.dismiss(window, cx));
                                                let _ = view_close.update(cx, |this, cx| {
                                                    this.close_tab(&close_path, pane, window, cx);
                                                });
                                            })
                                            .child(
                                                icon(IconName::X, 11.0).text_color(c(TEXT_MUTED)),
                                            ),
                                    )
                            })),
                    )
            })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_quote_session_popover(
        &self,
        popover_id: SharedString,
        trigger_id: SharedString,
        path: PathBuf,
        snippet_label: Option<String>,
        sessions: &[CodeAgentSessionOption],
        compact_breadcrumb: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak_view = cx.entity().downgrade();
        let (matching, others): (Vec<_>, Vec<_>) = sessions
            .iter()
            .cloned()
            .partition(|sess| sess.matches_workspace);
        let header_badge = snippet_label.unwrap_or_else(|| file_name_of(&path));
        let trigger_h = if compact_breadcrumb { 20.0 } else { 28.0 };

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
                    .when(!compact_breadcrumb, |b| {
                        b.shadow(vec![BoxShadow {
                            color: hsla(0.0, 0.0, 0.0, 0.55),
                            offset: point(px(0.0), px(6.0)),
                            blur_radius: px(16.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                    })
                    .tooltip("选择目标会话并引用当前代码片段 (Ctrl+L)")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(fs(if compact_breadcrumb { 10.5 } else { 11.5 }))
                            .font_weight(if compact_breadcrumb {
                                gpui::FontWeight::NORMAL
                            } else {
                                gpui::FontWeight::MEDIUM
                            })
                            .text_color(if compact_breadcrumb {
                                c(TEXT_SECONDARY)
                            } else {
                                c(TEXT_PRIMARY)
                            })
                            .child(
                                icon(
                                    IconName::Sparkles,
                                    if compact_breadcrumb { 11.0 } else { 12.5 },
                                )
                                .text_color(c(ACCENT_BLUE)),
                            )
                            .child("引用到会话")
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let render_group =
                    |group_label: &'static str, group_sessions: &[CodeAgentSessionOption]| {
                        let rows: Vec<_> = group_sessions
                            .iter()
                            .map(|sess| {
                                let pop_item = pop.clone();
                                let view_item = weak_view.clone();
                                let path_item = path.clone();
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
                                    .id(SharedString::from(format!(
                                        "code-quote-pick-sess-{}",
                                        sess.id
                                    )))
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
                                        let _ = view_item.update(cx, |view, cx| {
                                            view.quote_file_to_session(
                                                path_item.clone(),
                                                sid.clone(),
                                                cx,
                                            );
                                        });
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
                            .child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .pb_0p5()
                                    .text_size(fs(10.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_MUTED))
                                    .child(group_label),
                            )
                            .children(rows)
                    };

                let pop_new = pop.clone();
                let view_new = weak_view.clone();
                let path_new = path.clone();
                let empty = matching.is_empty() && others.is_empty();

                div()
                    .w(px(304.0))
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.52),
                        offset: point(px(0.0), px(8.0)),
                        blur_radius: px(24.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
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
                                    .child(
                                        icon(IconName::FileCode, 12.0).text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(fs(11.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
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
                            .id("code-quote-session-list")
                            .max_h(px(280.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(!matching.is_empty(), |d| {
                                d.child(render_group("当前代码工作区会话", &matching))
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
                            .id("code-quote-new-session")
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
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(ACCENT_BLUE))
                            .on_click(move |_, window, cx| {
                                pop_new.update(cx, |st, cx| {
                                    st.dismiss(window, cx);
                                });
                                let _ = view_new.update(cx, |view, cx| {
                                    view.quote_file_to_new_session(path_new.clone(), cx);
                                });
                            })
                            .child(icon(IconName::Plus, 13.0).text_color(c(ACCENT_BLUE)))
                            .child("新建会话并引用"),
                    )
            })
    }
}
