//! Interactive popovers for `CodeWorkbenchView`: all-open-tabs switcher and explicit
//! Agent session picker when quoting code snippets.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use crate::theme::{
    ACCENT_AMBER, BG_ACTIVE, BG_CARD, BG_HOVER, BG_PANEL, IconName, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, fs, icon,
};
use crate::ui::{menu_divider, menu_panel};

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
                menu_panel()
                    .w(px(300.0))
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child(format!("已打开标签页 ({tab_count})"))
                            .child("滚轮可横向滚动"),
                    )
                    .child(menu_divider())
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
        let items: Vec<crate::views::agent_stage::QuoteSessionItem> = sessions
            .iter()
            .map(|sess| crate::views::agent_stage::QuoteSessionItem {
                id: sess.id.clone(),
                title: sess.title.clone(),
                project_name: sess.project_name.clone(),
                agent_name: sess.agent_name,
                status: sess.status,
                matches_workspace: sess.matches_workspace,
                is_active: sess.is_active,
            })
            .collect();
        let header_badge = snippet_label.unwrap_or_else(|| file_name_of(&path));
        let view_select = weak_view.clone();
        let path_select = path.clone();
        let view_new = weak_view;
        let path_new = path;

        crate::views::agent_stage::render_quote_to_session_popover(
            crate::views::agent_stage::QuoteSessionPopoverSpec {
                popover_id,
                trigger_id,
                list_id: "code-quote-session-list".into(),
                item_id_prefix: "code-quote-pick-sess-",
                new_session_id: "code-quote-new-session".into(),
                tooltip: "选择目标会话并引用当前代码片段 (Ctrl+L)",
                badge_icon: IconName::FileCode,
                header_badge,
                matching_group_label: "当前代码工作区会话",
                compact_breadcrumb,
            },
            move |_| items.clone(),
            move |sid, _, cx| {
                let _ = view_select.update(cx, |view, cx| {
                    view.quote_file_to_session(path_select.clone(), sid, cx);
                });
            },
            move |_, cx| {
                let _ = view_new.update(cx, |view, cx| {
                    view.quote_file_to_new_session(path_new.clone(), cx);
                });
            },
        )
    }
}
