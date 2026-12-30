use aio_db::ResultPaneDock;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use gpui_component::FocusableExt as _;
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollbarMode;
use gpui_component::table::DataTable;

use super::bottom_tab_pill;
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD,
    BG_CODE_HEADER, BG_HOVER, BG_INPUT, BG_PANEL, BG_SIDEBAR, BORDER_STRONG, BORDER_SUBTLE,
    IconName, RADIUS_MD, RADIUS_SM, RightPaneSize, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon, text_caption, tip,
};
use crate::ui::{
    control_inset_shadow, ghost_pill_trigger, horizontal_trough_seam, icon_action_trigger,
    island_frame, menu_divider, menu_item_row, menu_panel, menu_section_header,
    search_filter_input, vertical_trough_seam,
};
use crate::views::sql::{
    BottomPaneTab, ConsoleResultSet, DataExtractor, HistoryDrawerState, SqlTabKind,
    SqlWorkbenchView,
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

        // Collapsed state: independent compact Bento island separated by an 8px dark trough.
        if collapsed {
            return self.render_collapsed_result_pane(
                side,
                result_sets.len(),
                switch_dock_icon,
                switch_dock_tip,
                cx,
            );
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
            let sel_count = rs.table.read(cx).delegate().selected_row_count();
            if sel_count > 0 {
                format!(
                    "已选 {} 行 · {} 行{} · {:.1} ms",
                    sel_count,
                    rs.meta.row_count,
                    if rs.meta.has_more { "+" } else { "" },
                    rs.meta.elapsed_ms
                )
            } else {
                format!(
                    "{} 行{} · {:.1} ms",
                    rs.meta.row_count,
                    if rs.meta.has_more { "+" } else { "" },
                    rs.meta.elapsed_ms
                )
            }
        });

        let tab_strip = self.render_console_result_tab_strip(
            tab_id,
            result_sets,
            messages.len(),
            last_error.is_some(),
            bottom_tab,
            cx,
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
            .gap_1()
            .child(
                icon_action_trigger("sql-res-switch-dock", false)
                    .w(px(24.0))
                    .h(px(24.0))
                    .tooltip(tip(switch_dock_tip))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_dock(cx);
                    }))
                    .child(icon(switch_dock_icon, 13.0)),
            )
            .child(
                icon_action_trigger("sql-res-maximize", maximized)
                    .w(px(24.0))
                    .h(px(24.0))
                    .tooltip(tip(if maximized {
                        "还原结果面板"
                    } else {
                        "最大化结果面板"
                    }))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_maximized(cx);
                    }))
                    .child(icon(
                        if maximized {
                            IconName::Minimize2
                        } else {
                            IconName::Maximize2
                        },
                        12.5,
                    )),
            )
            .child(
                icon_action_trigger("sql-res-collapse", false)
                    .w(px(24.0))
                    .h(px(24.0))
                    .tooltip(tip("收起结果面板"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_collapsed(cx);
                    }))
                    .child(icon(collapse_icon, 13.0)),
            );

        let body = match bottom_tab {
            BottomPaneTab::Result(_) => {
                if let Some(rs) = active_result_set {
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .w_full()
                        .pb_1p5()
                        .overflow_hidden()
                        .child(
                            DataTable::new(&rs.table)
                                .small()
                                .header_row_height(px(30.0))
                                .stripe(false)
                                .fixed_cols_border(true)
                                .scrollbar_mode(ScrollbarMode::Always)
                                .focus_ring(false)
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
                        .text_size(crate::theme::text_caption())
                        .line_height(crate::theme::lh_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("点击运行执行 SQL（选中时执行选中语句，未选中时执行全部并分标签展示）")
                        .into_any_element()
                }
            }
            BottomPaneTab::Message => {
                self.render_console_message_pane(messages, last_message, last_error, cx)
            }
        };

        let show_side_action_bar =
            side && (active_result_set.is_some() || active_summary.is_some());

        let header = div()
            .h(px(36.0))
            .px_3()
            .flex_shrink_0()
            .when(!maximized, |d| {
                d.rounded_t(px(crate::theme::RADIUS_LG - 1.0))
            })
            .bg(c(BG_CODE_HEADER))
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
                            active_result_set.is_some_and(|rs| rs.meta.row_count > 0),
                            active_summary.as_deref(),
                            cx,
                        ))
                    })
                    .child(panel_controls),
            );

        let inner_content = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .when(show_side_action_bar, |d| {
                d.child(
                    div()
                        .h(px(30.0))
                        .px_3()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .overflow_hidden()
                        .child(self.render_result_copy_actions(
                            active_result_set.is_some_and(|rs| rs.meta.row_count > 0),
                            active_summary.as_deref(),
                            cx,
                        )),
                )
            })
            .child(body);

        if maximized {
            return inner_content.into_any_element();
        }

        let resizing = self.result_resize.is_some();
        let trough_seam = if side {
            vertical_trough_seam("sql-resize-result", "sql-result-seam", resizing)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.result_resize = Some((dock, ev.position, size));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element()
        } else {
            horizontal_trough_seam("sql-resize-result", "sql-result-seam", resizing)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.result_resize = Some((dock, ev.position, size));
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element()
        };

        let result_island = island_frame(BG_CANVAS)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(inner_content);

        div()
            .flex()
            .min_w_0()
            .min_h_0()
            .flex_shrink_0()
            .when(side, |d| d.w(px(size + 8.0)).h_full().flex_row())
            .when(!side, |d| d.h(px(size + 8.0)).w_full().flex_col())
            .child(trough_seam)
            .child(result_island)
            .into_any_element()
    }

    fn render_collapsed_result_pane(
        &self,
        side: bool,
        result_count: usize,
        switch_dock_icon: IconName,
        switch_dock_tip: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summary_text = if result_count > 0 {
            format!("结果面板 · {result_count} 个结果集")
        } else {
            "结果面板（已收起）".to_owned()
        };
        if side {
            return island_frame(BG_SIDEBAR)
                .ml_2()
                .w(px(36.0))
                .h_full()
                .flex_shrink_0()
                .py_2()
                .items_center()
                .gap_1p5()
                .child(
                    icon_action_trigger("sql-res-expand-side", false)
                        .w(px(26.0))
                        .h(px(26.0))
                        .tooltip(tip("展开结果面板"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_result_collapsed(cx);
                        }))
                        .child(icon(IconName::ChevronLeft, 13.5)),
                )
                .child(
                    icon_action_trigger("sql-res-dock-collapsed-side", false)
                        .w(px(26.0))
                        .h(px(26.0))
                        .tooltip(tip(switch_dock_tip))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle_result_dock(cx);
                        }))
                        .child(icon(switch_dock_icon, 13.0)),
                )
                .into_any_element();
        }
        island_frame(BG_SIDEBAR)
            .mt_2()
            .h(px(34.0))
            .w_full()
            .flex_shrink_0()
            .px_3()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("sql-res-expand-bottom")
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_caption())
                    .text_color(c(TEXT_SECONDARY))
                    .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_result_collapsed(cx);
                    }))
                    .child(icon(IconName::ChevronUp, 12.5).text_color(c(TEXT_MUTED)))
                    .child(summary_text),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        icon_action_trigger("sql-res-dock-collapsed-bottom", false)
                            .w(px(24.0))
                            .h(px(24.0))
                            .tooltip(tip(switch_dock_tip))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_result_dock(cx);
                            }))
                            .child(icon(switch_dock_icon, 12.5)),
                    )
                    .child(
                        ghost_pill_trigger("sql-res-expand-bottom-btn", false)
                            .h(px(22.0))
                            .px_2()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_result_collapsed(cx);
                            }))
                            .child("展开"),
                    ),
            )
            .into_any_element()
    }

    fn render_console_result_tab_strip(
        &self,
        tab_id: &str,
        result_sets: &[ConsoleResultSet],
        messages_len: usize,
        has_error: bool,
        bottom_tab: BottomPaneTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab_id_empty = tab_id.to_owned();
        let tab_id_msg = tab_id.to_owned();
        let msg_label = if has_error {
            "消息 (!)".to_owned()
        } else if messages_len > 1 {
            format!("消息 ({messages_len})")
        } else {
            "消息".to_owned()
        };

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
                    rs.meta.row_count,
                    if rs.meta.has_more { "+" } else { "" }
                );
                let sql_tip = rs.sql.clone();
                tab_strip = tab_strip.child(
                    div()
                        .id(SharedString::from(format!("sql-bt-res-{}", rs.id)))
                        .h(px(24.0))
                        .px_2()
                        .rounded(px(RADIUS_SM))
                        .flex_shrink_0()
                        .cursor_pointer()
                        .when(active, |d| {
                            d.bg(c(BG_ACTIVE))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .shadow(control_inset_shadow())
                        })
                        .when(!active, |d| {
                            d.border_1()
                                .border_color(c(BG_CODE_HEADER))
                                .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                        })
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(sql_tip.clone()).build(window, cx)
                        })
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(text_caption())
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

        let msg_active = bottom_tab == BottomPaneTab::Message;
        tab_strip
            .child(div().w(px(1.0)).h(px(12.0)).flex_shrink_0().bg(c(BORDER_SUBTLE)))
            .child(
                div()
                    .id("sql-bt-msg")
                    .h(px(24.0))
                    .px_2()
                    .rounded(px(RADIUS_SM))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .when(msg_active, |d| {
                        d.bg(c(BG_ACTIVE))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                    })
                    .when(!msg_active, |d| {
                        d.border_1()
                            .border_color(c(BG_CODE_HEADER))
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                    })
                    .flex()
                    .items_center()
                    .text_size(text_caption())
                    .text_color(if has_error {
                        c(ACCENT_RED)
                    } else if msg_active {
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
            )
    }

    fn render_console_message_pane(
        &self,
        messages: &[String],
        last_message: Option<&str>,
        last_error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .id("sql-message-scroll")
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .p_3()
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
                                            .text_size(crate::theme::text_caption())
                                            .line_height(crate::theme::lh_caption())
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
                                            .child(
                                                icon(IconName::Copy, 11.0).text_color(c(ACCENT_RED)),
                                            ),
                                    ),
                            )
                        })
                        .when_some(last_message.map(ToOwned::to_owned), |d, msg| {
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption())
                                                .line_height(crate::theme::lh_caption())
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
                    }),
            )
            .into_any_element()
    }

    pub(super) fn render_result_copy_actions(
        &self,
        has_rows: bool,
        summary: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .when_some(summary.map(ToOwned::to_owned), |d, text| {
                d.child(
                    div()
                        .font_family("JetBrains Mono")
                        .text_size(text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(text),
                )
            })
            .when_some(
                self.render_data_extractor_popover(
                    "sql-result-extractor",
                    has_rows,
                    false,
                    false,
                    cx,
                ),
                |d, el| d.child(el),
            )
    }

    /// DataGrip-style unified Data Extractor + Export control (`[ SQL Inserts ▾ | ↓ 导出 ]`):
    /// - Left dropdown picks the active format used by `Ctrl+C` and Export
    /// - Right button exports selected rows (or all loaded rows) to a file in the active format
    pub(super) fn render_data_extractor_popover(
        &self,
        id_prefix: &'static str,
        has_rows: bool,
        capsule_style: bool,
        show_when_empty: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !has_rows && !show_when_empty {
            return None;
        }
        let active = self.data_extractor;
        let view = cx.entity().downgrade();
        let trigger_id = SharedString::from(format!("{id_prefix}-menu"));
        let pop_id = SharedString::from(format!("{id_prefix}-pop"));
        let export_id = SharedString::from(format!("{id_prefix}-export-file"));

        let trigger = Button::new(trigger_id)
            .xsmall()
            .ghost()
            .h(px(if capsule_style { 22.0 } else { 24.0 }))
            .px_2()
            .rounded(px(RADIUS_SM))
            .tooltip(format!(
                "数据提取格式：{}（Ctrl+C 复制选中行 / 点击右侧导出）",
                active.label()
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_caption())
                    .text_color(c(TEXT_PRIMARY))
                    .child(active.label())
                    .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
            );

        let popover = Popover::new(pop_id)
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let make_item = |ext: DataExtractor, ix: usize| {
                    let selected = active == ext;
                    let p = pop.clone();
                    let v = view.clone();
                    menu_item_row((id_prefix, ix), selected)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(selected, |d| {
                                            d.child(
                                                icon(IconName::Check, 13.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_color(if selected {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .child(ext.label()),
                                ),
                        )
                        .on_click(move |_, window, cx| {
                            p.update(cx, |st, cx| st.dismiss(window, cx));
                            let _ = v.update(cx, |this, cx| {
                                this.set_data_extractor(ext, window, cx);
                            });
                        })
                };

                menu_panel()
                    .w(px(196.0))
                    .child(menu_section_header("SQL", None))
                    .children(
                        DataExtractor::SQL_GROUP
                            .into_iter()
                            .enumerate()
                            .map(|(i, ext)| make_item(ext, i + 1)),
                    )
                    .child(menu_divider())
                    .child(menu_section_header("文本与结构", None))
                    .children(
                        DataExtractor::TEXT_GROUP
                            .into_iter()
                            .enumerate()
                            .map(|(i, ext)| make_item(ext, i + 10)),
                    )
            });

        let export_tip = if has_rows {
            format!("按 {} 格式导出到文件", active.label())
        } else {
            "当前无数据可导出".to_owned()
        };
        if capsule_style {
            Some(
                div()
                    .h(px(26.0))
                    .p(px(2.0))
                    .rounded(px(RADIUS_MD))
                    .flex_shrink_0()
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(control_inset_shadow())
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(popover)
                    .child(div().w(px(1.0)).h(px(12.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id(export_id)
                            .h_full()
                            .px_2()
                            .rounded(px(RADIUS_SM))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_caption())
                            .text_color(if has_rows {
                                c(TEXT_SECONDARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(export_tip.clone())
                                    .build(window, cx)
                            })
                            .when(!has_rows, |d| d.opacity(0.45).cursor_default())
                            .when(has_rows, |d| {
                                d.cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export_active_result_to_file(window, cx);
                                    }))
                            })
                            .child(icon(IconName::Download, 12.0).text_color(c(TEXT_MUTED)))
                            .child("导出"),
                    )
                    .into_any_element(),
            )
        } else {
            Some(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(popover)
                    .child(
                        icon_action_trigger(export_id, false)
                            .h(px(24.0))
                            .px_2()
                            .w_auto()
                            .gap_1()
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(export_tip.clone())
                                    .build(window, cx)
                            })
                            .when(!has_rows, |d| d.opacity(0.45).cursor_default())
                            .when(has_rows, |d| {
                                d.on_click(cx.listener(|this, _, window, cx| {
                                    this.export_active_result_to_file(window, cx);
                                }))
                            })
                            .child(icon(IconName::Download, 12.0))
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("导出"),
                            ),
                    )
                    .into_any_element(),
            )
        }
    }

    pub(super) fn render_history_drawer(
        &self,
        drawer: &HistoryDrawerState,
        window: &Window,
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

        crate::ui::island_frame(BG_PANEL)
            .ml_2()
            .w(px(RightPaneSize::Compact.default_width()))
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .child(
                // Header aligned with SUBBAR_HEIGHT
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .flex_shrink_0()
                    .rounded_t(px(crate::theme::RADIUS_LG - 1.0))
                    .bg(c(BG_PANEL))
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
                        icon_action_trigger("sql-hist-close", false)
                            .w(px(24.0))
                            .h(px(24.0))
                            .tooltip(tip("收起历史侧边栏"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_drawer = None;
                                cx.notify();
                            }))
                            .child(icon(IconName::X, 13.0)),
                    ),
            )
            .child(
                div()
                    .px_2p5()
                    .py_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(search_filter_input(
                        "sql-hist-filter-frame",
                        "sql-hist-filter-clear",
                        &self.f_history_filter,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-hist-drawer-list")
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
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
                    ),
            )
    }
}
