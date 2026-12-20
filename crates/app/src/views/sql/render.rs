//! GPUI rendering for `SqlWorkbenchView` following `docs/UI-SYSTEM.md` and Islands Dark tokens.

use aio_db::ide_db::{DbColor, DbSshAuth, DbTableKind, PlanNode};
use aio_db::{DbPreset, SqlRisk};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::{Editor, Input, InputState};
use gpui_component::table::DataTable;

use super::{
    BottomPaneTab, ConnectionFormState, SqlOverlay, SqlTab, SqlTabKind, SqlWorkbenchView,
    SshTunnelMode,
};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, ModalSize, STATUSBAR_HEIGHT,
    SUBBAR_HEIGHT, SYN_ANNOTATION, SYN_FUNCTION, SYN_KEYWORD, SYN_NUMBER, SYN_PROPERTY, SYN_STRING,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, tip,
};
use crate::views::modals::{form_input, modal_shadow};
use crate::views::workspace_sidebar::SidebarLayout;

/// Shared height for the secondary toolbar row (left filter bar, right SQL Console toolbar,
/// and right Table Data WHERE bar) so horizontal hairlines stay pixel-aligned across panes.
const SQL_TOOLBAR_HEIGHT: f32 = 36.0;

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
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .when_some(sidebar, |d, layout| {
                        d.child(self.render_database_tree(layout, cx))
                    })
                    .child(self.render_main_stage(cx)),
            )
            .child(self.render_status_bar(cx))
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
    }

    // -------------------------------------------------------------------------
    // Left Database Explorer Tree (Sources -> Databases -> Schemas -> Tables -> Columns)
    // -------------------------------------------------------------------------

    fn render_database_tree(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filter = self
            .tree_filter_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Header toolbar (aligned with SUBBAR_HEIGHT & right tab bar)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_2p5()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .child("数据库"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("sql-tree-add-source")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("新建数据库连接"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_new_connection_modal(DbPreset::Mysql, window, cx);
                                    }))
                                    .child(icon(IconName::Plus, 13.0).text_color(c(ACCENT_BLUE))),
                            )
                            .child(
                                div()
                                    .id("sql-tree-new-console")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("新建 SQL 控制台 (Ctrl+N)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let sid =
                                            this.active_tab().and_then(|t| t.source_id.clone());
                                        let db = this.active_tab().and_then(|t| t.database.clone());
                                        this.open_new_console(sid, db, String::new(), window, cx);
                                    }))
                                    .child(
                                        icon(IconName::FileCode, 12.5)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("sql-tree-refresh")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("刷新已展开的数据源元数据"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let expanded: Vec<String> =
                                            this.expanded_sources.iter().cloned().collect();
                                        for sid in expanded {
                                            this.expand_and_introspect_source(
                                                sid, true, window, cx,
                                            );
                                        }
                                    }))
                                    .child(
                                        icon(IconName::RefreshCw, 12.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            ),
                    ),
            )
            .child(
                // Quick filter bar (pixel-aligned with right SQL_TOOLBAR_HEIGHT)
                div()
                    .h(px(SQL_TOOLBAR_HEIGHT))
                    .px_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .child(compact_bar_input(&self.tree_filter_input)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-tree-scroll")
                    .track_scroll(&self.tree_scroll)
                    .overflow_y_scroll()
                    .px_1p5()
                    .py_1p5()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(self.sources.is_empty(), |d| {
                        d.child(
                            div()
                                .px_2p5()
                                .py_4()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_MUTED))
                                        .child("尚未配置数据库连接"),
                                )
                                .child(
                                    action_button("sql-tree-empty-add")
                                        .primary()
                                        .icon(IconName::Plus)
                                        .label("新建连接")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_new_connection_modal(
                                                DbPreset::Mysql,
                                                window,
                                                cx,
                                            );
                                        })),
                                ),
                        )
                    })
                    .children(self.render_tree_rows(&filter, cx)),
            )
    }

    fn render_tree_rows(&self, filter: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for src in &self.sources {
            let sid = src.id.clone();
            let expanded = self.expanded_sources.contains(&sid);
            let connected = self.connected_sources.contains(&sid);
            let loading = self.loading_nodes.contains(&format!("src:{sid}"));
            let has_ssh = src.ssh.as_ref().is_some_and(|s| s.enabled);
            let linked_aio = self.store.ssh_host_links.contains_key(&sid);
            let badge = DbPreset::badge_for_source(src);
            let env_color = src.color.map(db_color_hex);

            let source_matches = filter.is_empty()
                || src.name.to_ascii_lowercase().contains(filter)
                || src.host.to_ascii_lowercase().contains(filter);

            // Source row
            let sid_toggle = sid.clone();
            let sid_console = sid.clone();
            let sid_edit = sid.clone();
            let sid_del = sid.clone();
            let sname_del = src.name.clone();

            let mut child_rows = Vec::new();
            if expanded {
                if let Some(err) = self.source_errors.get(&sid) {
                    child_rows.push(
                        div()
                            .pl(px(26.0))
                            .pr_2()
                            .py_1()
                            .text_size(px(11.0))
                            .text_color(c(ACCENT_RED))
                            .child(format!("连接失败: {err}"))
                            .into_any_element(),
                    );
                } else if let Some(dbs) = self.databases_by_source.get(&sid) {
                    let db_list: Vec<String> = if dbs.names.is_empty() {
                        vec![dbs.current.clone()]
                    } else {
                        dbs.names.clone()
                    };
                    for db_name in db_list {
                        let db_expanded = self
                            .expanded_databases
                            .contains(&(sid.clone(), db_name.clone()));
                        let db_loading = self
                            .loading_nodes
                            .contains(&format!("db:{sid}:{db_name}"));
                        let sid_db = sid.clone();
                        let db_click = db_name.clone();
                        let db_label = if db_name.is_empty() {
                            "默认库".to_owned()
                        } else {
                            db_name.clone()
                        };

                        let mut db_children = Vec::new();
                        if db_expanded
                            && let Some(schemas) =
                                self.schemas_by_db.get(&(sid.clone(), db_name.clone()))
                        {
                            let show_schema_level = schemas.len() > 1;
                            for schema in schemas {
                                if show_schema_level {
                                    let sc_expanded = self.expanded_schemas.contains(&(
                                        sid.clone(),
                                        db_name.clone(),
                                        schema.clone(),
                                    ));
                                    let sid_sc = sid.clone();
                                    let db_sc = db_name.clone();
                                    let sc_click = schema.clone();
                                    let sc_loading = self.loading_nodes.contains(&format!(
                                        "schema:{sid}:{db_name}:{schema}"
                                    ));

                                    db_children.push(
                                        div()
                                            .id(SharedString::from(format!(
                                                "sql-sc-{sid}-{db_name}-{schema}"
                                            )))
                                            .h(px(22.0))
                                            .pl(px(34.0))
                                            .pr_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.toggle_schema_node(
                                                    sid_sc.clone(),
                                                    db_sc.clone(),
                                                    sc_click.clone(),
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(
                                                icon(
                                                    if sc_expanded {
                                                        IconName::ChevronDown
                                                    } else {
                                                        IconName::ChevronRight
                                                    },
                                                    10.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                icon(IconName::Folder, 12.0)
                                                    .text_color(c(SYN_ANNOTATION)),
                                            )
                                            .child(div().flex_1().truncate().child(if sc_loading {
                                                format!("{schema} ...")
                                            } else {
                                                schema.clone()
                                            }))
                                            .into_any_element(),
                                    );

                                    if sc_expanded {
                                        self.push_table_rows(
                                            &mut db_children,
                                            &sid,
                                            &db_name,
                                            schema,
                                            48.0,
                                            filter,
                                            cx,
                                        );
                                    }
                                } else {
                                    self.push_table_rows(
                                        &mut db_children,
                                        &sid,
                                        &db_name,
                                        schema,
                                        34.0,
                                        filter,
                                        cx,
                                    );
                                }
                            }
                        }

                        if filter.is_empty()
                            || db_label.to_ascii_lowercase().contains(filter)
                            || !db_children.is_empty()
                        {
                            child_rows.push(
                                div()
                                    .id(SharedString::from(format!("sql-db-{sid}-{db_name}")))
                                    .h(px(23.0))
                                    .pl(px(20.0))
                                    .pr_2()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_database_node(
                                            sid_db.clone(),
                                            db_click.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(
                                            if db_expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            },
                                            10.5,
                                        )
                                        .text_color(c(TEXT_MUTED)),
                                    )
                                    .child(
                                        icon(IconName::Database, 12.0).text_color(c(SYN_FUNCTION)),
                                    )
                                    .child(div().flex_1().truncate().child(if db_loading {
                                        format!("{db_label} ...")
                                    } else {
                                        db_label
                                    }))
                                    .into_any_element(),
                            );
                            child_rows.extend(db_children);
                        }
                    }
                }
            }

            if !source_matches && child_rows.is_empty() {
                continue;
            }

            rows.push(
                div()
                    .id(SharedString::from(format!("sql-src-{sid}")))
                    .group(SharedString::from(format!("sql-src-g-{sid}")))
                    .h(px(26.0))
                    .pl(px(6.0))
                    .pr_1p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_source_node(sid_toggle.clone(), window, cx);
                    }))
                    .child(
                        icon(
                            if expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            },
                            11.0,
                        )
                        .text_color(c(TEXT_MUTED)),
                    )
                    .child(
                        div()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(c(env_color.unwrap_or(if connected {
                                ACCENT_GREEN
                            } else {
                                TEXT_MUTED
                            }))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(if loading {
                                format!("{} ...", src.name)
                            } else {
                                src.name.clone()
                            }),
                    )
                    .when(src.read_only, |d| {
                        d.child(
                            icon(IconName::Lock, 11.0)
                                .text_color(c(ACCENT_AMBER)),
                        )
                    })
                    .when(has_ssh, |d| {
                        d.child(
                            div()
                                .px_1()
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(px(9.5))
                                .text_color(c(ACCENT_BLUE))
                                .child(if linked_aio { "SSH*" } else { "SSH" }),
                        )
                    })
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(c(BG_CARD))
                            .text_size(px(9.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(badge),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .id(SharedString::from(format!("sql-src-console-{sid}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("打开 SQL 控制台"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_new_console(
                                            Some(sid_console.clone()),
                                            None,
                                            String::new(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(IconName::Terminal, 11.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("sql-src-edit-{sid}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("编辑连接"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_edit_connection_modal(&sid_edit, window, cx);
                                    }))
                                    .child(
                                        icon(IconName::Settings, 11.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("sql-src-del-{sid}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                    .tooltip(tip("删除连接"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.overlay = Some(SqlOverlay::ConfirmDeleteSource {
                                            source_id: sid_del.clone(),
                                            source_name: sname_del.clone(),
                                        });
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Trash, 10.5).text_color(c(TEXT_MUTED))),
                            ),
                    )
                    .into_any_element(),
            );
            rows.extend(child_rows);
        }
        rows
    }

    #[allow(clippy::too_many_arguments)]
    fn push_table_rows(
        &self,
        out: &mut Vec<AnyElement>,
        sid: &str,
        db_name: &str,
        schema: &str,
        indent: f32,
        filter: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(tables) =
            self.tables_by_schema
                .get(&(sid.to_owned(), db_name.to_owned(), schema.to_owned()))
        else {
            return;
        };

        for tbl in tables {
            if !filter.is_empty() && !tbl.name.to_ascii_lowercase().contains(filter) {
                continue;
            }
            let tkey = (
                sid.to_owned(),
                db_name.to_owned(),
                schema.to_owned(),
                tbl.name.clone(),
            );
            let t_expanded = self.expanded_tables.contains(&tkey);
            let t_loading = self
                .loading_nodes
                .contains(&format!("table:{sid}:{db_name}:{schema}:{}", tbl.name));

            let sid_t = sid.to_owned();
            let db_t = db_name.to_owned();
            let sc_t = schema.to_owned();
            let tn_t = tbl.name.clone();

            let sid_open = sid.to_owned();
            let db_open = db_name.to_owned();
            let sc_open = schema.to_owned();
            let tn_open = tbl.name.clone();

            let sid_ddl = sid.to_owned();
            let db_ddl = db_name.to_owned();
            let sc_ddl = schema.to_owned();
            let tn_ddl = tbl.name.clone();

            let icon_color = match tbl.kind {
                DbTableKind::Table => SYN_STRING,
                DbTableKind::View | DbTableKind::MaterializedView => SYN_NUMBER,
            };

            out.push(
                div()
                    .id(SharedString::from(format!(
                        "sql-tbl-{sid}-{db_name}-{schema}-{}",
                        tbl.name
                    )))
                    .h(px(23.0))
                    .pl(px(indent))
                    .pr_1p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(c(TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() >= 2 {
                            this.open_table_data_tab(
                                sid_t.clone(),
                                db_t.clone(),
                                sc_t.clone(),
                                tn_t.clone(),
                                window,
                                cx,
                            );
                        } else {
                            this.toggle_table_node(
                                sid_t.clone(),
                                db_t.clone(),
                                sc_t.clone(),
                                tn_t.clone(),
                                window,
                                cx,
                            );
                        }
                    }))
                    .child(
                        icon(
                            if t_expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            },
                            10.0,
                        )
                        .text_color(c(TEXT_MUTED)),
                    )
                    .child(icon(IconName::Table, 12.0).text_color(c(icon_color)))
                    .child(div().flex_1().min_w_0().truncate().child(if t_loading {
                        format!("{} ...", tbl.name)
                    } else {
                        tbl.name.clone()
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "sql-tbl-data-{sid}-{db_name}-{schema}-{}",
                                        tbl.name
                                    )))
                                    .px_1()
                                    .h(px(17.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("查看表数据（也可双击表名）"))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.0))
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_table_data_tab(
                                            sid_open.clone(),
                                            db_open.clone(),
                                            sc_open.clone(),
                                            tn_open.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child("数据"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "sql-tbl-ddl-{sid}-{db_name}-{schema}-{}",
                                        tbl.name
                                    )))
                                    .px_1()
                                    .h(px(17.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("查看建表 DDL"))
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.0))
                                    .text_color(c(TEXT_MUTED))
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
                    .into_any_element(),
            );

            if t_expanded && let Some(details) = self.details_by_table.get(&tkey) {
                for col in &details.columns {
                    out.push(
                        div()
                            .h(px(20.0))
                            .pl(px(indent + 18.0))
                            .pr_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .flex_shrink_0()
                                            .text_size(px(9.5))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(if col.primary_key {
                                                c(SYN_ANNOTATION)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child(if col.primary_key { "PK" } else { "·" }),
                                    )
                                    .child(
                                        div()
                                            .text_color(c(SYN_PROPERTY))
                                            .truncate()
                                            .child(col.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child(col.data_type.clone()),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Main Stage: Tab Bar + Active Console / Table Data / DDL View
    // -------------------------------------------------------------------------

    fn render_main_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(self.tabs.is_empty(), |d| d.child(self.render_empty_stage(cx)))
            .when(!self.tabs.is_empty(), |d| {
                d.child(self.render_tab_bar(cx)).when_some(
                    self.active_tab(),
                    |d, tab| d.child(self.render_active_tab(tab, cx)),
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
                        .text_size(px(10.5))
                        .text_color(c(TEXT_SECONDARY))
                        .child(key),
                )
                .child(
                    div()
                        .text_size(px(11.5))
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
                            .text_size(px(18.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("SQL 数据库工作台"),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(c(TEXT_MUTED))
                            .child("MySQL · TiDB · PostgreSQL · ClickHouse · SQLite — 虚拟滚动结果集与一键复用 SSH 隧道"),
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

    fn render_active_tab(&self, tab: &SqlTab, cx: &mut Context<Self>) -> AnyElement {
        match &tab.kind {
            SqlTabKind::Console {
                editor,
                table,
                last_result,
                last_plan,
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
                let next_source = if self.sources.len() > 1 {
                    let idx = cur_src_id
                        .as_deref()
                        .and_then(|id| self.sources.iter().position(|s| s.id == id))
                        .map(|i| (i + 1) % self.sources.len())
                        .unwrap_or(0);
                    Some(self.sources[idx].id.clone())
                } else {
                    None
                };

                let next_db = if available_dbs.len() > 1 {
                    let idx = tab
                        .database
                        .as_deref()
                        .and_then(|db| available_dbs.iter().position(|d| d == db))
                        .map(|i| (i + 1) % available_dbs.len())
                        .unwrap_or(0);
                    Some(available_dbs[idx].clone())
                } else {
                    None
                };

                let tab_id_b1 = tab.id.clone();
                let tab_id_b2 = tab.id.clone();
                let tab_id_b3 = tab.id.clone();

                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Console toolbar (pixel-aligned with left filter bar)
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
                                            .hover(|s| s.bg(c(0x173B29)))
                                            .tooltip(tip("执行光标所在语句或选中 SQL (Ctrl+Enter)"))
                                            .text_xs()
                                            .text_color(c(ACCENT_GREEN))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_active_console(false, window, cx);
                                            }))
                                            .child(icon(IconName::Play, 11.0))
                                            .child("运行")
                                            .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .id("sql-btn-run-all")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("顺序执行全部语句 (Ctrl+Shift+Enter)"))
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .flex()
                                            .items_center()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.run_active_console(true, window, cx);
                                            }))
                                            .child("全部"),
                                    )
                                    .child(
                                        div()
                                            .id("sql-btn-explain")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("查看当前 SQL 的 EXPLAIN 执行计划"))
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .flex()
                                            .items_center()
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.explain_active_console(window, cx);
                                            }))
                                            .child("EXPLAIN"),
                                    )
                                    .child(div().w(px(1.0)).h(px(14.0)).bg(c(BORDER_SUBTLE)))
                                    // Source selector pill
                                    .child(
                                        div()
                                            .id("sql-toolbar-source")
                                            .h(px(24.0))
                                            .px_2()
                                            .rounded_sm()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .when(next_source.is_some(), |d| {
                                                let ns = next_source.clone().unwrap();
                                                d.cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("点击切换绑定的数据源"))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.set_active_tab_source(
                                                                ns.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                            })
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_xs()
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(
                                                icon(IconName::Database, 11.5)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                            .child(
                                                source
                                                    .map(|s| s.name.clone())
                                                    .unwrap_or_else(|| "未绑定数据源".into()),
                                            ),
                                    )
                                    .when(tab.database.is_some() || !available_dbs.is_empty(), |d| {
                                        let label = tab
                                            .database
                                            .clone()
                                            .or_else(|| available_dbs.first().cloned())
                                            .unwrap_or_else(|| "默认库".into());
                                        d.child(
                                            div()
                                                .id("sql-toolbar-db")
                                                .h(px(24.0))
                                                .px_2()
                                                .rounded_sm()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .when_some(next_db.clone(), |d, nd| {
                                                    d.cursor_pointer()
                                                        .hover(|s| s.bg(c(BG_HOVER)))
                                                        .tooltip(tip("点击切换当前数据库"))
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.set_active_tab_database(
                                                                    nd.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                })
                                                .flex()
                                                .items_center()
                                                .text_xs()
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(label),
                                        )
                                    }),
                            )
                            .child(
                                // Right side: Tx mode + Commit/Rollback + History
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .id("sql-btn-tx-mode")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if is_manual_tx {
                                                c(ACCENT_AMBER_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("切换自动提交 / 手动事务模式"))
                                            .flex()
                                            .items_center()
                                            .text_size(px(11.0))
                                            .text_color(if is_manual_tx {
                                                c(ACCENT_AMBER)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.toggle_manual_transaction(window, cx);
                                            }))
                                            .child(if is_manual_tx {
                                                "手动事务"
                                            } else {
                                                "自动提交"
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
                                                .text_size(px(11.0))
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
                                                .text_size(px(11.0))
                                                .text_color(c(ACCENT_RED))
                                                .flex()
                                                .items_center()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.finish_transaction(false, window, cx);
                                                }))
                                                .child("Rollback"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("sql-btn-history")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("查看当前数据源的 SQL 执行历史"))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_history_modal(window, cx);
                                            }))
                                            .child(icon(IconName::BookOpen, 11.5))
                                            .child("历史"),
                                    ),
                            ),
                    )
                    // Top half: SQL Editor (44% height)
                    .child(
                        div()
                            .h(gpui::relative(0.42))
                            .min_h(px(120.0))
                            .w_full()
                            .bg(c(EDITOR_BG))
                            .border_b_1()
                            .border_color(c(BORDER_STRONG))
                            .child(
                                Editor::new(editor)
                                    .h(gpui::relative(1.0))
                                    .size_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    // Bottom half: Result / Plan / Message pane
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .bg(c(BG_PANEL))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(
                                div()
                                    .h(px(30.0))
                                    .px_2p5()
                                    .flex_shrink_0()
                                    .bg(c(BG_CHROME))
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(bottom_tab_pill(
                                                "sql-bt-result",
                                                "结果集",
                                                *bottom_tab == BottomPaneTab::Result,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(t) = this
                                                        .tabs
                                                        .iter_mut()
                                                        .find(|t| t.id == tab_id_b1)
                                                        && let SqlTabKind::Console {
                                                            bottom_tab,
                                                            ..
                                                        } = &mut t.kind
                                                    {
                                                        *bottom_tab = BottomPaneTab::Result;
                                                        cx.notify();
                                                    }
                                                }),
                                            ))
                                            .child(bottom_tab_pill(
                                                "sql-bt-plan",
                                                "执行计划",
                                                *bottom_tab == BottomPaneTab::Plan,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(t) = this
                                                        .tabs
                                                        .iter_mut()
                                                        .find(|t| t.id == tab_id_b2)
                                                        && let SqlTabKind::Console {
                                                            bottom_tab,
                                                            ..
                                                        } = &mut t.kind
                                                    {
                                                        *bottom_tab = BottomPaneTab::Plan;
                                                        cx.notify();
                                                    }
                                                }),
                                            ))
                                            .child(bottom_tab_pill(
                                                "sql-bt-msg",
                                                if last_error.is_some() {
                                                    "消息 (!)"
                                                } else {
                                                    "消息"
                                                },
                                                *bottom_tab == BottomPaneTab::Message,
                                                cx.listener(move |this, _, _, cx| {
                                                    if let Some(t) = this
                                                        .tabs
                                                        .iter_mut()
                                                        .find(|t| t.id == tab_id_b3)
                                                        && let SqlTabKind::Console {
                                                            bottom_tab,
                                                            ..
                                                        } = &mut t.kind
                                                    {
                                                        *bottom_tab = BottomPaneTab::Message;
                                                        cx.notify();
                                                    }
                                                }),
                                            )),
                                    )
                                    .child(self.render_result_copy_actions(
                                        last_result.as_ref(),
                                        last_message.as_deref(),
                                        cx,
                                    )),
                            )
                            .child(match bottom_tab {
                                BottomPaneTab::Result => {
                                    if last_result.is_some() {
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
                                            )
                                            .into_any_element()
                                    } else {
                                        div()
                                            .flex_1()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_xs()
                                            .text_color(c(TEXT_MUTED))
                                            .child("按 Ctrl+Enter 执行当前 SQL 语句查看结果集")
                                            .into_any_element()
                                    }
                                }
                                BottomPaneTab::Plan => render_explain_plan(last_plan),
                                BottomPaneTab::Message => {
                                    div()
                                        .flex_1()
                                        .p_3()
                                        .id("sql-message-scroll")
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .when_some(last_error.clone(), |d, err| {
                                            d.child(
                                                div()
                                                    .p_2p5()
                                                    .rounded_md()
                                                    .bg(c(ACCENT_RED_BG))
                                                    .border_1()
                                                    .border_color(c(ACCENT_RED))
                                                    .text_xs()
                                                    .text_color(c(ACCENT_RED))
                                                    .child(err),
                                            )
                                        })
                                        .when_some(last_message.clone(), |d, msg| {
                                            d.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(msg),
                                            )
                                        })
                                        .into_any_element()
                                }
                            }),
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
                                    .text_size(px(11.0))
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
                                            .text_size(px(11.0))
                                            .text_color(if has_prev {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child("上一页"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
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
                                            .text_size(px(11.0))
                                            .text_color(if has_more {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_MUTED)
                                            })
                                            .child("下一页"),
                                    ),
                            )
                            .child(self.render_result_copy_actions(
                                last_result.as_ref(),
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
        }
    }

    fn render_result_copy_actions(
        &self,
        result: Option<&aio_db::ide_db::QueryResult>,
        summary: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_rows = result.is_some_and(|r| !r.rows.is_empty());
        let copy_btn = |id: &'static str, label: &'static str, fmt: &'static str| {
            div()
                .id(id)
                .h(px(20.0))
                .px_1p5()
                .rounded_sm()
                .cursor_pointer()
                .hover(|s| s.bg(c(BG_HOVER)))
                .flex()
                .items_center()
                .text_size(px(10.5))
                .text_color(c(TEXT_SECONDARY))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_active_result(fmt, cx);
                }))
                .child(label)
        };

        div()
            .flex()
            .items_center()
            .gap_1p5()
            .when_some(summary.map(ToOwned::to_owned), |d, text| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(c(TEXT_MUTED))
                        .mr_1()
                        .child(text),
                )
            })
            .when(has_rows, |d| {
                d.child(copy_btn("sql-copy-cell", "复制单元格", "cell"))
                    .child(copy_btn("sql-copy-row", "复制行", "row"))
                    .child(copy_btn("sql-copy-csv", "CSV", "csv"))
                    .child(copy_btn("sql-copy-json", "JSON", "json"))
                    .child(copy_btn("sql-copy-ins", "INSERT", "insert"))
            })
    }

    // -------------------------------------------------------------------------
    // Status Bar
    // -------------------------------------------------------------------------

    fn render_status_bar(&self, _cx: &mut Context<Self>) -> impl IntoElement {
        let active_src = self
            .active_tab()
            .and_then(|t| t.source_id.as_deref())
            .and_then(|id| self.source_by_id(id));
        let connected = active_src.is_some_and(|s| self.connected_sources.contains(&s.id));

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
            .text_size(px(11.0))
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
                                } else if active_src.is_some() {
                                    ACCENT_AMBER
                                } else {
                                    TEXT_MUTED
                                },
                            )))
                            .child(div().text_color(c(TEXT_SECONDARY)).child(
                                active_src
                                    .map(|s| {
                                        format!(
                                            "{} ({})",
                                            s.name,
                                            DbPreset::badge_for_source(s)
                                        )
                                    })
                                    .unwrap_or_else(|| "未选择数据源".into()),
                            )),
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
                    .child(format!("{} 个数据源", self.sources.len()))
                    .child("Ctrl+Enter 执行"),
            )
    }

    // -------------------------------------------------------------------------
    // Overlays / Modals
    // -------------------------------------------------------------------------

    fn render_overlay(
        &self,
        overlay: SqlOverlay,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id("sql-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(gpui::rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .on_click(cx.listener(|this, _, _, cx| {
                this.overlay = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("sql-modal-card")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(match overlay {
                        SqlOverlay::ConnectionForm(form) => {
                            self.render_connection_modal(form, cx).into_any_element()
                        }
                        SqlOverlay::ConfirmDangerousSql {
                            tab_id,
                            target_id,
                            source_name,
                            risk,
                            statements,
                        } => self
                            .render_confirm_sql_modal(
                                tab_id,
                                target_id,
                                source_name,
                                risk,
                                statements,
                                cx,
                            )
                            .into_any_element(),
                        SqlOverlay::History {
                            source_name,
                            entries,
                        } => self
                            .render_history_modal(source_name, entries, cx)
                            .into_any_element(),
                        SqlOverlay::ConfirmDeleteSource {
                            source_id,
                            source_name,
                        } => self
                            .render_delete_source_modal(source_id, source_name, cx)
                            .into_any_element(),
                    }),
            )
    }

    fn render_connection_modal(
        &self,
        form: ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let title = if form.editing_id.is_some() {
            "编辑数据库连接"
        } else {
            "新建数据库连接"
        };
        let is_file = form.preset.is_file_based();

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_h(px(640.0))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .rounded(px(10.0))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Database, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .id("sql-conn-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = None;
                                cx.notify();
                            }))
                            .child(icon(IconName::X, 13.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            // Body (scrollable)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-conn-body")
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3p5()
                    // Driver preset selector
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(field_label("数据库引擎"))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap_1p5()
                                    .children(DbPreset::ALL.into_iter().map(|preset| {
                                        let active = form.preset == preset;
                                        div()
                                            .id(SharedString::from(format!(
                                                "sql-preset-{preset:?}"
                                            )))
                                            .h(px(28.0))
                                            .px_2p5()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .bg(if active {
                                                c(ACCENT_BLUE_BG)
                                            } else {
                                                c(BG_CARD)
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(BORDER_SUBTLE)
                                            })
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .flex()
                                            .items_center()
                                            .text_xs()
                                            .text_color(if active {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.switch_form_preset(preset, window, cx);
                                            }))
                                            .child(preset.label())
                                    })),
                            ),
                    )
                    // Name
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_label("连接名称"))
                            .child(form_input(&self.f_name, false)),
                    )
                    // File-based (SQLite) vs Network (MySQL / TiDB / PG / ClickHouse / ...)
                    .when(is_file, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(field_label("SQLite 文件路径（不存在将自动创建）"))
                                .child(form_input(&self.f_file, false)),
                        )
                    })
                    .when(!is_file, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap_2p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("主机地址"))
                                        .child(form_input(&self.f_host, false)),
                                )
                                .child(
                                    div()
                                        .w(px(120.0))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("端口"))
                                        .child(form_input(&self.f_port, false)),
                                )
                                .child(
                                    div()
                                        .w(px(180.0))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("默认数据库"))
                                        .child(form_input(&self.f_database, false)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("用户名"))
                                        .child(form_input(&self.f_user, false)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("密码"))
                                        .child(form_input(&self.f_password, false)),
                                ),
                        )
                    })
                    // Environment Color & Protection Toggles
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(field_label("环境标识"))
                                    .children(
                                        [
                                            (None, "默认", TEXT_MUTED),
                                            (Some(DbColor::Red), "生产", ACCENT_RED),
                                            (Some(DbColor::Orange), "预发", 0xF59E0B),
                                            (Some(DbColor::Green), "测试", ACCENT_GREEN),
                                            (Some(DbColor::Blue), "开发", ACCENT_BLUE),
                                        ]
                                        .into_iter()
                                        .map(|(col_opt, label, dot)| {
                                            let selected = form.color == col_opt;
                                            div()
                                                .id(SharedString::from(format!(
                                                    "sql-color-{label}"
                                                )))
                                                .h(px(24.0))
                                                .px_2()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .bg(if selected {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CARD)
                                                })
                                                .border_1()
                                                .border_color(if selected {
                                                    c(BORDER_STRONG)
                                                } else {
                                                    c(BORDER_SUBTLE)
                                                })
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_size(px(11.0))
                                                .text_color(c(TEXT_SECONDARY))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(SqlOverlay::ConnectionForm(f)) =
                                                        &mut this.overlay
                                                    {
                                                        f.color = col_opt;
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .rounded_full()
                                                        .bg(c(dot)),
                                                )
                                                .child(label)
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(toggle_chip(
                                        "sql-toggle-ro",
                                        "只读保护",
                                        form.read_only,
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(SqlOverlay::ConnectionForm(f)) =
                                                &mut this.overlay
                                            {
                                                f.read_only = !f.read_only;
                                                cx.notify();
                                            }
                                        }),
                                    ))
                                    .when(!is_file, |d| {
                                        d.child(toggle_chip(
                                            "sql-toggle-savepw",
                                            "保存密码",
                                            form.save_password,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(SqlOverlay::ConnectionForm(f)) =
                                                    &mut this.overlay
                                                {
                                                    f.save_password = !f.save_password;
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                    }),
                            ),
                    )
                    // SSH Tunnel section (only for network databases)
                    .when(!is_file, |d| {
                        d.child(
                            div()
                                .p_3()
                                .rounded_md()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_2p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    icon(IconName::Server, 13.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                                .child(field_label("SSH 隧道")),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .children(
                                                    [
                                                        (SshTunnelMode::Disabled, "不使用"),
                                                        (
                                                            SshTunnelMode::AioHost,
                                                            "复用 AIO SSH 主机",
                                                        ),
                                                        (SshTunnelMode::Custom, "自定义 SSH"),
                                                    ]
                                                    .into_iter()
                                                    .map(|(mode, label)| {
                                                        let active = form.ssh_mode == mode;
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "sql-ssh-mode-{mode:?}"
                                                            )))
                                                            .h(px(24.0))
                                                            .px_2()
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .bg(if active {
                                                                c(ACCENT_BLUE_BG)
                                                            } else {
                                                                c(BG_PANEL)
                                                            })
                                                            .border_1()
                                                            .border_color(if active {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(BORDER_SUBTLE)
                                                            })
                                                            .flex()
                                                            .items_center()
                                                            .text_size(px(11.0))
                                                            .text_color(if active {
                                                                c(TEXT_PRIMARY)
                                                            } else {
                                                                c(TEXT_SECONDARY)
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if let Some(
                                                                        SqlOverlay::ConnectionForm(
                                                                            f,
                                                                        ),
                                                                    ) = &mut this.overlay
                                                                    {
                                                                        f.ssh_mode = mode;
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                            .child(label)
                                                    }),
                                                ),
                                        ),
                                )
                                .when(form.ssh_mode == SshTunnelMode::AioHost, |d| {
                                    d.child(self.render_aio_ssh_host_picker(
                                        form.selected_aio_host_id,
                                        cx,
                                    ))
                                })
                                .when(form.ssh_mode == SshTunnelMode::Custom, |d| {
                                    d.child(self.render_custom_ssh_fields(&form, cx))
                                }),
                        )
                    })
                    // Test feedback banner
                    .when_some(form.test_feedback.clone(), |d, fb| match fb {
                        Ok(msg) => d.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(c(ACCENT_GREEN_BG))
                                .border_1()
                                .border_color(c(ACCENT_GREEN))
                                .text_xs()
                                .text_color(c(ACCENT_GREEN))
                                .child(msg),
                        ),
                        Err(err) => d.child(
                            div()
                                .px_3()
                                .py_2()
                                .rounded_md()
                                .bg(c(ACCENT_RED_BG))
                                .border_1()
                                .border_color(c(ACCENT_RED))
                                .text_xs()
                                .text_color(c(ACCENT_RED))
                                .child(err),
                        ),
                    }),
            )
            // Footer
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        action_button("sql-conn-test")
                            .secondary()
                            .icon(IconName::Play)
                            .label(if form.testing {
                                "测试中..."
                            } else {
                                "测试连接"
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.test_connection_form(window, cx);
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                action_button("sql-conn-cancel")
                                    .secondary()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.overlay = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                action_button("sql-conn-save")
                                    .primary()
                                    .label("保存连接")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_connection_form(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_aio_ssh_host_picker(
        &self,
        selected_id: Option<uuid::Uuid>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.aio_hosts.is_empty() {
            return div()
                .text_xs()
                .text_color(c(TEXT_MUTED))
                .child("当前 AIO「SSH 主机」库中还没有配置主机，请先在 SSH 主机页添加或切换为「自定义 SSH」。")
                .into_any_element();
        }
        div()
            .max_h(px(140.0))
            .id("sql-aio-ssh-list")
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1()
            .children(self.aio_hosts.iter().map(|host| {
                let hid = host.id;
                let selected = selected_id == Some(hid);
                div()
                    .id(SharedString::from(format!("sql-aio-host-{hid}")))
                    .h(px(30.0))
                    .px_2p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(if selected {
                        c(ACCENT_BLUE_BG)
                    } else {
                        c(BG_PANEL)
                    })
                    .border_1()
                    .border_color(if selected {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_SUBTLE)
                    })
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay {
                            f.selected_aio_host_id = Some(hid);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .truncate()
                                    .child(host.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(host.endpoint()),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(host.auth.label()),
                    )
            }))
            .into_any_element()
    }

    fn render_custom_ssh_fields(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_label("SSH 主机"))
                            .child(form_input(&self.f_ssh_host, false)),
                    )
                    .child(
                        div()
                            .w(px(90.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_label("端口"))
                            .child(form_input(&self.f_ssh_port, false)),
                    )
                    .child(
                        div()
                            .w(px(140.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(field_label("SSH 用户"))
                            .child(form_input(&self.f_ssh_user, false)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field_label("认证方式"))
                    .children(
                        [
                            (DbSshAuth::KeyPair, "私钥"),
                            (DbSshAuth::Password, "密码"),
                            (DbSshAuth::OpenSsh, "SSH Agent"),
                        ]
                        .into_iter()
                        .map(|(auth, label)| {
                            let active = form.ssh_auth == auth;
                            div()
                                .id(SharedString::from(format!("sql-ssh-auth-{auth:?}")))
                                .h(px(22.0))
                                .px_2()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .text_size(px(11.0))
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay {
                                        f.ssh_auth = auth;
                                        cx.notify();
                                    }
                                }))
                                .child(label)
                        }),
                    ),
            )
            .when(form.ssh_auth == DbSshAuth::KeyPair, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(field_label("私钥路径"))
                        .child(form_input(&self.f_ssh_key, false)),
                )
            })
            .when(form.ssh_auth != DbSshAuth::OpenSsh, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(field_label(if form.ssh_auth == DbSshAuth::Password {
                            "SSH 密码"
                        } else {
                            "私钥口令（无口令可留空）"
                        }))
                        .child(form_input(&self.f_ssh_secret, false)),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_confirm_sql_modal(
        &self,
        tab_id: String,
        target_id: String,
        source_name: String,
        risk: SqlRisk,
        statements: Vec<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let preview = statements.join(";\n");
        div()
            .w(px(ModalSize::Md.width_px()))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(ACCENT_RED))
            .rounded(px(10.0))
            .shadow(modal_shadow())
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(IconName::TriangleAlert, 16.0).text_color(c(ACCENT_RED)))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("确认在「{source_name}」执行写操作？")),
                    ),
            )
            .child(
                div()
                    .px_2p5()
                    .py_1p5()
                    .rounded_md()
                    .bg(c(ACCENT_RED_BG))
                    .text_xs()
                    .text_color(c(ACCENT_RED))
                    .child(risk.summary_zh()),
            )
            .child(
                div()
                    .max_h(px(180.0))
                    .id("sql-confirm-preview")
                    .overflow_y_scroll()
                    .p_2p5()
                    .rounded_md()
                    .bg(c(EDITOR_BG))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_xs()
                    .text_color(c(TEXT_PRIMARY))
                    .child(preview),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("sql-danger-cancel")
                            .secondary()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        action_button("sql-danger-confirm")
                            .danger()
                            .label("确认执行")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.overlay = None;
                                this.execute_statements_now(
                                    tab_id.clone(),
                                    target_id.clone(),
                                    statements.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
    }

    fn render_history_modal(
        &self,
        source_name: String,
        entries: Vec<aio_db::ide_db::HistoryEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w(px(ModalSize::Md.width_px()))
            .max_h(px(480.0))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .rounded(px(10.0))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("SQL 执行历史 · {source_name}")),
                    )
                    .child(
                        div()
                            .id("sql-hist-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = None;
                                cx.notify();
                            }))
                            .child(icon(IconName::X, 13.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-hist-list")
                    .overflow_y_scroll()
                    .p_2p5()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when(entries.is_empty(), |d| {
                        d.child(
                            div()
                                .py_6()
                                .text_center()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("暂无执行历史"),
                        )
                    })
                    .children(entries.into_iter().rev().take(60).enumerate().map(
                        |(ix, entry)| {
                            let sql_text = entry.text.clone();
                            div()
                                .id(SharedString::from(format!("sql-hist-item-{ix}")))
                                .p_2p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.overlay = None;
                                    let sid = this.active_tab().and_then(|t| t.source_id.clone());
                                    let db = this.active_tab().and_then(|t| t.database.clone());
                                    this.insert_sql_into_console(
                                        sid,
                                        db,
                                        sql_text.clone(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .truncate()
                                        .child(entry.text.replace('\n', " ")),
                                )
                        },
                    )),
            )
    }

    fn render_delete_source_modal(
        &self,
        source_id: String,
        source_name: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w(px(ModalSize::Sm.width_px()))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .rounded(px(10.0))
            .shadow(modal_shadow())
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("删除数据源「{source_name}」？")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(c(TEXT_SECONDARY))
                    .child("仅移除 AIO 中的连接配置，不会影响远程数据库或 AIO SSH 主机配置。"),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("sql-del-cancel")
                            .secondary()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        action_button("sql-del-confirm")
                            .danger()
                            .label("确认删除")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_delete_source(source_id.clone(), window, cx);
                            })),
                    ),
            )
    }
}

