//! GPUI rendering for `SqlWorkbenchView` following `docs/UI-SYSTEM.md` and Islands Dark tokens.

mod context_menu;
mod dialogs;
mod engine_icons;
mod results;
mod schema_picker;
mod sidebar;

use aio_db::ide_db::DbColor;
use aio_db::{DbPreset, ResultPaneDock, TableClauseKind};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, Focusable as _, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};
use gpui_component::FocusableExt as _;
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, Input, InputState};
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollbarMode;
use gpui_component::table::DataTable;

use super::{SqlTab, SqlTabKind, SqlWorkbenchView};
use engine_icons::{db_engine_icon, db_source_icon};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_GREEN_BORDER,
    ACCENT_GREEN_TEXT, ACCENT_RED, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_ACTIVE,
    BG_CANVAS, BG_CARD, BG_CODE_HEADER, BG_FLOAT, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_FLOAT,
    BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, RADIUS_LG, RADIUS_MD, RADIUS_SM,
    SUBBAR_HEIGHT, SYN_ANNOTATION, SYN_FUNCTION, SYN_KEYWORD, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, compact_button, icon, text_caption, text_micro, tip,
};
use crate::ui::{control_inset_shadow, icon_action_trigger, island_frame, menu_item_row, menu_panel};
use crate::views::workspace_sidebar::SidebarLayout;
use results::ConsoleResultContext;

/// Shared height for the secondary toolbar row (Console toolbar, Table Data WHERE bar).
pub(super) const SQL_TOOLBAR_HEIGHT: f32 = 40.0;

struct TableClauseSegmentSpec {
    frame_id: &'static str,
    kw_id: &'static str,
    clear_id: &'static str,
    keyword: &'static str,
    kw_tooltip: &'static str,
    clear_tooltip: &'static str,
}

