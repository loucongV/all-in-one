use aio_db::ResultPaneDock;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::table::DataTable;

use super::{SQL_TOOLBAR_HEIGHT, bottom_tab_pill, compact_bar_input};
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, RightPaneSize, SUBBAR_HEIGHT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::views::sql::{
    BottomPaneTab, ConsoleResultSet, HistoryDrawerState, SqlTabKind, SqlWorkbenchView,
};

pub(super) struct ConsoleResultContext<'a> {
    pub tab_id: &'a str,
    pub result_sets: &'a [ConsoleResultSet],
    pub messages: &'a [String],
    pub last_message: Option<&'a str>,
    pub last_error: Option<&'a str>,
    pub bottom_tab: BottomPaneTab,
}

impl SqlWorkbenchView {
    pub(super) fn render_console_result_pane(
        &self,
        ctx: ConsoleResultContext<'_>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let ConsoleResultContext {
            tab_id,
            result_sets,
            messages,
            last_message,
            last_error,
            bottom_tab,
        } = ctx;
        let dock = self.store.result_dock;
        let side = dock == ResultPaneDock::Right;
        let collapsed = self.store.result_collapsed;
        let maximized = self.result_maximized && !collapsed;

        let (switch_dock_icon, switch_dock_tip) = if side {
            (IconName::PanelBottom, "停靠到底部")
        } else {
            (IconName::PanelRight, "停靠到右侧")
        };

