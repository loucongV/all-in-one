//! DataGrip-style 3-level cascading menus ("三联动") for the SQL Database Explorer:
//! - Toolbar `+` menu: Query Console / Data Source > [All DbPresets] / From URL / From File
//! - Instance / Database / Table / Redis right-click context menus with cascading `新建 >` -> `数据源 >`

use aio_db::ide_db::DbDriver;
use aio_db::{ConnectionType, DbPreset};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, anchored,
    deferred, div, point, px,
};

use super::engine_icons::db_engine_icon;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_RED, BG_INPUT, BORDER_SUBTLE, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, text_micro,
};
use crate::ui::{
    menu_danger_row, menu_divider, menu_hint, menu_item_row, menu_label, menu_panel,
    menu_section_header,
};
use crate::views::sql::{
    SqlOverlay, SqlTreeContextMenu, SqlTreeMenuTarget, SqlTreeSubmenu, SqlWorkbenchView,
};

impl SqlWorkbenchView {
    pub(super) fn render_tree_context_menu(
        &self,
        menu: SqlTreeContextMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let approx_h = match &menu.target {
            SqlTreeMenuTarget::AddNew => 200.0,
            SqlTreeMenuTarget::Source { .. } => 300.0,
            SqlTreeMenuTarget::Database { .. } => 210.0,
            SqlTreeMenuTarget::Table { .. } => 240.0,
            SqlTreeMenuTarget::RedisSource { .. } => 160.0,
        };
        let x = f32::from(menu.position.x).clamp(8.0, (vp_w - 230.0).max(8.0));
        let y = f32::from(menu.position.y).clamp(44.0, (vp_h - approx_h - 16.0).max(44.0));
        let pos = point(px(x), px(y));

        let level1 = self.build_level1_menu(&menu, cx);
        let level2 = self.build_level2_menu(&menu, cx);
        let level3 = self.build_level3_menu(&menu, cx);

        deferred(
            div()
                .id("sql-tree-ctx-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.tree_context_menu = None;
                        cx.notify();
                    }),
                )
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    anchored().position(pos).child(
                        div()
                            .id("sql-tree-ctx-cluster")
                            .flex()
                            .items_start()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .child(level1)
                            .when_some(level2, |d, el| d.child(el))
                            .when_some(level3, |d, el| d.child(el)),
                    ),
                ),
        )
        .with_priority(3)
    }

    fn set_submenu(&mut self, sub: Option<SqlTreeSubmenu>, cx: &mut Context<Self>) {
        if let Some(m) = &mut self.tree_context_menu
            && m.submenu != sub
        {
            m.submenu = sub;
            cx.notify();
        }
    }

    fn build_level1_menu(
        &self,
        menu: &SqlTreeContextMenu,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match &menu.target {
            SqlTreeMenuTarget::AddNew => {
                let ds_open = menu.submenu == Some(SqlTreeSubmenu::AddDataSource);
                self.append_datasource_creation_items(
                    menu_panel()
                        .w(px(212.0))
                        .child(
                            menu_item_row("sql-add-console", false)
                                .on_hover(cx.listener(|this, hovered, _, cx| {
                                    if *hovered {
                                        this.set_submenu(None, cx);
                                    }
                                }))
                                .child(menu_label(IconName::Terminal, TEXT_SECONDARY, "SQL 控制台"))
                                .child(menu_hint("Ctrl+N"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.tree_context_menu = None;
                                    let sid = this.active_tab().and_then(|t| t.source_id.clone());
                                    let db = this.active_tab().and_then(|t| t.database.clone());
                                    this.open_new_console(sid, db, String::new(), window, cx);
                                })),
                        )
                        .child(menu_divider()),
                    "add",
                    ds_open,
                    SqlTreeSubmenu::AddDataSource,
                    None,
                    cx,
                )
                .into_any_element()
            }
            SqlTreeMenuTarget::Source { sid, name } => {
                let new_open = matches!(
                    menu.submenu,
                    Some(SqlTreeSubmenu::InstanceNew | SqlTreeSubmenu::InstanceNewDataSource)
                );
                let connected = self.connected_sources.contains(sid);
                let sid_refresh = sid.clone();
                let sid_schemas = sid.clone();
                let schemas_pos = menu.position;
                let sid_edit = sid.clone();
                let sid_hist = sid.clone();
                let sid_copy = sid.clone();
                let sid_disc = sid.clone();
                let sid_del = sid.clone();
                let name_del = name.clone();

                menu_panel()
                    .w(px(206.0))
                    .child(
                        menu_item_row("sql-ctx-src-new", new_open)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                            }))
                            .child(menu_label(IconName::Plus, ACCENT_BLUE, "新建"))
                            .child(icon(IconName::ChevronRight, 12.5).text_color(c(TEXT_MUTED))),
                    )
                    .child(menu_divider())
                    .child(
                        menu_item_row("sql-ctx-src-refresh", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(
                                IconName::RefreshCw,
                                TEXT_SECONDARY,
                                "刷新元数据",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.expand_and_introspect_source(
                                    sid_refresh.clone(),
                                    true,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-src-schemas", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(
                                IconName::ListTree,
                                TEXT_SECONDARY,
                                "选择显示的数据库",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_schema_picker(
                                    sid_schemas.clone(),
                                    schemas_pos,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-src-edit", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(
                                IconName::Settings,
                                TEXT_SECONDARY,
                                "连接属性",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_edit_connection_modal(&sid_edit, window, cx);
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-src-history", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(IconName::Clock, TEXT_SECONDARY, "查询历史"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.refresh_history_drawer(Some(sid_hist.clone()), window, cx);
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-src-copy", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制连接地址"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                if let Some(src) = this.source_by_id(&sid_copy) {
                                    let text = if !src.url.is_empty() {
                                        src.url.clone()
                                    } else if let Some(file) = src.file.as_ref() {
                                        file.to_path_buf().to_string_lossy().into_owned()
                                    } else if let Some(port) = src.port {
                                        format!("{}:{port}", src.host)
                                    } else {
                                        src.host.clone()
                                    };
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    this.set_transient_notice("已复制连接地址", 2, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .when(connected, |d| {
                        d.child(
                            menu_item_row("sql-ctx-src-disconnect", false)
                                .on_hover(cx.listener(|this, hovered, _, cx| {
                                    if *hovered {
                                        this.set_submenu(None, cx);
                                    }
                                }))
                                .child(menu_label(IconName::Plug, ACCENT_AMBER, "断开连接"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tree_context_menu = None;
                                    this.disconnect_source(sid_disc.clone(), cx);
                                })),
                        )
                    })
                    .child(menu_divider())
                    .child(
                        menu_danger_row("sql-ctx-src-del")
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(IconName::Trash, ACCENT_RED, "删除连接"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                this.overlay = Some(SqlOverlay::ConfirmDeleteSource {
                                    source_id: sid_del.clone(),
                                    source_name: name_del.clone(),
                                    is_redis: false,
                                });
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
            SqlTreeMenuTarget::Database { sid, db_name } => {
                let new_open = matches!(
                    menu.submenu,
                    Some(SqlTreeSubmenu::InstanceNew | SqlTreeSubmenu::InstanceNewDataSource)
                );
                let sid_ref = sid.clone();
                let db_ref = db_name.clone();
                let sid_hide = sid.clone();
                let db_hide = db_name.clone();
                let db_copy = db_name.clone();
                let sid_drop = sid.clone();
                let db_drop = db_name.clone();

                menu_panel()
                    .w(px(206.0))
                    .child(
                        menu_item_row("sql-ctx-db-new", new_open)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                            }))
                            .child(menu_label(IconName::Plus, ACCENT_BLUE, "新建"))
                            .child(icon(IconName::ChevronRight, 12.5).text_color(c(TEXT_MUTED))),
                    )
                    .child(menu_divider())
                    .child(
                        menu_item_row("sql-ctx-db-refresh", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(IconName::RefreshCw, TEXT_SECONDARY, "刷新此库"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.refresh_database_node(
                                    sid_ref.clone(),
                                    db_ref.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-db-copy", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(None, cx);
                                }
                            }))
                            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制库名"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                cx.write_to_clipboard(ClipboardItem::new_string(db_copy.clone()));
                                this.set_transient_notice("已复制数据库名称", 2, cx);
                                cx.notify();
                            })),
                    )
                    .when(!db_name.is_empty(), |d| {
                        d.child(
                            menu_item_row("sql-ctx-db-hide", false)
                                .on_hover(cx.listener(|this, hovered, _, cx| {
                                    if *hovered {
                                        this.set_submenu(None, cx);
                                    }
                                }))
                                .child(menu_label(IconName::EyeOff, TEXT_SECONDARY, "隐藏此库"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tree_context_menu = None;
                                    this.hide_database_in_tree(&sid_hide, &db_hide, cx);
                                })),
                        )
                    })
                    .when(!db_name.is_empty(), |d| {
                        d.child(menu_divider()).child(
                            menu_danger_row("sql-ctx-db-drop")
                                .on_hover(cx.listener(|this, hovered, _, cx| {
                                    if *hovered {
                                        this.set_submenu(None, cx);
                                    }
                                }))
                                .child(menu_label(IconName::Trash, ACCENT_RED, "删除库 (DROP)"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.tree_context_menu = None;
                                    let driver = this.driver_for_source(&sid_drop);
                                    let sql = format!(
                                        "DROP DATABASE {};\n",
                                        sql_quote_ident(driver, &db_drop)
                                    );
                                    this.open_new_console(
                                        Some(sid_drop.clone()),
                                        Some(db_drop.clone()),
                                        sql,
                                        window,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .into_any_element()
            }
            SqlTreeMenuTarget::Table {
                sid,
                db_name,
                schema,
                table_name,
            } => {
                let (sid1, db1, sc1, tn1) = (
                    sid.clone(),
                    db_name.clone(),
                    schema.clone(),
                    table_name.clone(),
                );
                let (sid2, db2, sc2, tn2) = (
                    sid.clone(),
                    db_name.clone(),
                    schema.clone(),
                    table_name.clone(),
                );
                let (sid3, db3, sc3, tn3) = (
                    sid.clone(),
                    db_name.clone(),
                    schema.clone(),
                    table_name.clone(),
                );
                let tn_copy = table_name.clone();
                let (sid_sel, sc_sel, tn_sel) = (sid.clone(), schema.clone(), table_name.clone());
                let (sid_drop, db_drop, sc_drop, tn_drop) = (
                    sid.clone(),
                    db_name.clone(),
                    schema.clone(),
                    table_name.clone(),
                );

                menu_panel()
                    .w(px(206.0))
                    .child(
                        menu_item_row("sql-ctx-tbl-data", false)
                            .child(menu_label(IconName::Table, ACCENT_BLUE, "查看表数据"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_table_data_tab(
                                    sid1.clone(),
                                    db1.clone(),
                                    sc1.clone(),
                                    tn1.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-tbl-ddl", false)
                            .child(menu_label(IconName::FileCode, TEXT_SECONDARY, "查看建表 DDL"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_table_ddl_tab(
                                    sid2.clone(),
                                    db2.clone(),
                                    sc2.clone(),
                                    tn2.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-tbl-select", false)
                            .child(menu_label(
                                IconName::Terminal,
                                TEXT_SECONDARY,
                                "在控制台查询",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                let driver = this.driver_for_source(&sid3);
                                let target = sql_qualify_table(driver, &sc3, &tn3);
                                let sql = format!("{}\n", sql_select_top_100(driver, &target));
                                this.open_new_console(
                                    Some(sid3.clone()),
                                    (!db3.is_empty()).then_some(db3.clone()),
                                    sql,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(menu_divider())
                    .child(
                        menu_item_row("sql-ctx-tbl-copy", false)
                            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制表名"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                cx.write_to_clipboard(ClipboardItem::new_string(tn_copy.clone()));
                                this.set_transient_notice("已复制表名", 2, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-tbl-copy-select", false)
                            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制 SELECT 语句"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                let driver = this.driver_for_source(&sid_sel);
                                let target = sql_qualify_table(driver, &sc_sel, &tn_sel);
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    sql_select_top_100(driver, &target),
                                ));
                                this.set_transient_notice("已复制 SELECT 语句", 2, cx);
                                cx.notify();
                            })),
                    )
                    .child(menu_divider())
                    .child(
                        menu_danger_row("sql-ctx-tbl-drop")
                            .child(menu_label(IconName::Trash, ACCENT_RED, "删除表 (DROP)"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                let driver = this.driver_for_source(&sid_drop);
                                let target = sql_qualify_table(driver, &sc_drop, &tn_drop);
                                let sql = format!("DROP TABLE {target};\n");
                                this.open_new_console(
                                    Some(sid_drop.clone()),
                                    (!db_drop.is_empty()).then_some(db_drop.clone()),
                                    sql,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .into_any_element()
            }
            SqlTreeMenuTarget::RedisSource { rid, name } => {
                let rid_open = rid.clone();
                let rid_edit = rid.clone();
                let rid_copy = rid.clone();
                let rid_del = rid.clone();
                let name_del = name.clone();

                menu_panel()
                    .w(px(196.0))
                    .child(
                        menu_item_row("sql-ctx-redis-open", false)
                            .child(menu_label(IconName::Terminal, ACCENT_BLUE, "打开键值浏览器"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_redis_tab(rid_open.clone(), window, cx);
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-redis-edit", false)
                            .child(menu_label(IconName::Settings, TEXT_SECONDARY, "连接属性"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_edit_redis_connection_modal(&rid_edit, window, cx);
                            })),
                    )
                    .child(
                        menu_item_row("sql-ctx-redis-copy", false)
                            .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制连接地址"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                if let Some(r) =
                                    this.store.redis_sources.iter().find(|s| s.id == rid_copy)
                                {
                                    let text = format!("{}:{}", r.host, r.port);
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    this.set_transient_notice("已复制 Redis 连接地址", 2, cx);
                                }
                                cx.notify();
                            })),
                    )
                    .child(menu_divider())
                    .child(
                        menu_danger_row("sql-ctx-redis-del")
                            .child(menu_label(IconName::Trash, ACCENT_RED, "删除连接"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tree_context_menu = None;
                                this.overlay = Some(SqlOverlay::ConfirmDeleteSource {
                                    source_id: rid_del.clone(),
                                    source_name: name_del.clone(),
                                    is_redis: true,
                                });
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    fn build_level2_menu(
        &self,
        menu: &SqlTreeContextMenu,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match menu.submenu? {
            SqlTreeSubmenu::AddDataSource => Some(self.build_engine_picker_menu("add", cx)),
            SqlTreeSubmenu::InstanceNew | SqlTreeSubmenu::InstanceNewDataSource => {
                let (sid, db) = match &menu.target {
                    SqlTreeMenuTarget::Source { sid, .. } => (Some(sid.clone()), None),
                    SqlTreeMenuTarget::Database { sid, db_name } => (
                        Some(sid.clone()),
                        (!db_name.is_empty()).then_some(db_name.clone()),
                    ),
                    _ => return None,
                };
                let ds_open = menu.submenu == Some(SqlTreeSubmenu::InstanceNewDataSource);
                let (sid_con, db_con) = (sid.clone(), db.clone());
                let (sid_tbl, db_tbl) = (sid.clone(), db.clone());
                let (sid_view, db_view) = (sid.clone(), db.clone());
                let (sid_db, db_db) = (sid.clone(), db.clone());

                let panel = menu_panel()
                    .w(px(212.0))
                    .child(
                        menu_item_row("sql-l2-console", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .child(menu_label(
                                IconName::Terminal,
                                TEXT_SECONDARY,
                                "SQL 控制台",
                            ))
                            .child(menu_hint("Ctrl+N"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                this.open_new_console(
                                    sid_con.clone(),
                                    db_con.clone(),
                                    String::new(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(menu_divider())
                    .child(
                        menu_item_row("sql-l2-table", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .child(menu_label(IconName::Table, TEXT_SECONDARY, "新建表 (Table)"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                let driver = sid_tbl
                                    .as_deref()
                                    .map(|id| this.driver_for_source(id))
                                    .unwrap_or(DbDriver::Mysql);
                                let sql = sql_create_table_template(driver).to_owned();
                                this.open_new_console(
                                    sid_tbl.clone(),
                                    db_tbl.clone(),
                                    sql,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-l2-view", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .child(menu_label(IconName::Eye, TEXT_SECONDARY, "新建视图 (View)"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                let sql = "CREATE VIEW new_view AS\nSELECT 1 AS id;\n".to_owned();
                                this.open_new_console(
                                    sid_view.clone(),
                                    db_view.clone(),
                                    sql,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        menu_item_row("sql-l2-schema", false)
                            .on_hover(cx.listener(|this, hovered, _, cx| {
                                if *hovered {
                                    this.set_submenu(Some(SqlTreeSubmenu::InstanceNew), cx);
                                }
                            }))
                            .child(menu_label(
                                IconName::Database,
                                TEXT_SECONDARY,
                                "新建库 / Schema",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tree_context_menu = None;
                                let driver = sid_db
                                    .as_deref()
                                    .map(|id| this.driver_for_source(id))
                                    .unwrap_or(DbDriver::Mysql);
                                let sql = sql_create_database_template(driver).to_owned();
                                this.open_new_console(
                                    sid_db.clone(),
                                    db_db.clone(),
                                    sql,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(menu_divider());

                Some(
                    self.append_datasource_creation_items(
                        panel,
                        "l2",
                        ds_open,
                        SqlTreeSubmenu::InstanceNewDataSource,
                        Some(SqlTreeSubmenu::InstanceNew),
                        cx,
                    )
                    .into_any_element(),
                )
            }
        }
    }

    fn build_level3_menu(
        &self,
        menu: &SqlTreeContextMenu,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if menu.submenu == Some(SqlTreeSubmenu::InstanceNewDataSource) {
            Some(self.build_engine_picker_menu("l3", cx))
        } else {
            None
        }
    }

    fn build_engine_picker_menu(
        &self,
        prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        menu_panel()
            .w(px(200.0))
            .child(menu_section_header("数据库引擎", Some(DbPreset::ALL.len())))
            .child(
                div()
                    .id(SharedString::from(format!("sql-engine-menu-scroll-{prefix}")))
                    .max_h(px(340.0))
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(DbPreset::ALL.into_iter().enumerate().map(|(i, preset)| {
                                menu_item_row((prefix, i), false)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(db_engine_icon(preset, 16.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(preset.label()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .px_1p5()
                                            .py(px(1.0))
                                            .rounded_sm()
                                            .bg(c(BG_INPUT))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(preset.short_tag()),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.tree_context_menu = None;
                                        this.open_new_connection_modal(preset, window, cx);
                                    }))
                            })),
                    ),
            )
            .into_any_element()
    }

    fn driver_for_source(&self, sid: &str) -> DbDriver {
        self.source_by_id(sid)
            .map(|s| s.driver)
            .unwrap_or(DbDriver::Mysql)
    }

    fn append_datasource_creation_items(
        &self,
        panel: Div,
        prefix: &'static str,
        ds_open: bool,
        ds_submenu: SqlTreeSubmenu,
        sibling_submenu: Option<SqlTreeSubmenu>,
        cx: &mut Context<Self>,
    ) -> Div {
        panel
            .child(
                menu_item_row(SharedString::from(format!("sql-{prefix}-datasource")), ds_open)
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered {
                            this.set_submenu(Some(ds_submenu), cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_submenu(Some(ds_submenu), cx);
                    }))
                    .child(menu_label(IconName::Database, ACCENT_BLUE, "数据源"))
                    .child(icon(IconName::ChevronRight, 12.5).text_color(c(TEXT_MUTED))),
            )
            .child(
                menu_item_row(SharedString::from(format!("sql-{prefix}-from-url")), false)
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered {
                            this.set_submenu(sibling_submenu, cx);
                        }
                    }))
                    .child(menu_label(
                        IconName::Link2,
                        TEXT_SECONDARY,
                        "从 URL 新建数据源",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tree_context_menu = None;
                        this.open_new_connection_modal_with_type(
                            DbPreset::Mysql,
                            ConnectionType::UrlOnly,
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                menu_item_row(SharedString::from(format!("sql-{prefix}-from-file")), false)
                    .on_hover(cx.listener(move |this, hovered, _, cx| {
                        if *hovered {
                            this.set_submenu(sibling_submenu, cx);
                        }
                    }))
                    .child(menu_label(
                        IconName::FolderOpen,
                        TEXT_SECONDARY,
                        "从文件新建 (SQLite)",
                    ))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.tree_context_menu = None;
                        this.open_new_connection_modal(DbPreset::Sqlite, window, cx);
                    })),
            )
    }
}

fn sql_quote_ident(driver: DbDriver, ident: &str) -> String {
    match driver {
        DbDriver::Mysql | DbDriver::Clickhouse => format!("`{}`", ident.replace('`', "``")),
        DbDriver::SqlServer => format!("[{}]", ident.replace(']', "]]")),
        DbDriver::Postgres
        | DbDriver::Sqlite
        | DbDriver::Oracle
        | DbDriver::Snowflake
        | DbDriver::Jdbc => format!("\"{}\"", ident.replace('"', "\"\"")),
    }
}

fn sql_qualify_table(driver: DbDriver, schema: &str, table: &str) -> String {
    if schema.trim().is_empty() {
        sql_quote_ident(driver, table)
    } else {
        format!(
            "{}.{}",
            sql_quote_ident(driver, schema),
            sql_quote_ident(driver, table)
        )
    }
}

fn sql_select_top_100(driver: DbDriver, qualified_table: &str) -> String {
    match driver {
        DbDriver::SqlServer => format!("SELECT TOP 100 * FROM {qualified_table};"),
        DbDriver::Oracle => {
            format!("SELECT * FROM {qualified_table} FETCH FIRST 100 ROWS ONLY;")
        }
        _ => format!("SELECT * FROM {qualified_table} LIMIT 100;"),
    }
}

fn sql_create_table_template(driver: DbDriver) -> &'static str {
    match driver {
        DbDriver::Postgres => {
            "CREATE TABLE new_table (\n    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,\n    created_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP\n);\n"
        }
        DbDriver::Sqlite => {
            "CREATE TABLE new_table (\n    id INTEGER PRIMARY KEY AUTOINCREMENT,\n    created_at TEXT DEFAULT CURRENT_TIMESTAMP\n);\n"
        }
        DbDriver::SqlServer => {
            "CREATE TABLE new_table (\n    id BIGINT IDENTITY(1,1) PRIMARY KEY,\n    created_at DATETIME2 DEFAULT SYSUTCDATETIME()\n);\n"
        }
        DbDriver::Oracle => {
            "CREATE TABLE new_table (\n    id NUMBER GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,\n    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP\n);\n"
        }
        DbDriver::Clickhouse => {
            "CREATE TABLE new_table (\n    id UInt64,\n    created_at DateTime DEFAULT now()\n) ENGINE = MergeTree()\nORDER BY id;\n"
        }
        DbDriver::Mysql | DbDriver::Snowflake | DbDriver::Jdbc => {
            "CREATE TABLE new_table (\n    id BIGINT PRIMARY KEY AUTO_INCREMENT,\n    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP\n);\n"
        }
    }
}

fn sql_create_database_template(driver: DbDriver) -> &'static str {
    match driver {
        DbDriver::Mysql => "CREATE DATABASE new_database DEFAULT CHARACTER SET utf8mb4;\n",
        DbDriver::Postgres | DbDriver::SqlServer => "CREATE SCHEMA new_schema;\n",
        _ => "CREATE DATABASE new_database;\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialect_helpers_quote_and_limit_per_driver() {
        assert_eq!(sql_qualify_table(DbDriver::Mysql, "", "users"), "`users`");
        assert_eq!(
            sql_qualify_table(DbDriver::Postgres, "public", "users"),
            "\"public\".\"users\""
        );
        assert_eq!(
            sql_qualify_table(DbDriver::SqlServer, "dbo", "orders"),
            "[dbo].[orders]"
        );
        assert_eq!(
            sql_select_top_100(DbDriver::SqlServer, "[dbo].[orders]"),
            "SELECT TOP 100 * FROM [dbo].[orders];"
        );
        assert_eq!(
            sql_select_top_100(DbDriver::Oracle, "\"ORDERS\""),
            "SELECT * FROM \"ORDERS\" FETCH FIRST 100 ROWS ONLY;"
        );
        assert_eq!(
            sql_select_top_100(DbDriver::Postgres, "\"public\".\"users\""),
            "SELECT * FROM \"public\".\"users\" LIMIT 100;"
        );
    }
}
