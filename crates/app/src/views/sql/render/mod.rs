//! GPUI rendering for `SqlWorkbenchView` following `docs/UI-SYSTEM.md` and Islands Dark tokens.

mod dialogs;
mod results;
mod sidebar;

use aio_db::ide_db::DbColor;
use aio_db::{DbPreset, RedisDeployMode, ResultPaneDock};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseMoveEvent,
    MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, Input, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::table::DataTable;

use super::{SqlTab, SqlTabKind, SqlWorkbenchView};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, STATUSBAR_HEIGHT, SUBBAR_HEIGHT,
    SYN_KEYWORD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon,
    matched_dropdown_menu, tip,
};
use crate::views::workspace_sidebar::SidebarFrame;
use results::ConsoleResultContext;

/// Shared height for the secondary toolbar row (left filter bar, right SQL Console toolbar,
/// and right Table Data WHERE bar) so horizontal hairlines stay pixel-aligned across panes.
pub(super) const SQL_TOOLBAR_HEIGHT: f32 = 36.0;

impl SqlWorkbenchView {
    pub fn render_workbench(
        &mut self,
        sidebar: Option<SidebarFrame>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sidebar_closed = sidebar.is_none();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CHROME))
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
                    .when_some(sidebar, |d, frame| {
                        d.child(frame.wrap(self.render_database_tree(cx)))
                    })
                    .child(
                        crate::ui::island_surface()
                            .when(sidebar_closed, |d| d.ml_2())
                            .flex_row()
                            .child(self.render_main_stage(window, cx))
                            .when_some(self.history_drawer.as_ref(), |d, drawer| {
                                d.child(self.render_history_drawer(drawer, cx))
                            }),
                    ),
            )
            .child(self.render_status_bar(cx))
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
    }

    // -------------------------------------------------------------------------
    // Left Database Explorer Tree (Sources -> Databases -> Schemas -> Tables -> Columns)
    // -------------------------------------------------------------------------


    fn render_main_stage(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(self.tabs.is_empty(), |d| d.child(self.render_empty_stage(cx)))
            .when(!self.tabs.is_empty(), |d| {
                d.child(self.render_tab_bar(cx)).when_some(
                    self.active_tab(),
                    |d, tab| d.child(self.render_active_tab(tab, window, cx)),
                )
            })
    }

    fn render_empty_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_sources = !self.sources.is_empty();
        let kbd = |key: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .px_1p5()
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(crate::theme::fs(10.5))
                        .text_color(c(TEXT_SECONDARY))
                        .child(key),
                )
                .child(
                    div()
                        .text_size(crate::theme::fs(11.5))
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
        };

        div()
            .flex_1()
            .w_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_5()
            .px_6()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(px(10.0))
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Database, 18.0).text_color(c(ACCENT_BLUE))),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::fs(18.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("SQL 数据库工作台"),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::fs(12.5))
                            .text_color(c(TEXT_MUTED))
                            .child("MySQL · TiDB · PostgreSQL · ClickHouse · Redis · SQLite — 虚拟滚动结果集与一键复用 SSH 隧道"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        action_button("sql-empty-new-conn")
                            .primary()
                            .icon(IconName::Plus)
                            .label("新建数据库连接")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_connection_modal(DbPreset::Mysql, window, cx);
                            })),
                    )
                    .when(has_sources, |d| {
                        d.child(
                            action_button("sql-empty-new-console")
                                .secondary()
                                .icon(IconName::Terminal)
                                .label("新建 SQL 控制台")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_console(None, None, String::new(), window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(kbd("Ctrl Enter", "执行当前语句"))
                    .child(kbd("Ctrl Shift Enter", "执行全部"))
                    .child(kbd("Ctrl N", "新建控制台"))
                    .child(kbd("Alt 1", "数据库树")),
            )
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(SUBBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_1p5()
            .id("sql-tab-bar")
            .overflow_x_scroll()
            .flex()
            .items_center()
            .gap_1()
            .children(self.tabs.iter().map(|tab| {
                let is_active = self.active_tab_id.as_deref() == Some(tab.id.as_str());
                let tid_sel = tab.id.clone();
                let tid_close = tab.id.clone();
                let tab_icon = match tab.kind {
                    SqlTabKind::Console { .. } => IconName::FileCode,
                    SqlTabKind::TableData { .. } => IconName::Table,
                    SqlTabKind::Ddl { .. } => IconName::Code,
                    SqlTabKind::RedisBrowser(_) => IconName::Database,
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
                    .rounded_sm()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .bg(if is_active { c(EDITOR_BG) } else { c(BG_CHROME) })
                    .border_1()
                    .border_color(if is_active {
                        c(BORDER_STRONG)
                    } else {
                        c(BG_CHROME)
                    })
                    .hover(|s| s.bg(if is_active { c(EDITOR_BG) } else { c(BG_HOVER) }))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_xs()
                    .text_color(if is_active {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_tab(tid_sel.clone(), cx);
                    }))
                    .when_some(src_color, |d, col| {
                        d.child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(c(col)))
                    })
                    .child(icon(tab_icon, 12.0).text_color(c(TEXT_SECONDARY)))
                    .child(tab.title.clone())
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
                div()
                    .id("sql-tab-add")
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded_sm()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip("新建 SQL 控制台 (Ctrl+N)"))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let sid = this.active_tab().and_then(|t| t.source_id.clone());
                        let db = this.active_tab().and_then(|t| t.database.clone());
                        this.open_new_console(sid, db, String::new(), window, cx);
                    }))
                    .child(icon(IconName::Plus, 13.0).text_color(c(TEXT_SECONDARY))),
            )
    }

    fn render_active_tab(
        &self,
        tab: &SqlTab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &tab.kind {
            SqlTabKind::Console {
                editor,
                result_sets,
                messages,
                last_message,
                last_error,
                bottom_tab,
                ..
            } => {
                let source = tab
                    .source_id
                    .as_deref()
                    .and_then(|id| self.source_by_id(id));
                let is_manual_tx = tab
                    .source_id
                    .as_deref()
                    .is_some_and(|id| self.manual_tx_sources.contains(id));

                let available_dbs: Vec<String> = tab
                    .source_id
                    .as_deref()
                    .and_then(|id| self.databases_by_source.get(id))
                    .map(|d| d.names.clone())
                    .unwrap_or_default();

                let cur_src_id = tab.source_id.clone();
                let cur_src_name = source
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| "选择数据源".to_owned());
                let cur_db = tab
                    .database
                    .clone()
                    .or_else(|| available_dbs.first().cloned());

                let sources_menu_items: Vec<(String, String, String)> = self
                    .sources
                    .iter()
                    .map(|s| {
                        (
                            s.id.clone(),
                            s.name.clone(),
                            DbPreset::badge_for_source(s).to_owned(),
                        )
                    })
                    .collect();

                let dock = self.store.result_dock;
                let side_dock = dock == ResultPaneDock::Right;
                let result_collapsed = self.store.result_collapsed;
                let result_maximized = self.result_maximized && !result_collapsed;
                let history_open = self.history_drawer.is_some();
                let view_for_src = cx.entity().downgrade();
                let view_for_db = cx.entity().downgrade();
                let cur_src_for_src_menu = cur_src_id.clone();
                let cur_src_for_db_menu = cur_src_id.clone();
                let cur_db_for_menu = cur_db.clone();
                let dbs_for_menu = available_dbs.clone();

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // IDEA / DataGrip style console toolbar (pixel-aligned with left filter bar)
                    .child(
                        div()
                            .h(px(SQL_TOOLBAR_HEIGHT))
                            .w_full()
                            .flex_shrink_0()
                            .bg(c(EDITOR_BG))
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .px_2p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                // Left: Single Run button + History drawer + Tx mode (IDEA layout)
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(if tab.running {
                                        div()
                                            .id("sql-btn-cancel")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(c(ACCENT_RED_BG))
                                            .text_xs()
                                            .text_color(c(ACCENT_RED))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_active_query(cx);
                                            }))
                                            .child(icon(IconName::Square, 10.5))
                                            .child("取消")
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id("sql-btn-run")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(c(ACCENT_GREEN_BG))
                                            .hover(|s| s.bg(c(crate::theme::ACCENT_GREEN_BORDER)))
                                            .tooltip(tip("选中时执行选中 SQL，未选中时执行全部 SQL (Ctrl+Enter)"))
                                            .text_xs()
                                            .text_color(c(ACCENT_GREEN))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_active_console(window, cx);
                                            }))
                                            .child(icon(IconName::Play, 11.0))
                                            .child("运行")
                                            .into_any_element()
                                    })
                                    .child(div().w(px(1.0)).h(px(14.0)).bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .id("sql-btn-history")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if history_open {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(EDITOR_BG)
                                            })
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("在右侧展开或收起 SQL 执行历史"))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(crate::theme::fs(11.5))
                                            .text_color(if history_open {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_history_drawer(window, cx);
                                            }))
                                            .child(icon(IconName::Clock, 12.0))
                                            .child("历史"),
                                    )
                                    .child(div().w(px(1.0)).h(px(14.0)).bg(c(BORDER_SUBTLE)))
                                    .child(
                                        div()
                                            .id("sql-btn-tx-mode")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if is_manual_tx {
                                                c(ACCENT_AMBER_BG)
                                            } else {
                                                c(EDITOR_BG)
                                            })
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("切换自动提交 / 手动事务模式"))
                                            .flex()
                                            .items_center()
                                            .text_size(crate::theme::fs(11.5))
                                            .text_color(if is_manual_tx {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_manual_transaction(window, cx);
                                            }))
                                            .child(if is_manual_tx {
                                                "事务: 手动"
                                            } else {
                                                "事务: 自动"
                                            }),
                                    )
                                    .when(is_manual_tx, |d| {
                                        d.child(
                                            div()
                                                .id("sql-btn-commit")
                                                .h(px(22.0))
                                                .px_1p5()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(c(ACCENT_GREEN_BG))
                                                .text_size(crate::theme::fs(11.0))
                                                .text_color(c(ACCENT_GREEN))
                                                .flex()
                                                .items_center()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.finish_transaction(true, window, cx);
                                                }))
                                                .child("Commit"),
                                        )
                                        .child(
                                            div()
                                                .id("sql-btn-rollback")
                                                .h(px(22.0))
                                                .px_1p5()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(c(ACCENT_RED_BG))
                                                .text_size(crate::theme::fs(11.0))
                                                .text_color(c(ACCENT_RED))
                                                .flex()
                                                .items_center()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.finish_transaction(false, window, cx);
                                                }))
                                                .child("Rollback"),
                                        )
                                    }),
                            )
                            .child(
                                // Right: IDEA-style Data Source dropdown + Database dropdown (matched width)
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(matched_dropdown_menu(
                                        Button::new("sql-toolbar-source-dd")
                                            .xsmall()
                                            .ghost()
                                            .min_w(px(150.0))
                                            .h(px(24.0))
                                            .px_2()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .rounded_sm()
                                            .tooltip("切换当前控制台的数据源")
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .text_xs()
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
                                                            .child(
                                                                icon(IconName::Database, 11.5)
                                                                    .text_color(c(ACCENT_BLUE)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .child(cur_src_name),
                                                            ),
                                                    )
                                                    .child(
                                                        icon(IconName::ChevronDown, 11.0)
                                                            .text_color(c(TEXT_MUTED)),
                                                    ),
                                            ),
                                        false,
                                        160.0,
                                        move |mut menu, _, _| {
                                            if sources_menu_items.is_empty() {
                                                menu = menu.item(
                                                    PopupMenuItem::new("暂无 SQL 数据源")
                                                        .disabled(true),
                                                );
                                            } else {
                                                for (sid, sname, badge) in &sources_menu_items {
                                                    let checked = cur_src_for_src_menu.as_deref()
                                                        == Some(sid.as_str());
                                                    let sid = sid.clone();
                                                    let label = format!("{sname} ({badge})");
                                                    let view = view_for_src.clone();
                                                    menu = menu.item(
                                                        PopupMenuItem::new(label)
                                                            .checked(checked)
                                                            .on_click(move |_, window, cx| {
                                                                let _ = view.update(
                                                                    cx,
                                                                    |this, cx| {
                                                                        this.set_active_tab_source(
                                                                            sid.clone(),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            }),
                                                    );
                                                }
                                            }
                                            menu.max_h(px(280.0)).scrollable(true)
                                        },
                                    ))
                                    .when(cur_src_id.is_some(), |d| {
                                        let db_label = cur_db
                                            .clone()
                                            .unwrap_or_else(|| "选择数据库".to_owned());
                                        d.child(matched_dropdown_menu(
                                            Button::new("sql-toolbar-db-dd")
                                                .xsmall()
                                                .ghost()
                                                .min_w(px(136.0))
                                                .h(px(24.0))
                                                .px_2()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .rounded_sm()
                                                .tooltip("切换当前数据库 / Schema")
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_1()
                                                        .text_xs()
                                                        .text_color(c(TEXT_SECONDARY))
                                                        .child(div().truncate().child(db_label))
                                                        .child(
                                                            icon(IconName::ChevronDown, 11.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                            false,
                                            140.0,
                                            move |mut menu, _, _| {
                                                if dbs_for_menu.is_empty() {
                                                    if let Some(sid) = cur_src_for_db_menu.clone() {
                                                        let view = view_for_db.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new("加载数据库列表...")
                                                                .on_click(move |_, window, cx| {
                                                                    let _ = view.update(
                                                                        cx,
                                                                        |this, cx| {
                                                                            this.expand_and_introspect_source(
                                                                                sid.clone(),
                                                                                true,
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    );
                                                                }),
                                                        );
                                                    }
                                                } else {
                                                    for db_name in &dbs_for_menu {
                                                        let checked = cur_db_for_menu.as_deref()
                                                            == Some(db_name.as_str());
                                                        let db_name_click = db_name.clone();
                                                        let view = view_for_db.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new(db_name.clone())
                                                                .checked(checked)
                                                                .on_click(move |_, window, cx| {
                                                                    let _ = view.update(
                                                                        cx,
                                                                        |this, cx| {
                                                                            this.set_active_tab_database(
                                                                                db_name_click.clone(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        },
                                                                    );
                                                                }),
                                                        );
                                                    }
                                                }
                                                menu.max_h(px(320.0)).scrollable(true)
                                            },
                                        ))
                                    }),
                            ),
                    )
                    // Resizable Editor + Result split container (Bottom or Right dock)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .w_full()
                            .flex()
                            .when(!side_dock, |d| d.flex_col())
                            .when(side_dock, |d| d.flex_row())
                            .overflow_hidden()
                            .when(!result_maximized, |d| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_h(px(100.0))
                                        .min_w(px(200.0))
                                        .bg(c(EDITOR_BG))
                                        .overflow_hidden()
                                        .child(
                                            Editor::new(editor)
                                                .h(gpui::relative(1.0))
                                                .size_full()
                                                .appearance(false)
                                                .bordered(false),
                                        ),
                                )
                            })
                            .child(self.render_console_result_pane(
                                ConsoleResultContext {
                                    tab_id: &tab.id,
                                    result_sets,
                                    messages,
                                    last_message: last_message.as_deref(),
                                    last_error: last_error.as_deref(),
                                    bottom_tab: *bottom_tab,
                                },
                                window,
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            SqlTabKind::TableData {
                source_id,
                database,
                schema,
                table_name,
                filter_input,
                offset,
                limit,
                table,
                last_result,
                last_error,
                ..
            } => {
                let tid_reload = tab.id.clone();
                let tid_prev = tab.id.clone();
                let tid_next = tab.id.clone();
                let sid_ddl = source_id.clone();
                let db_ddl = database.clone().unwrap_or_default();
                let sc_ddl = schema.clone();
                let tn_ddl = table_name.clone();
                let has_prev = *offset > 0;
                let has_more = last_result.as_ref().is_some_and(|r| r.has_more);
                let page_no = (*offset / (*limit).max(1)) + 1;
                let summary = last_result.as_ref().map(|r| {
                    format!(
                        "第 {page_no} 页 · {} 行{} · {:.1} ms",
                        r.rows.len(),
                        if r.has_more { "+" } else { "" },
                        r.elapsed_ms
                    )
                });

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Table Data WHERE filter & pagination toolbar (pixel-aligned with left filter bar)
                    .child(
                        div()
                            .h(px(SQL_TOOLBAR_HEIGHT))
                            .px_2p5()
                            .flex_shrink_0()
                            .bg(c(EDITOR_BG))
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(SYN_KEYWORD))
                                    .child("WHERE"),
                            )
                            .child(div().flex_1().min_w_0().child(compact_bar_input(filter_input)))
                            .child(
                                div()
                                    .id("sql-td-refresh")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(c(BG_CARD))
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.reload_table_data_tab(tid_reload.clone(), window, cx);
                                    }))
                                    .child(icon(IconName::RefreshCw, 11.5))
                                    .child("查询"),
                            )
                            .child(
                                div()
                                    .id("sql-td-ddl")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .text_xs()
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
                                    .child("DDL"),
                            ),
                    )
                    .when_some(last_error.clone(), |d, err| {
                        d.child(
                            div()
                                .px_3()
                                .py_1p5()
                                .bg(c(ACCENT_RED_BG))
                                .text_xs()
                                .text_color(c(ACCENT_RED))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .bg(c(EDITOR_BG))
                            .child(
                                DataTable::new(table)
                                    .small()
                                    .stripe(true)
                                    .bordered(false),
                            ),
                    )
                    // Pagination + export bar
                    .child(
                        div()
                            .h(px(30.0))
                            .px_2p5()
                            .flex_shrink_0()
                            .bg(c(BG_CHROME))
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("sql-td-prev")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .when(has_prev, |d| {
                                                d.cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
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
                                            .flex()
                                            .items_center()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(if has_prev {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child("上一页"),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(format!("第 {page_no} 页")),
                                    )
                                    .child(
                                        div()
                                            .id("sql-td-next")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .when(has_more, |d| {
                                                d.cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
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
                                            .flex()
                                            .items_center()
                                            .text_size(crate::theme::fs(11.0))
                                            .text_color(if has_more {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child("下一页"),
                                    ),
                            )
                            .child(self.render_result_copy_actions(
                                last_result.as_deref(),
                                summary.as_deref(),
                                cx,
                            )),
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


    fn render_status_bar(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let active_id = self.active_tab().and_then(|t| t.source_id.as_deref());
        let active_label = active_id.and_then(|id| {
            self.source_by_id(id)
                .map(|s| format!("{} ({})", s.name, DbPreset::badge_for_source(s)))
                .or_else(|| {
                    self.redis_source_by_id(id).map(|r| {
                        format!(
                            "{} ({})",
                            r.name,
                            if r.mode == RedisDeployMode::Cluster {
                                "Redis Cluster"
                            } else {
                                "Redis"
                            }
                        )
                    })
                })
        });
        let connected = active_id.is_some_and(|id| self.connected_sources.contains(id));
        let total_sources = self.sources.len() + self.store.redis_sources.len();

        div()
            .h(px(STATUSBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2p5()
            .flex()
            .items_center()
            .justify_between()
            .text_size(crate::theme::fs(11.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_shrink_0()
                            .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(c(
                                if connected {
                                    ACCENT_GREEN
                                } else if active_label.is_some() {
                                    ACCENT_AMBER
                                } else {
                                    TEXT_MUTED
                                },
                            )))
                            .child(
                                div()
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(active_label.unwrap_or_else(|| "未选择数据源".into())),
                            ),
                    )
                    .when_some(self.notice.clone(), |d, (msg, is_err)| {
                        d.child(div().w(px(1.0)).h(px(12.0)).bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .truncate()
                                    .text_color(if is_err {
                                        c(ACCENT_RED)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(msg),
                            )
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_color(c(TEXT_MUTED))
                    .child(format!("{total_sources} 个数据源")),
            )
    }

    // -------------------------------------------------------------------------
    // Overlays / Modals
    // -------------------------------------------------------------------------

}

pub(super) fn compact_bar_input(state: &gpui::Entity<InputState>) -> impl IntoElement {
    div()
        .w_full()
        .h(px(24.0))
        .px_2()
        .rounded(px(5.0))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .flex()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(Input::new(state).xsmall().appearance(false)),
        )
}

pub(super) fn field_label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(crate::theme::fs(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(text)
}

pub(super) fn toggle_chip(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(24.0))
        .px_2()
        .rounded_sm()
        .cursor_pointer()
        .bg(if active { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
        .border_1()
        .border_color(if active {
            c(ACCENT_BLUE)
        } else {
            c(BORDER_SUBTLE)
        })
        .flex()
        .items_center()
        .gap_1()
        .text_size(crate::theme::fs(11.0))
        .text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(on_click)
        .child(if active { "✓" } else { "○" })
        .child(label)
}

pub(super) fn bottom_tab_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(22.0))
        .px_2()
        .rounded_sm()
        .flex_shrink_0()
        .cursor_pointer()
        .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .items_center()
        .text_size(crate::theme::fs(11.0))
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