        // Collapsed state: sleek minimal strip at bottom or right edge so user can restore in 1 click.
        if collapsed {
            let summary_text = if !result_sets.is_empty() {
                format!("结果面板 ({} 个结果集)", result_sets.len())
            } else {
                "结果面板（已收起）".to_owned()
            };
            if side {
                return div()
                    .w(px(28.0))
                    .h_full()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_l_1()
                    .border_color(c(BORDER_STRONG))
                    .py_2()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("sql-res-expand-side")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("展开结果面板"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_result_collapsed(cx);
                            }))
                            .child(icon(IconName::ChevronLeft, 13.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .id("sql-res-dock-collapsed-side")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip(switch_dock_tip))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_result_dock(cx);
                            }))
                            .child(icon(switch_dock_icon, 12.5).text_color(c(TEXT_MUTED))),
                    )
                    .into_any_element();
            }
            return div()
                .h(px(28.0))
                .w_full()
                .flex_shrink_0()
                .bg(c(BG_CHROME))
                .border_t_1()
                .border_color(c(BORDER_STRONG))
                .px_2p5()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .id("sql-res-expand-bottom")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_SECONDARY))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_result_collapsed(cx);
                        }))
                        .child(icon(IconName::ChevronRight, 12.0).text_color(c(TEXT_MUTED)))
                        .child(summary_text),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .id("sql-res-dock-collapsed-bottom")
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip(switch_dock_tip))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_result_dock(cx);
                                }))
                                .child(icon(switch_dock_icon, 12.5).text_color(c(TEXT_SECONDARY))),
                        )
                        .child(
                            div()
                                .id("sql-res-expand-bottom-btn")
                                .h(px(20.0))
                                .px_1p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .flex()
                                .items_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_result_collapsed(cx);
                                }))
                                .child("展开"),
                        ),
                )
                .into_any_element();
        }

        // Compute clamped panel size from persisted preference + current viewport.
        let viewport = window.viewport_size();
        let size = match dock {
            ResultPaneDock::Bottom => {
                let max_h = (f32::from(viewport.height) - 220.0).max(160.0);
                self.store.result_height.clamp(120.0, max_h)
            }
            ResultPaneDock::Right => {
                let (min_w, max_w) =
                    RightPaneSize::Preview.bounds_for_stage(f32::from(viewport.width));
                self.store.result_width.clamp(min_w, max_w)
            }
        };

        let active_result_set = match bottom_tab {
            BottomPaneTab::Result(ix) => result_sets.get(ix).or_else(|| result_sets.first()),
            _ => None,
        };
        let active_summary: Option<String> = active_result_set.map(|rs| {
            format!(
                "{} 行{} · {:.1} ms",
                rs.result.rows.len(),
                if rs.result.has_more { "+" } else { "" },
                rs.result.elapsed_ms
            )
        });

        let tab_id_empty = tab_id.to_owned();
        let tab_id_msg = tab_id.to_owned();
        let msg_label = if last_error.is_some() {
            "消息 (!)".to_owned()
        } else if messages.len() > 1 {
            format!("消息 ({})", messages.len())
        } else {
            "消息".to_owned()
        };

        // Tab strip (one tab per returned result set + Plan + Message)
        let mut tab_strip = div()
            .id("sql-result-tab-strip")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_1();

        if result_sets.is_empty() {
            tab_strip = tab_strip.child(bottom_tab_pill(
                "sql-bt-result-empty",
                "结果集",
                matches!(bottom_tab, BottomPaneTab::Result(_)),
                cx.listener(move |this, _, _, cx| {
                    if let Some(t) = this.tabs.iter_mut().find(|t| t.id == tab_id_empty)
                        && let SqlTabKind::Console { bottom_tab, .. } = &mut t.kind
                    {
                        *bottom_tab = BottomPaneTab::Result(0);
                        cx.notify();
                    }
                }),
            ));
        } else {
            let show_close = result_sets.len() > 1;
            for (ix, rs) in result_sets.iter().enumerate() {
                let active = bottom_tab == BottomPaneTab::Result(ix);
                let tid_sel = tab_id.to_owned();
                let tid_close = tab_id.to_owned();
                let rid_close = rs.id.clone();
                let label = format!(
                    "{} ({}{})",
                    rs.title,
                    rs.result.rows.len(),
                    if rs.result.has_more { "+" } else { "" }
                );
                let sql_tip = rs.sql.clone();
                tab_strip = tab_strip.child(
                    div()
                        .id(SharedString::from(format!("sql-bt-res-{}", rs.id)))
                        .h(px(22.0))
                        .px_2()
                        .rounded_sm()
                        .flex_shrink_0()
                        .cursor_pointer()
                        .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
                        .hover(|s| s.bg(c(BG_HOVER)))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(sql_tip.clone()).build(window, cx)
                        })
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(crate::theme::text_caption())
                        .text_color(if active {
                            c(TEXT_PRIMARY)
                        } else {
                            c(TEXT_SECONDARY)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(t) = this.tabs.iter_mut().find(|t| t.id == tid_sel)
                                && let SqlTabKind::Console { bottom_tab, .. } = &mut t.kind
                            {
                                *bottom_tab = BottomPaneTab::Result(ix);
                                cx.notify();
                            }
                        }))
                        .child(label)
                        .when(show_close, |d| {
                            d.child(
                                div()
                                    .id(SharedString::from(format!("sql-bt-res-close-{}", rs.id)))
                                    .w(px(14.0))
                                    .h(px(14.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_CARD)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.close_console_result_set(&tid_close, &rid_close, cx);
                                    }))
                                    .child(icon(IconName::X, 9.5).text_color(c(TEXT_MUTED))),
                            )
                        }),
                );
            }
        }

        tab_strip = tab_strip
            .child(div().w(px(1.0)).h(px(12.0)).flex_shrink_0().bg(c(BORDER_SUBTLE)))
            .child(
                div()
                    .id("sql-bt-msg")
                    .h(px(22.0))
                    .px_2()
                    .rounded_sm()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .bg(if bottom_tab == BottomPaneTab::Message {
                        c(BG_ACTIVE)
                    } else {
                        c(BG_CHROME)
                    })
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .text_size(crate::theme::text_caption())
                    .text_color(if last_error.is_some() {
                        c(ACCENT_RED)
                    } else if bottom_tab == BottomPaneTab::Message {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(t) = this.tabs.iter_mut().find(|t| t.id == tab_id_msg)
                            && let SqlTabKind::Console { bottom_tab, .. } = &mut t.kind
                        {
                            *bottom_tab = BottomPaneTab::Message;
                            cx.notify();
                        }
                    }))
                    .child(msg_label),
            );

        // Panel layout controls: Dock switch (Bottom <-> Right), Maximize/Restore, Collapse
        let collapse_icon = if side {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let panel_controls = div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_0p5()
            .child(
                div()
                    .id("sql-res-switch-dock")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip(switch_dock_tip))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_dock(cx);
                    }))
                    .child(icon(switch_dock_icon, 12.5).text_color(c(TEXT_SECONDARY))),
            )
            .child(
                div()
                    .id("sql-res-maximize")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip(if maximized {
                        "还原结果面板"
                    } else {
                        "最大化结果面板"
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_maximized(cx);
                    }))
                    .child(
                        icon(
                            if maximized {
                                IconName::Minimize2
                            } else {
                                IconName::Maximize2
                            },
                            12.0,
                        )
                        .text_color(c(TEXT_SECONDARY)),
                    ),
            )
            .child(
                div()
                    .id("sql-res-collapse")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip("收起结果面板"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_collapsed(cx);
                    }))
                    .child(icon(collapse_icon, 12.5).text_color(c(TEXT_SECONDARY))),
            );

        let body = match bottom_tab {
            BottomPaneTab::Result(_) => {
                if let Some(rs) = active_result_set {
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .bg(c(EDITOR_BG))
                        .child(
                            DataTable::new(&rs.table)
                                .small()
                                .stripe(true)
                                .bordered(false),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px_4()
                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("点击运行执行 SQL（选中时执行选中语句，未选中时执行全部并分标签展示）")
                        .into_any_element()
                }
            }
            BottomPaneTab::Message => div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .w_full()
                .p_3()
                .id("sql-message-scroll")
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .when(messages.is_empty(), |d| {
                    d.when_some(last_error.map(ToOwned::to_owned), |d, err| {
                        let copy_err = err.clone();
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .p_2p5()
                                .rounded_md()
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED))
                                .flex()
                                .items_start()
                                .gap_2()
                                .child(
                                    icon(IconName::TriangleAlert, 13.5)
                                        .mt(px(1.5))
                                        .flex_shrink_0()
                                        .text_color(c(ACCENT_RED)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_normal()
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                        .text_color(c(ACCENT_RED))
                                        .child(err),
                                )
                                .child(
                                    div()
                                        .id("sql-msg-copy-err")
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded_sm()
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("复制错误信息"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_err.clone(),
                                            ));
                                            this.set_transient_notice("已复制错误信息", 2, cx);
                                            cx.notify();
                                        }))
                                        .child(icon(IconName::Copy, 11.0).text_color(c(ACCENT_RED))),
                                ),
                        )
                    })
                    .when_some(last_message.map(ToOwned::to_owned), |d, msg| {
                        d.child(
                            div()
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_PRIMARY))
                                .child(msg),
                        )
                    })
                })
                .when(!messages.is_empty(), |d| {
                    d.children(messages.iter().enumerate().map(|(i, line)| {
                        let is_err = line.contains("执行失败");
                        let (body_part, sql_part) = line
                            .split_once(" — ")
                            .map(|(a, b)| (a.to_owned(), Some(b.to_owned())))
                            .unwrap_or_else(|| (line.clone(), None));
                        let copy_text = line.clone();
                        div()
                            .id(SharedString::from(format!("sql-msg-line-{i}")))
                            .w_full()
                            .min_w_0()
                            .px_3()
                            .py_2()
                            .rounded_md()
                            .bg(if is_err {
                                c(ACCENT_RED_BG)
                            } else {
                                c(BG_CARD)
                            })
                            .border_1()
                            .border_color(if is_err {
                                c(ACCENT_RED)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .flex()
                            .items_start()
                            .gap_2()
                            .child(
                                icon(
                                    if is_err {
                                        IconName::TriangleAlert
                                    } else {
                                        IconName::Check
                                    },
                                    13.0,
                                )
                                .mt(px(1.5))
                                .flex_shrink_0()
                                .text_color(if is_err {
                                    c(ACCENT_RED)
                                } else {
                                    c(ACCENT_GREEN)
                                }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                            .text_color(if is_err {
                                                c(ACCENT_RED)
                                            } else {
                                                c(TEXT_PRIMARY)
                                            })
                                            .child(body_part),
                                    )
                                    .when_some(sql_part, |d, sql_str| {
                                        d.child(
                                            div()
                                                .w_full()
                                                .min_w_0()
                                                .whitespace_normal()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child(sql_str),
                                        )
                                    }),
                            )
                            .when(is_err, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!("sql-msg-copy-{i}")))
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded_sm()
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(tip("复制错误信息"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy_text.clone(),
                                            ));
                                            this.set_transient_notice("已复制错误信息", 2, cx);
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(IconName::Copy, 11.0).text_color(c(ACCENT_RED)),
                                        ),
                                )
                            })
                    }))
                })
                .into_any_element(),
        };

        let show_side_action_bar =
            side && (active_result_set.is_some() || active_summary.is_some());

        let inner = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .bg(c(BG_PANEL))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(30.0))
                    .px_2()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(tab_strip)
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(!side, |d| {
                                d.child(self.render_result_copy_actions(
                                    active_result_set.map(|rs| &rs.result),
                                    active_summary.as_deref(),
                                    cx,
                                ))
                            })
                            .child(panel_controls),
                    ),
            )
            .when(show_side_action_bar, |d| {
                d.child(
                    div()
                        .h(px(26.0))
                        .px_2()
                        .flex_shrink_0()
                        .bg(c(EDITOR_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .overflow_hidden()
                        .child(self.render_result_copy_actions(
                            active_result_set.map(|rs| &rs.result),
                            active_summary.as_deref(),
                            cx,
                        )),
                )
            })
            .child(body);

        if maximized {
            return inner.into_any_element();
        }

        let resizing = self.result_resize.is_some();
        let divider = div()
            .id("sql-resize-result")
            .flex_shrink_0()
            .bg(if resizing {
                c(ACCENT_BLUE)
            } else {
                c(BG_CHROME)
            })
            .border_color(c(BORDER_STRONG))
            .when(side, |d| d.w(px(4.0)).h_full().border_l_1().cursor_col_resize())
            .when(!side, |d| d.h(px(4.0)).w_full().border_t_1().cursor_row_resize())
            .hover(|s| s.bg(c(ACCENT_BLUE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.result_resize = Some((dock, ev.position, size));
                    cx.stop_propagation();
                    cx.notify();
                }),
            );

        div()
            .flex()
            .min_w_0()
            .min_h_0()
            .flex_shrink_0()
            .when(side, |d| d.w(px(size)).h_full().flex_row())
            .when(!side, |d| d.h(px(size)).w_full().flex_col())
            .child(divider)
            .child(inner)
            .into_any_element()
    }

    pub(super) fn render_result_copy_actions(
        &self,
        result: Option<&aio_db::ide_db::QueryResult>,
        summary: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_rows = result.is_some_and(|r| !r.rows.is_empty());
        let view = cx.entity().downgrade();

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .when_some(summary.map(ToOwned::to_owned), |d, text| {
                d.child(
                    div()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(text),
                )
            })
            .when(has_rows, |d| {
                d.child(
                    Button::new("sql-result-export-menu")
                        .xsmall()
                        .ghost()
                        .h(px(22.0))
                        .px_1p5()
                        .rounded_sm()
                        .tooltip("复制或导出当前结果集")
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .child(icon(IconName::Copy, 11.0).text_color(c(TEXT_SECONDARY)))
                                .child("导出")
                                .child(icon(IconName::ChevronDown, 10.5).text_color(c(TEXT_MUTED))),
                        )
                        .dropdown_menu(move |menu, _, _| {
                            let v1 = view.clone();
                            let v2 = view.clone();
                            let v3 = view.clone();
                            let v4 = view.clone();
                            let v5 = view.clone();
                            menu.item(PopupMenuItem::new("复制单元格").on_click(
                                move |_, _, cx| {
                                    let _ = v1.update(cx, |this, cx| {
                                        this.copy_active_result(crate::views::sql::ResultCopyFormat::Cell, cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制当前行 (TSV)").on_click(
                                move |_, _, cx| {
                                    let _ = v2.update(cx, |this, cx| {
                                        this.copy_active_result(crate::views::sql::ResultCopyFormat::RowTsv, cx);
                                    });
                                },
                            ))
                            .separator()
                            .item(PopupMenuItem::new("复制为 CSV").on_click(
                                move |_, _, cx| {
                                    let _ = v3.update(cx, |this, cx| {
                                        this.copy_active_result(crate::views::sql::ResultCopyFormat::Csv, cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制为 JSON").on_click(
                                move |_, _, cx| {
                                    let _ = v4.update(cx, |this, cx| {
                                        this.copy_active_result(crate::views::sql::ResultCopyFormat::Json, cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制为 SQL INSERT").on_click(
                                move |_, _, cx| {
                                    let _ = v5.update(cx, |this, cx| {
                                        this.copy_active_result(crate::views::sql::ResultCopyFormat::SqlInsert, cx);
                                    });
                                },
                            ))
                            .min_w(px(160.0))
                        }),
                )
            })
    }

    pub(super) fn render_history_drawer(
        &self,
        drawer: &HistoryDrawerState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let query = self
            .f_history_filter
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let filtered: Vec<_> = drawer
            .entries
            .iter()
            .rev()
            .filter(|e| query.is_empty() || e.text.to_ascii_lowercase().contains(&query))
            .take(80)
            .collect();
        let sid_refresh = drawer.source_id.clone();

        div()
            .w(px(RightPaneSize::Compact.default_width()))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_STRONG))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Header aligned with SUBBAR_HEIGHT
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .min_w_0()
                            .child(icon(IconName::Clock, 13.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .truncate()
                                    .child(format!("执行历史 · {}", drawer.source_name)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("sql-hist-refresh")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("刷新历史记录"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.refresh_history_drawer(
                                            Some(sid_refresh.clone()),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(IconName::RefreshCw, 11.5)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("sql-hist-close")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("收起历史侧边栏"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.history_drawer = None;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::X, 12.5).text_color(c(TEXT_MUTED))),
                            ),
                    ),
            )
            .child(
                // Filter bar aligned with SQL_TOOLBAR_HEIGHT
                div()
                    .h(px(SQL_TOOLBAR_HEIGHT))
                    .px_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .child(compact_bar_input(&self.f_history_filter)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-hist-drawer-list")
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when(drawer.loading && filtered.is_empty(), |d| {
                        d.child(
                            div()
                                .py_6()
                                .text_center()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("加载历史记录中..."),
                        )
                    })
                    .when(!drawer.loading && filtered.is_empty(), |d| {
                        d.child(
                            div()
                                .py_6()
                                .text_center()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("暂无匹配的 SQL 执行历史"),
                        )
                    })
                    .children(filtered.into_iter().enumerate().map(|(ix, entry)| {
                        let sql_insert = entry.text.clone();
                        let sql_copy = entry.text.clone();
                        let preview = entry.text.replace('\n', " ");
                        div()
                            .id(SharedString::from(format!("sql-hist-item-{ix}")))
                            .p_2()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap_1p5()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let sid = this.active_tab().and_then(|t| t.source_id.clone());
                                let db = this.active_tab().and_then(|t| t.database.clone());
                                this.insert_sql_into_console(
                                    sid,
                                    db,
                                    sql_insert.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .truncate()
                                    .child(preview),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("sql-hist-copy-{ix}")))
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded_sm()
                                    .flex_shrink_0()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("复制 SQL"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            sql_copy.clone(),
                                        ));
                                        this.set_transient_notice("已复制历史 SQL", 2, cx);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Copy, 11.0).text_color(c(TEXT_MUTED))),
                            )
                    })),
            )
    }

    // -------------------------------------------------------------------------
    // Status Bar
    // -------------------------------------------------------------------------

}