fn compact_bar_input(state: &gpui::Entity<InputState>) -> impl IntoElement {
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

fn field_label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(c(TEXT_SECONDARY))
        .child(text)
}

fn toggle_chip(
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
        .text_size(px(11.0))
        .text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(on_click)
        .child(if active { "✓" } else { "○" })
        .child(label)
}

fn bottom_tab_pill(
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
        .cursor_pointer()
        .bg(if active { c(BG_ACTIVE) } else { c(BG_CHROME) })
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_SECONDARY)
        })
        .on_click(on_click)
        .child(label)
}

fn db_color_hex(color: DbColor) -> u32 {
    match color {
        DbColor::Red => ACCENT_RED,
        DbColor::Orange => 0xF59E0B,
        DbColor::Yellow => ACCENT_AMBER,
        DbColor::Green => ACCENT_GREEN,
        DbColor::Blue => ACCENT_BLUE,
        DbColor::Violet => 0xA855F7,
    }
}

fn render_explain_plan(nodes: &[PlanNode]) -> AnyElement {
    if nodes.is_empty() {
        return div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(c(TEXT_MUTED))
            .child("点击上方 EXPLAIN 按钮查看当前 SQL 的执行计划")
            .into_any_element();
    }

    let depth_of = |mut idx: usize| -> usize {
        let mut d = 0usize;
        let mut guard = 0usize;
        while let Some(parent) = nodes.get(idx).and_then(|n| n.parent) {
            let p = parent as usize;
            if p >= nodes.len() || guard > 32 {
                break;
            }
            d += 1;
            idx = p;
            guard += 1;
        }
        d
    };

    div()
        .flex_1()
        .min_h_0()
        .id("sql-plan-scroll")
        .overflow_y_scroll()
        .p_3()
        .flex()
        .flex_col()
        .gap_1p5()
        .children(nodes.iter().enumerate().map(|(ix, node)| {
            let depth = depth_of(ix);
            let props = node
                .properties
                .iter()
                .take(4)
                .map(|p| format!("{}={}", p.name, p.value))
                .collect::<Vec<_>>()
                .join("  ");
            div()
                .pl(px(depth as f32 * 18.0))
                .child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded_md()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .text_xs()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(SYN_FUNCTION))
                                        .child(node.operation.clone()),
                                )
                                .when(!node.params.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .text_color(c(SYN_STRING))
                                            .truncate()
                                            .child(node.params.clone()),
                                    )
                                }),
                        )
                        .when(!props.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .text_color(c(SYN_NUMBER))
                                    .child(props),
                            )
                        }),
                )
        }))
        .into_any_element()
}