impl SqlWorkbenchView {
    pub fn render_workbench(
        &mut self,
        sidebar: Option<SidebarLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(self.result_resize.is_some(), |d| {
                d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.finish_result_resize(cx);
                        return;
                    }
                    this.resize_result_pane(ev.position, window);
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, cx| {
                        this.finish_result_resize(cx);
                    }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .when_some(sidebar, |d, layout| {
                        d.child(self.render_database_tree(layout, window, cx))
                    })
                    .child(
                        crate::ui::stage_island_row(sidebar.is_some())
                            .child(self.render_main_stage(window, cx))
                            .when_some(self.history_drawer.as_ref(), |d, drawer| {
                                d.child(self.render_history_drawer(drawer, window, cx))
                            }),
                    ),
            )
            .when_some(self.notice.clone(), |d, (msg, is_err)| {
                d.child(crate::ui::floating_toast_slot(
                    12.0,
                    crate::ui::floating_toast_card("sql-notice-toast", msg, is_err).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        }),
                    ),
                ))
            })
            .when_some(self.tree_context_menu.clone(), |d, menu| {
                d.child(self.render_tree_context_menu(menu, window, cx))
            })
            .when_some(self.schema_picker.clone(), |d, picker| {
                d.child(self.render_schema_picker(picker, window, cx))
            })
            .when_some(self.render_active_table_clause_completion(window, cx), |d, el| {
                d.child(el)
            })
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
    }

    // -------------------------------------------------------------------------
    // Left Database Explorer Tree (Sources -> Databases -> Schemas -> Tables -> Columns)
    // -------------------------------------------------------------------------


    fn render_main_stage(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.tabs.is_empty() {
            return island_frame(BG_CANVAS)
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_empty_stage(cx))
                .into_any_element();
        }
        let Some(tab) = self.active_tab() else {
            return island_frame(BG_CANVAS)
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_tab_bar(cx))
                .into_any_element();
        };

        if let SqlTabKind::Console {
            editor,
            result_sets,
            messages,
            last_message,
            last_error,
            bottom_tab,
            ..
        } = &tab.kind
        {
            let dock = self.store.result_dock;
            let side_dock = dock == ResultPaneDock::Right;
            let result_collapsed = self.store.result_collapsed;
            let result_maximized = self.result_maximized && !result_collapsed;
            let result_ctx = ConsoleResultContext {
                tab_id: &tab.id,
                result_sets,
                messages,
                last_message: last_message.as_deref(),
                last_error: last_error.as_deref(),
                bottom_tab: *bottom_tab,
            };

            if result_maximized {
                return island_frame(BG_CANVAS)
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(self.render_tab_bar(cx))
                    .child(self.render_console_toolbar(tab, cx))
                    .child(self.render_console_result_pane(result_ctx, window, cx))
                    .into_any_element();
            }

            let editor_island = island_frame(EDITOR_BG)
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(self.render_tab_bar(cx))
                .child(self.render_console_toolbar(tab, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h(px(100.0))
                        .min_w(px(200.0))
                        .pb_1()
                        .overflow_hidden()
                        .child(
                            Editor::new(editor)
                                .h(gpui::relative(1.0))
                                .size_full()
                                .appearance(false)
                                .bordered(false),
                        ),
                );

            return div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .when(!side_dock, |d| d.flex_col())
                .when(side_dock, |d| d.flex_row())
                .child(editor_island)
                .child(self.render_console_result_pane(result_ctx, window, cx))
                .into_any_element();
        }

        island_frame(BG_CANVAS)
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.render_tab_bar(cx))
            .child(self.render_non_console_tab(tab, window, cx))
            .into_any_element()
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_sources = !self.sources.is_empty();

        div()
            .flex_1()
            .w_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(
                div()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(RADIUS_LG))
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(crate::ui::surface_shadow())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(IconName::Database, 20.0).text_color(c(TEXT_SECONDARY))),
            )
            .child(
                div()
                    .text_size(crate::theme::text_subtitle())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(if has_sources {
                        "选择表或新建控制台"
                    } else {
                        "添加数据库连接"
                    }),
            )
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_MUTED))
                    .child(if has_sources {
                        "从左侧展开数据源查看表，或直接打开 SQL 控制台"
                    } else {
                        "支持 MySQL、PostgreSQL、ClickHouse、Redis 与 SQLite"
                    }),
            )
            .child(
                div()
                    .pt_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        compact_button("sql-empty-new-conn")
                            .h(px(32.0))
                            .px_3()
                            .icon(IconName::Plus)
                            .label("新建连接")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_connection_modal(DbPreset::Mysql, window, cx);
                            })),
                    )
                    .when(has_sources, |d| {
                        d.child(
                            compact_button("sql-empty-new-console")
                                .h(px(32.0))
                                .px_3()
                                .icon(IconName::Terminal)
                                .label("新建控制台")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_console(None, None, String::new(), window, cx);
                                })),
                        )
                    }),
            )
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(SUBBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .rounded_t(px(RADIUS_LG - 1.0))
            .bg(c(BG_CODE_HEADER))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2()
            .id("sql-tab-bar")
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_1()
            .children(self.tabs.iter().map(|tab| {
                let is_active = self.active_tab_id.as_deref() == Some(tab.id.as_str());
                let tid_sel = tab.id.clone();
                let tid_mid = tab.id.clone();
                let tid_close = tab.id.clone();
                let tab_icon_el = match tab.kind {
                    SqlTabKind::RedisBrowser(_) => {
                        db_engine_icon(DbPreset::Redis, 13.0).into_any_element()
                    }
                    SqlTabKind::Console { .. } => tab
                        .source_id
                        .as_deref()
                        .and_then(|sid| self.source_by_id(sid))
                        .map(|s| db_source_icon(s, 13.0))
                        .unwrap_or_else(|| {
                            icon(IconName::FileCode, 12.5)
                                .text_color(c(TEXT_SECONDARY))
                                .into_any_element()
                        }),
                    SqlTabKind::TableData { .. } => icon(IconName::Table, 12.5)
                        .text_color(c(ACCENT_BLUE))
                        .into_any_element(),
                    SqlTabKind::Ddl { .. } => icon(IconName::Code, 12.5)
                        .text_color(c(TEXT_SECONDARY))
                        .into_any_element(),
                };
                let src_color = tab
                    .source_id
                    .as_deref()
                    .and_then(|sid| self.source_by_id(sid))
                    .and_then(|s| s.color)
                    .map(db_color_hex);

                div()
                    .id(SharedString::from(format!("sql-tab-{}", tab.id)))
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(RADIUS_SM))
                    .flex_shrink_0()
                    .cursor_pointer()
                    .when(is_active, |d| {
                        d.bg(c(BG_ACTIVE))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                    })
                    .when(!is_active, |d| {
                        d.border_1()
                            .border_color(c(BG_CODE_HEADER))
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .font_family("JetBrains Mono")
                    .text_size(text_caption())
                    .line_height(crate::theme::lh_caption())
                    .text_color(if is_active {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            this.close_tab(&tid_mid, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.select_tab(tid_sel.clone(), window, cx);
                    }))
                    .when_some(src_color, |d, col| {
                        d.child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(c(col)))
                    })
                    .child(tab_icon_el)
                    .child(div().max_w(px(190.0)).truncate().child(tab.title.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("sql-tab-close-{}", tab.id)))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded_sm()
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.close_tab(&tid_close, cx);
                            }))
                            .child(icon(IconName::X, 10.0).text_color(c(TEXT_MUTED))),
                    )
            }))
            .child(
                icon_action_trigger("sql-tab-add", false)
                    .w(px(26.0))
                    .h(px(26.0))
                    .tooltip(tip("新建 SQL 控制台 (Ctrl+N)"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let sid = this.active_tab().and_then(|t| t.source_id.clone());
                        let db = this.active_tab().and_then(|t| t.database.clone());
                        this.open_new_console(sid, db, String::new(), window, cx);
                    }))
                    .child(icon(IconName::Plus, 13.5)),
            )
    }

    fn render_console_toolbar(&self, tab: &SqlTab, cx: &mut Context<Self>) -> impl IntoElement {
        let source = tab
            .source_id
            .as_deref()
            .and_then(|id| self.source_by_id(id));
        let is_manual_tx = tab
            .source_id
            .as_deref()
            .is_some_and(|id| self.manual_tx_sources.contains(id));

        let (available_dbs, total_db_count): (Vec<String>, usize) = tab
            .source_id
            .as_deref()
            .filter(|id| self.databases_by_source.contains_key(*id))
            .map(|id| {
                (
                    self.visible_databases_for_source(id),
                    self.all_databases_for_source(id).len(),
                )
            })
            .unwrap_or_default();

        let cur_src_id = tab.source_id.clone();
        let cur_src_name = source
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "选择数据源".to_owned());
        let cur_db = tab
            .database
            .clone()
            .or_else(|| available_dbs.first().cloned());

        let sources_menu_items: Vec<(String, String, Option<DbPreset>, String)> = self
            .sources
            .iter()
            .map(|s| {
                (
                    s.id.clone(),
                    s.name.clone(),
                    DbPreset::from_source(s),
                    DbPreset::badge_for_source(s).to_owned(),
                )
            })
            .collect();

        let history_open = self.history_drawer.is_some();
        let view_for_src = cx.entity().downgrade();
        let view_for_db = cx.entity().downgrade();
        let cur_src_for_src_menu = cur_src_id.clone();
        let cur_src_for_db_menu = cur_src_id.clone();
        let cur_db_for_menu = cur_db.clone();
        let dbs_for_menu = available_dbs.clone();

        let mut trigger_shrink_style = gpui::StyleRefinement::default();
        trigger_shrink_style.size.width = Some(gpui::relative(1.0).into());
        trigger_shrink_style.min_size.width = Some(px(0.0).into());

        let src_tooltip = format!("数据源：{cur_src_name}（点击切换）");
        let src_trigger = Button::new("sql-toolbar-source-dd")
            .xsmall()
            .ghost()
            .w_full()
            .min_w_0()
            .h(px(26.0))
            .px_2()
            .rounded(px(RADIUS_MD))
            .bg(c(BG_INPUT))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .shadow(control_inset_shadow())
            .overflow_hidden()
            .tooltip(src_tooltip)
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(if let Some(src) = source {
                                db_source_icon(src, 14.0)
                            } else {
                                icon(IconName::Database, 13.0)
                                    .text_color(c(TEXT_MUTED))
                                    .flex_shrink_0()
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if source.is_some() {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child(cur_src_name),
                            ),
                    )
                    .child(
                        icon(IconName::ChevronDown, 12.0)
                            .text_color(c(TEXT_MUTED))
                            .flex_shrink_0(),
                    ),
            );

        let src_popover = Popover::new("sql-toolbar-source-pop")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger_style(trigger_shrink_style.clone())
            .trigger(src_trigger)
            .content(move |_, _, cx| {
                let pop = cx.entity();
                menu_panel().w(px(236.0)).child(
                    div()
                        .id("sql-toolbar-src-scroll")
                        .max_h(px(280.0))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .when(sources_menu_items.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .px_2p5()
                                            .py_2()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child("暂无 SQL 数据源"),
                                    )
                                })
                                .children(sources_menu_items.iter().enumerate().map(
                                    |(i, (sid, sname, preset, badge))| {
                                        let checked =
                                            cur_src_for_src_menu.as_deref() == Some(sid.as_str());
                                        let sid = sid.clone();
                                        let view = view_for_src.clone();
                                        let pop = pop.clone();
                                        let icon_el = if let Some(p) = *preset {
                                            db_engine_icon(p, 15.0).into_any_element()
                                        } else {
                                            icon(IconName::Database, 13.5)
                                                .text_color(c(ACCENT_BLUE))
                                                .into_any_element()
                                        };
                                        menu_item_row(("sql-tb-src-opt", i), checked)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(icon_el)
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(sname.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(badge.clone()),
                                                    ),
                                            )
                                            .when(checked, |d| {
                                                d.child(
                                                    icon(IconName::Check, 13.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            })
                                            .on_click(move |_, window, cx| {
                                                pop.update(cx, |st, cx| st.dismiss(window, cx));
                                                let _ = view.update(cx, |this, cx| {
                                                    this.set_active_tab_source(
                                                        sid.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                });
                                            })
                                    },
                                )),
                        ),
                )
            });

        div()
            .h(px(SQL_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_CANVAS))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                // Left: Run / Cancel + History + Transaction mode
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(if tab.running {
                        div()
                            .id("sql-btn-cancel")
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(ACCENT_RED_BG))
                            .border_1()
                            .border_color(c(ACCENT_RED_BORDER))
                            .text_size(text_caption())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(ACCENT_RED_TEXT))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.cancel_active_query(cx);
                            }))
                            .child(icon(IconName::Square, 10.5))
                            .child("取消")
                            .into_any_element()
                    } else {
                        div()
                            .id("sql-btn-run")
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(ACCENT_GREEN_BG))
                            .border_1()
                            .border_color(c(ACCENT_GREEN_BORDER))
                            .hover(|s| s.bg(c(ACCENT_GREEN_BORDER)))
                            .tooltip(tip(
                                "选中时执行选中 SQL，未选中时执行全部 SQL (Ctrl+Enter)",
                            ))
                            .text_size(text_caption())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(ACCENT_GREEN_TEXT))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.run_active_console(window, cx);
                            }))
                            .child(icon(IconName::Play, 11.5))
                            .child("运行")
                            .into_any_element()
                    })
                    .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("sql-btn-history")
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(if history_open { BG_ACTIVE } else { BG_INPUT }))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .tooltip(tip("在右侧展开或收起 SQL 执行历史"))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_caption())
                            .font_weight(if history_open {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if history_open {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_history_drawer(window, cx);
                            }))
                            .child(icon(IconName::Clock, 12.5).text_color(if history_open {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_MUTED)
                            }))
                            .child("历史"),
                    )
                    .child(if is_manual_tx {
                        // Unified recessed manual-transaction capsule (calm Bento style:
                        // single track + subtle amber indicator dot + inline Commit / Rollback).
                        div()
                            .h(px(26.0))
                            .p(px(2.0))
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                div()
                                    .id("sql-btn-tx-mode")
                                    .h_full()
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("当前为手动事务模式，点击切换回自动提交"))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_manual_transaction(window, cx);
                                    }))
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(c(ACCENT_AMBER)),
                                    )
                                    .child("手动事务"),
                            )
                            .child(div().w(px(1.0)).h(px(12.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .id("sql-btn-commit")
                                    .h_full()
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .tooltip(tip("提交当前事务 (COMMIT)"))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.finish_transaction(true, window, cx);
                                    }))
                                    .child(
                                        icon(IconName::Check, 12.0).text_color(c(ACCENT_GREEN)),
                                    )
                                    .child("提交"),
                            )
                            .child(
                                div()
                                    .id("sql-btn-rollback")
                                    .h_full()
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                    .tooltip(tip("回滚当前事务 (ROLLBACK)"))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.finish_transaction(false, window, cx);
                                    }))
                                    .child(icon(IconName::Undo2, 11.5).text_color(c(ACCENT_RED)))
                                    .child("回滚"),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("sql-btn-tx-mode")
                            .h(px(26.0))
                            .px_2p5()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .tooltip(tip("切换自动提交 / 手动事务模式"))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_manual_transaction(window, cx);
                            }))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(c(ACCENT_GREEN)),
                            )
                            .child("自动提交")
                            .into_any_element()
                    }),
            )
            .child(
                // Right: Data Source & Database Popover selectors (shrink + truncate cleanly on narrow stages)
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_1p5()
                    .child(
                        div()
                            .min_w(px(68.0))
                            .max_w(px(200.0))
                            .flex_shrink(1.0)
                            .overflow_hidden()
                            .child(src_popover),
                    )
                    .when(cur_src_id.is_some(), |d| {
                        let has_db = cur_db.is_some();
                        let db_label = cur_db
                            .clone()
                            .unwrap_or_else(|| "选择数据库".to_owned());
                        let db_tooltip = if has_db {
                            format!("数据库：{db_label}（点击切换）")
                        } else {
                            "切换当前数据库 / Schema".to_owned()
                        };
                        let db_trigger = Button::new("sql-toolbar-db-dd")
                            .xsmall()
                            .ghost()
                            .w_full()
                            .min_w_0()
                            .h(px(26.0))
                            .px_2()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .overflow_hidden()
                            .tooltip(db_tooltip)
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                icon(IconName::Database, 12.5)
                                                    .flex_shrink_0()
                                                    .text_color(if has_db {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(text_caption())
                                                    .text_color(if has_db {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    })
                                                    .child(db_label),
                                            ),
                                    )
                                    .child(
                                        icon(IconName::ChevronDown, 12.0)
                                            .text_color(c(TEXT_MUTED))
                                            .flex_shrink_0(),
                                    ),
                            );

                        d.child(
                            div()
                                .min_w(px(64.0))
                                .max_w(px(156.0))
                                .flex_shrink(1.0)
                                .overflow_hidden()
                                .child(
                                    Popover::new("sql-toolbar-db-pop")
                                        .anchor(Anchor::TopRight)
                                        .appearance(false)
                                        .trigger_style(trigger_shrink_style.clone())
                                        .trigger(db_trigger)
                                .content(move |_, _, cx| {
                                    let pop = cx.entity();
                                    menu_panel().w(px(220.0)).child(
                                        div()
                                            .id("sql-toolbar-db-scroll")
                                            .max_h(px(300.0))
                                            .overflow_y_scroll()
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .when(dbs_for_menu.is_empty() && total_db_count == 0, |d| {
                                                        let sid = cur_src_for_db_menu.clone();
                                                        let view = view_for_db.clone();
                                                        let pop = pop.clone();
                                                        d.child(
                                                            menu_item_row("sql-tb-db-load", false)
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_2()
                                                                        .text_color(c(TEXT_SECONDARY))
                                                                        .child(icon(
                                                                            IconName::RefreshCw,
                                                                            13.0,
                                                                        ))
                                                                        .child("加载数据库列表..."),
                                                                )
                                                                .on_click(move |_, window, cx| {
                                                                    pop.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx)
                                                                    });
                                                                    if let Some(sid) = sid.clone() {
                                                                        let _ = view.update(
                                                                            cx,
                                                                            |this, cx| {
                                                                                this.expand_and_introspect_source(
                                                                                    sid, true,
                                                                                    window, cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    }
                                                                }),
                                                        )
                                                    })
                                                    .children(dbs_for_menu.iter().enumerate().map(
                                                        |(i, db_name)| {
                                                            let checked =
                                                                cur_db_for_menu.as_deref()
                                                                    == Some(db_name.as_str());
                                                            let db_click = db_name.clone();
                                                            let view = view_for_db.clone();
                                                            let pop = pop.clone();
                                                            menu_item_row(
                                                                ("sql-tb-db-opt", i),
                                                                checked,
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .child(
                                                                        icon(
                                                                            IconName::Database,
                                                                            13.0,
                                                                        )
                                                                        .text_color(if checked {
                                                                            c(ACCENT_BLUE)
                                                                        } else {
                                                                            c(TEXT_MUTED)
                                                                        }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .truncate()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .child(db_name.clone()),
                                                                    ),
                                                            )
                                                            .when(checked, |d| {
                                                                d.child(
                                                                    icon(IconName::Check, 13.0)
                                                                        .text_color(c(ACCENT_BLUE)),
                                                                )
                                                            })
                                                            .on_click(move |_, window, cx| {
                                                                pop.update(cx, |st, cx| {
                                                                    st.dismiss(window, cx)
                                                                });
                                                                let _ = view.update(
                                                                    cx,
                                                                    |this, cx| {
                                                                        this.set_active_tab_database(
                                                                            db_click.clone(),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            })
                                                        },
                                                    ))
                                                    .when(total_db_count > 1 || (total_db_count > 0 && dbs_for_menu.is_empty()), |d| {
                                                        let sid = cur_src_for_db_menu.clone();
                                                        let view = view_for_db.clone();
                                                        let pop = pop.clone();
                                                        let visible_count = dbs_for_menu.len();
                                                        d.when(!dbs_for_menu.is_empty(), |d| {
                                                            d.child(crate::ui::menu_divider())
                                                        })
                                                        .child(
                                                            menu_item_row("sql-tb-db-configure", false)
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_2()
                                                                        .text_color(c(ACCENT_BLUE))
                                                                        .child(icon(
                                                                            IconName::ListTree,
                                                                            13.0,
                                                                        ))
                                                                        .child(format!(
                                                                            "选择显示的数据库 ({visible_count}/{total_db_count})..."
                                                                        )),
                                                                )
                                                                .on_click(move |ev, window, cx| {
                                                                    pop.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx)
                                                                    });
                                                                    if let Some(sid) = sid.clone() {
                                                                        let pos = ev.position();
                                                                        let _ = view.update(
                                                                            cx,
                                                                            |this, cx| {
                                                                                this.open_schema_picker(
                                                                                    sid, pos,
                                                                                    window, cx,
                                                                                );
                                                                            },
                                                                        );
                                                                    }
                                                                }),
                                                        )
                                                    }),
                                            ),
                                    )
                                }),
                                ),
                        )
                    }),
            )
    }

    fn render_non_console_tab(
        &self,
        tab: &SqlTab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &tab.kind {
            SqlTabKind::Console { .. } => div().into_any_element(),
            SqlTabKind::TableData {
                source_id,
                database,
                schema,
                table_name,
                filter_input,
                order_input,
                offset,
                limit,
                table,
                last_meta,
                last_error,
                ..
            } => {
                let tid_prev = tab.id.clone();
                let tid_next = tab.id.clone();
                let tid_clear_where = tab.id.clone();
                let tid_clear_order = tab.id.clone();
                let tid_apply = tab.id.clone();
                let sid_ddl = source_id.clone();
                let db_ddl = database.clone().unwrap_or_default();
                let sc_ddl = schema.clone();
                let tn_ddl = table_name.clone();
                let has_prev = *offset > 0;
                let has_more = last_meta.is_some_and(|m| m.has_more);
                let page_no = (*offset / (*limit).max(1)) + 1;
                let sel_count = table.read(cx).delegate().selected_row_count();
                let summary = last_meta.map(|m| {
                    if sel_count > 0 {
                        format!(
                            "已选 {} 行（Ctrl+C 复制）· {} 行{} · {:.1} ms",
                            sel_count,
                            m.row_count,
                            if m.has_more { "+" } else { "" },
                            m.elapsed_ms
                        )
                    } else {
                        format!(
                            "{} 行{} · {:.1} ms",
                            m.row_count,
                            if m.has_more { "+" } else { "" },
                            m.elapsed_ms
                        )
                    }
                });

                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Unified DataGrip-style WHERE + ORDER BY query capsule
                    .child({
                        let where_focused = filter_input.read(cx).focus_handle(cx).is_focused(window);
                        let order_focused = order_input.read(cx).focus_handle(cx).is_focused(window);
                        let any_focused = where_focused || order_focused;
                        let has_rows = last_meta.is_some_and(|m| m.row_count > 0);
                        div()
                            .h(px(SQL_TOOLBAR_HEIGHT))
                            .px_3()
                            .flex_shrink_0()
                            .bg(c(BG_CANVAS))
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_5()
                            .child(
                                div()
                                    .id("sql-td-clause-bar")
                                    .flex_1()
                                    .min_w_0()
                                    .max_w(px(760.0))
                                    .h(px(26.0))
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(if any_focused {
                                        c(BORDER_STRONG)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .shadow(control_inset_shadow())
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div().flex_1().min_w(px(120.0)).h_full().child(
                                            self.render_table_clause_segment(
                                                TableClauseSegmentSpec {
                                                    frame_id: "sql-td-where-frame",
                                                    kw_id: "sql-td-where-kw",
                                                    clear_id: "sql-td-where-clear",
                                                    keyword: "WHERE",
                                                    kw_tooltip: "WHERE 过滤条件 · 支持字段补全 (Ctrl+Space)，回车生效",
                                                    clear_tooltip: "清空 WHERE 条件",
                                                },
                                                filter_input,
                                                tid_clear_where,
                                                window,
                                                cx,
                                            ),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .w(px(1.0))
                                            .h(px(14.0))
                                            .flex_shrink_0()
                                            .bg(c(BORDER_SUBTLE)),
                                    )
                                    .child(
                                        div()
                                            .w(gpui::relative(0.36))
                                            .min_w(px(170.0))
                                            .max_w(px(300.0))
                                            .h_full()
                                            .child(self.render_table_clause_segment(
                                                TableClauseSegmentSpec {
                                                    frame_id: "sql-td-order-frame",
                                                    kw_id: "sql-td-order-kw",
                                                    clear_id: "sql-td-order-clear",
                                                    keyword: "ORDER BY",
                                                    kw_tooltip: "ORDER BY 排序 · 支持多列如 gmt_time DESC, id ASC，回车生效",
                                                    clear_tooltip: "清空 ORDER BY 排序",
                                                },
                                                order_input,
                                                tid_clear_order,
                                                window,
                                                cx,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id("sql-td-apply")
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .ml_1()
                                            .mr(px(3.0))
                                            .flex_shrink_0()
                                            .rounded(px(RADIUS_SM))
                                            .cursor_pointer()
                                            .when(any_focused, |d| d.bg(c(ACCENT_GREEN_BG)))
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("执行筛选与排序 (Enter)"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(tab) = this
                                                    .tabs
                                                    .iter_mut()
                                                    .find(|t| t.id == tid_apply)
                                                    && let SqlTabKind::TableData {
                                                        offset,
                                                        clause_completion,
                                                        ..
                                                    } = &mut tab.kind
                                                {
                                                    *offset = 0;
                                                    *clause_completion = None;
                                                }
                                                this.reload_table_data_tab(
                                                    tid_apply.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(IconName::Play, 10.5).text_color(
                                                    if any_focused {
                                                        c(ACCENT_GREEN_TEXT)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    },
                                                ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .when_some(
                                        self.render_data_extractor_popover(
                                            "sql-td-extractor",
                                            has_rows,
                                            true,
                                            true,
                                            cx,
                                        ),
                                        |d, el| d.child(el),
                                    )
                                    .child(
                                        div()
                                            .id("sql-td-ddl")
                                            .h(px(26.0))
                                            .px_2p5()
                                            .rounded(px(RADIUS_MD))
                                            .flex_shrink_0()
                                            .cursor_pointer()
                                            .bg(c(BG_INPUT))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .shadow(control_inset_shadow())
                                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                            .tooltip(tip("查看建表 DDL"))
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.open_table_ddl_tab(
                                                    sid_ddl.clone(),
                                                    db_ddl.clone(),
                                                    sc_ddl.clone(),
                                                    tn_ddl.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(IconName::FileCode, 12.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                            .child("DDL"),
                                    ),
                            )
                    })
                    .when_some(last_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .bg(c(ACCENT_RED_BG))
                                .text_size(crate::theme::text_caption())
                                .line_height(crate::theme::lh_caption())
                                .text_color(c(ACCENT_RED))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .w_full()
                            .overflow_hidden()
                            .child(
                                DataTable::new(table)
                                    .small()
                                    .header_row_height(px(30.0))
                                    .stripe(false)
                                    .fixed_cols_border(true)
                                    .scrollbar_mode(ScrollbarMode::Always)
                                    .focus_ring(false)
                                    .bordered(false),
                            ),
                    )
                    // Unified Bento bottom status & pagination bar
                    .child(
                        div()
                            .h(px(38.0))
                            .px_3()
                            .flex_shrink_0()
                            .rounded_b(px(RADIUS_LG - 1.0))
                            .bg(c(BG_PANEL))
                            .border_t_1()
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
                                    .when_some(summary, |d, text| {
                                        d.child(
                                            div()
                                                .w(px(5.5))
                                                .h(px(5.5))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(c(ACCENT_GREEN)),
                                        )
                                        .child(
                                            div()
                                                .font_family("JetBrains Mono")
                                                .text_size(text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .truncate()
                                                .child(text),
                                        )
                                    }),
                            )
                            .child(
                                // Unified recessed pagination capsule matching toolbar style
                                div()
                                    .h(px(26.0))
                                    .p(px(2.0))
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .shadow(control_inset_shadow())
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("sql-td-prev")
                                            .h_full()
                                            .px_2()
                                            .rounded(px(RADIUS_SM))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(text_caption())
                                            .text_color(if has_prev {
                                                c(TEXT_SECONDARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .when(!has_prev, |d| d.opacity(0.45).cursor_default())
                                            .when(has_prev, |d| {
                                                d.cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(c(BG_HOVER))
                                                            .text_color(c(TEXT_PRIMARY))
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.page_table_data(
                                                                tid_prev.clone(),
                                                                false,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                            .child(icon(IconName::ChevronLeft, 12.0))
                                            .child("上一页"),
                                    )
                                    .child(
                                        div()
                                            .w(px(1.0))
                                            .h(px(12.0))
                                            .mx_0p5()
                                            .bg(c(BORDER_SUBTLE)),
                                    )
                                    .child(
                                        div()
                                            .px_2()
                                            .font_family("JetBrains Mono")
                                            .text_size(text_caption())
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("第 {page_no} 页")),
                                    )
                                    .child(
                                        div()
                                            .w(px(1.0))
                                            .h(px(12.0))
                                            .mx_0p5()
                                            .bg(c(BORDER_SUBTLE)),
                                    )
                                    .child(
                                        div()
                                            .id("sql-td-next")
                                            .h_full()
                                            .px_2()
                                            .rounded(px(RADIUS_SM))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(text_caption())
                                            .text_color(if has_more {
                                                c(TEXT_SECONDARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .when(!has_more, |d| d.opacity(0.45).cursor_default())
                                            .when(has_more, |d| {
                                                d.cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(c(BG_HOVER))
                                                            .text_color(c(TEXT_PRIMARY))
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.page_table_data(
                                                                tid_next.clone(),
                                                                true,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                            .child("下一页")
                                            .child(icon(IconName::ChevronRight, 12.0)),
                                    ),
                            ),
                    )
                    .into_any_element()
            }
            SqlTabKind::Ddl { editor } => div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(c(EDITOR_BG))
                .child(
                    Editor::new(editor)
                        .h(gpui::relative(1.0))
                        .size_full()
                        .appearance(false)
                        .bordered(false)
                        .readonly(true),
                )
                .into_any_element(),
            SqlTabKind::RedisBrowser(rb) => self.render_redis_tab(&tab.id, rb, tab.running, cx),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_table_clause_segment(
        &self,
        spec: TableClauseSegmentSpec,
        state: &gpui::Entity<InputState>,
        tab_id: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let focused = state.read(cx).focus_handle(cx).is_focused(window);
        let has_value = !state.read(cx).value().is_empty();
        let state_focus = state.clone();
        let state_clear = state.clone();

        div()
            .id(spec.frame_id)
            .size_full()
            .pl_2p5()
            .pr_1p5()
            .when(focused, |d| d.bg(c(BG_CARD)))
            .cursor_text()
            .flex()
            .items_center()
            .gap_2()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !state_focus.read(cx).focus_handle(cx).is_focused(window) {
                    state_focus.update(cx, |st, cx| st.focus(window, cx));
                }
            })
            .child(
                div()
                    .id(spec.kw_id)
                    .flex_shrink_0()
                    .font_family("JetBrains Mono")
                    .text_size(text_micro())
                    .line_height(px(14.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(SYN_KEYWORD))
                    .when(!focused && !has_value, |d| d.opacity(0.8))
                    .tooltip(tip(spec.kw_tooltip))
                    .child(spec.keyword),
            )
            .child(
                div().flex_1().min_w_0().font_family("JetBrains Mono").child(
                    Input::new(state)
                        .h(px(22.0))
                        .px_0()
                        .text_size(text_caption())
                        .appearance(false),
                ),
            )
            .when(has_value, |d| {
                d.child(
                    div()
                        .id(spec.clear_id)
                        .w(px(16.0))
                        .h(px(16.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                        .tooltip(tip(spec.clear_tooltip))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id)
                                && let SqlTabKind::TableData {
                                    offset,
                                    clause_completion,
                                    suppress_clause_completion,
                                    ..
                                } = &mut tab.kind
                            {
                                *offset = 0;
                                *clause_completion = None;
                                *suppress_clause_completion = true;
                            }
                            state_clear.update(cx, |st, cx| {
                                st.set_value("", window, cx);
                                st.focus(window, cx);
                            });
                            if let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id)
                                && let SqlTabKind::TableData {
                                    suppress_clause_completion,
                                    ..
                                } = &mut tab.kind
                            {
                                *suppress_clause_completion = false;
                            }
                            this.reload_table_data_tab(tab_id.clone(), window, cx);
                        }))
                        .child(icon(IconName::X, 10.5).text_color(c(TEXT_MUTED))),
                )
            })
    }

    fn render_active_table_clause_completion(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab_id = self.active_tab_id.clone()?;
        let (kind, selected_idx, comp) = self.table_clause_completion_for_tab(&tab_id, cx)?;
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let SqlTabKind::TableData {
            filter_input,
            order_input,
            ..
        } = &tab.kind
        else {
            return None;
        };
        let input = match kind {
            TableClauseKind::Where => filter_input,
            TableClauseKind::OrderBy => order_input,
        };
        let input_bounds = input.read(cx).input_bounds();
        let cursor_bounds = input.read(cx).cursor_layout().map(|(b, _)| b);

        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let panel_w = 310.0_f32;
        let approx_h = 250.0_f32;
        let raw_x = if let Some(cb) = cursor_bounds
            && f32::from(cb.origin.x) > 0.0
        {
            f32::from(cb.origin.x) - 8.0
        } else {
            f32::from(input_bounds.origin.x)
        };
        let raw_y = if f32::from(input_bounds.bottom()) > 0.0 {
            f32::from(input_bounds.bottom()) + 6.0
        } else if let Some(cb) = cursor_bounds
            && f32::from(cb.bottom()) > 0.0
        {
            f32::from(cb.bottom()) + 6.0
        } else {
            96.0
        };
        let x = raw_x.clamp(8.0, (vp_w - panel_w - 8.0).max(8.0));
        let y = raw_y.clamp(44.0, (vp_h - approx_h - 8.0).max(44.0));
        let pos = point(px(x), px(y));

        Some(
            deferred(
                anchored().position(pos).child(
                    div()
                        .id("sql-table-clause-completion")
                        .w(px(panel_w))
                        .rounded(px(RADIUS_LG))
                        .bg(c(BG_FLOAT))
                        .border_1()
                        .border_color(c(BORDER_FLOAT))
                        .shadow(crate::views::modals::modal_shadow())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("sql-table-clause-completion-scroll")
                                .max_h(px(216.0))
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .w_full()
                                        .p_1()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.0))
                                        .children(comp.items.into_iter().enumerate().map(
                                            |(idx, item)| {
                                                let active = idx == selected_idx;
                                                let tid = tab_id.clone();
                                                let lead = if item.primary_key {
                                                    icon(IconName::KeyRound, 11.5)
                                                        .text_color(c(SYN_ANNOTATION))
                                                } else if item.is_column {
                                                    icon(IconName::Table, 11.5)
                                                        .text_color(c(SYN_FUNCTION))
                                                } else {
                                                    icon(IconName::Code, 11.5)
                                                        .text_color(c(SYN_KEYWORD))
                                                };
                                                let comment_text = item
                                                    .comment
                                                    .as_deref()
                                                    .map(str::trim)
                                                    .filter(|s| !s.is_empty())
                                                    .map(ToOwned::to_owned);
                                                div()
                                                    .id(("sql-td-comp-item", idx))
                                                    .h(px(25.0))
                                                    .px_2()
                                                    .rounded(px(RADIUS_SM))
                                                    .cursor_pointer()
                                                    .bg(c(if active {
                                                        BG_ACTIVE
                                                    } else {
                                                        BG_FLOAT
                                                    }))
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_2()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.accept_table_clause_completion(
                                                                &tid, idx, window, cx,
                                                            );
                                                        }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .child(lead.flex_shrink_0())
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .font_family("JetBrains Mono")
                                                                    .text_size(text_caption())
                                                                    .font_weight(if active {
                                                                        FontWeight::MEDIUM
                                                                    } else {
                                                                        FontWeight::NORMAL
                                                                    })
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(item.label),
                                                            )
                                                            .when(item.primary_key, |d| {
                                                                d.child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .px_1()
                                                                        .rounded_sm()
                                                                        .bg(c(ACCENT_BLUE_BG))
                                                                        .text_size(text_micro())
                                                                        .text_color(c(ACCENT_BLUE))
                                                                        .child("PK"),
                                                                )
                                                            })
                                                            .when_some(comment_text, |d, cmt| {
                                                                d.child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .text_size(text_micro())
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .child(cmt),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .font_family("JetBrains Mono")
                                                            .text_size(text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(item.detail),
                                                    )
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .px_2p5()
                                .py_1()
                                .border_t_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(text_micro())
                                .text_color(c(TEXT_MUTED))
                                .child("↑↓ 选择 · Tab / Enter 插入 · Esc 关闭"),
                        ),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

pub(super) fn bottom_tab_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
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
        .flex()
        .items_center()
        .text_size(text_caption())
        .text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(on_click)
        .child(label)
}

pub(super) fn db_color_hex(color: DbColor) -> u32 {
    match color {
        DbColor::Red => ACCENT_RED,
        DbColor::Orange => 0xF59E0B,
        DbColor::Yellow => ACCENT_AMBER,
        DbColor::Green => ACCENT_GREEN,
        DbColor::Blue => ACCENT_BLUE,
        DbColor::Violet => 0xA855F7,
    }
}
