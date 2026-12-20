//! GPUI rendering for `SqlWorkbenchView` following `docs/UI-SYSTEM.md` and Islands Dark tokens.

use aio_db::ide_db::{DbColor, DbSshAuth, DbTableKind};
use aio_db::{ConnectionType, DbPreset, RedisDeployMode, ResultPaneDock, SqlRisk};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClipboardItem, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::table::DataTable;

use super::{
    BottomPaneTab, ConnectionFormState, ConnectionFormTab, ConsoleResultSet, HistoryDrawerState,
    SqlOverlay, SqlTab, SqlTabKind, SqlWorkbenchView, SshTunnelMode,
};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG,
    ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, ModalSize, STATUSBAR_HEIGHT,
    SUBBAR_HEIGHT, SYN_ANNOTATION, SYN_FUNCTION, SYN_KEYWORD, SYN_NUMBER, SYN_PROPERTY, SYN_STRING,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, tip,
};
use crate::views::modals::{form_input, form_input_frame, modal_shadow};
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
                        d.child(self.render_database_tree(layout, cx))
                    })
                    .child(self.render_main_stage(window, cx))
                    .when_some(self.history_drawer.as_ref(), |d, drawer| {
                        d.child(self.render_history_drawer(drawer, cx))
                    }),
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
            .child(self.render_sidebar_tags(cx))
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
                    .when(
                        self.sources.is_empty() && self.store.redis_sources.is_empty(),
                        |d| {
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

    fn render_sidebar_tags(&self, cx: &mut Context<Self>) -> AnyElement {
        let tags = self.tag_counts();
        if tags.is_empty() {
            return div().into_any_element();
        }
        let total = self.sources.len() + self.store.redis_sources.len();
        let all_active = self.selected_tag.is_none();

        div()
            .flex_shrink_0()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px_1p5()
                    .pb_0p5()
                    .text_size(px(11.0))
                    .text_color(c(TEXT_MUTED))
                    .child("标签"),
            )
            .child(
                div()
                    .id("sql-tag-filter-all")
                    .h(px(26.0))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if all_active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(if all_active {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tag = None;
                        cx.notify();
                    }))
                    .child(icon(IconName::Database, 13.0).text_color(if all_active {
                        c(ACCENT_BLUE)
                    } else {
                        c(TEXT_SECONDARY)
                    }))
                    .child(div().flex_1().min_w_0().truncate().child("全部数据源"))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(total.to_string()),
                    ),
            )
            .children(tags.into_iter().enumerate().map(|(i, (tag, count))| {
                let active = self.selected_tag.as_deref() == Some(tag.as_str());
                let tag_click = tag.clone();
                div()
                    .id(("sql-tag-filter", i))
                    .h(px(26.0))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(if active {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_SECONDARY)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.selected_tag.as_deref() == Some(tag_click.as_str()) {
                            this.selected_tag = None;
                        } else {
                            this.selected_tag = Some(tag_click.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon(IconName::Hash, 13.0).text_color(if active {
                        c(ACCENT_BLUE)
                    } else {
                        c(TEXT_SECONDARY)
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(tag))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(count.to_string()),
                    )
            }))
            .into_any_element()
    }

    fn render_tree_rows(&self, filter: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        for src in &self.sources {
            let sid = src.id.clone();
            let tags = self.tags_for_sql_source(&sid);
            if let Some(sel_tag) = self.selected_tag.as_deref()
                && !tags.iter().any(|t| t == sel_tag)
            {
                continue;
            }
            let expanded = self.expanded_sources.contains(&sid);
            let connected = self.connected_sources.contains(&sid);
            let loading = self.loading_nodes.contains(&format!("src:{sid}"));
            let has_ssh = src.ssh.as_ref().is_some_and(|s| s.enabled);
            let linked_aio = self.store.ssh_host_links.contains_key(&sid);
            let badge = DbPreset::badge_for_source(src);
            let env_color = if Self::is_prod_tagged(&tags) {
                Some(ACCENT_RED)
            } else {
                src.color.map(db_color_hex)
            };

            let source_matches = filter.is_empty()
                || src.name.to_ascii_lowercase().contains(filter)
                || src.host.to_ascii_lowercase().contains(filter)
                || tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(filter));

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
                                            is_redis: false,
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

        // Redis data sources in the same unified left Database tree
        for rsrc in &self.store.redis_sources {
            let rid = rsrc.id.clone();
            if let Some(sel_tag) = self.selected_tag.as_deref()
                && !rsrc.tags.iter().any(|t| t == sel_tag)
            {
                continue;
            }
            let matches = filter.is_empty()
                || rsrc.name.to_ascii_lowercase().contains(filter)
                || rsrc.host.to_ascii_lowercase().contains(filter)
                || rsrc
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(filter));
            if !matches {
                continue;
            }
            let connected = self.connected_sources.contains(&rid);
            let is_prod = Self::is_prod_tagged(&rsrc.tags);
            let rid_open = rid.clone();
            let rid_edit = rid.clone();
            let rid_del = rid.clone();
            let rname_del = rsrc.name.clone();
            let badge = if rsrc.mode == RedisDeployMode::Cluster {
                "Cluster"
            } else {
                "Redis"
            };

            rows.push(
                div()
                    .id(SharedString::from(format!("redis-src-{rid}")))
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
                        this.open_redis_tab(rid_open.clone(), window, cx);
                    }))
                    .child(div().w(px(11.0)).flex_shrink_0())
                    .child(
                        div()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(c(if is_prod {
                                ACCENT_RED
                            } else if connected {
                                ACCENT_GREEN
                            } else {
                                TEXT_MUTED
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(rsrc.name.clone()),
                    )
                    .when(rsrc.read_only, |d| {
                        d.child(icon(IconName::Lock, 11.0).text_color(c(ACCENT_AMBER)))
                    })
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(c(ACCENT_RED_BG))
                            .text_size(px(9.5))
                            .text_color(c(ACCENT_RED))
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
                                    .id(SharedString::from(format!("redis-src-edit-{rid}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(BG_ACTIVE)))
                                    .tooltip(tip("编辑 Redis 连接"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_edit_redis_connection_modal(
                                            &rid_edit, window, cx,
                                        );
                                    }))
                                    .child(
                                        icon(IconName::Settings, 11.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("redis-src-del-{rid}")))
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                    .tooltip(tip("删除 Redis 连接"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.overlay = Some(SqlOverlay::ConfirmDeleteSource {
                                            source_id: rid_del.clone(),
                                            source_name: rname_del.clone(),
                                            is_redis: true,
                                        });
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Trash, 10.5).text_color(c(TEXT_MUTED))),
                            ),
                    )
                    .into_any_element(),
            );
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

    fn render_main_stage(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                let dock_icon = if side_dock {
                    IconName::PanelRight
                } else {
                    IconName::PanelBottom
                };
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
                                            .hover(|s| s.bg(c(0x173B29)))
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
                                            .text_size(px(11.5))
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
                                            .text_size(px(11.5))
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
                                    }),
                            )
                            .child(
                                // Right: IDEA-style Data Source dropdown + Database dropdown + Result panel toggle
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        Button::new("sql-toolbar-source-dd")
                                            .xsmall()
                                            .ghost()
                                            .h(px(24.0))
                                            .px_2()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .rounded_sm()
                                            .tooltip("切换当前控制台的数据源")
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .text_xs()
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(
                                                        icon(IconName::Database, 11.5)
                                                            .text_color(c(ACCENT_BLUE)),
                                                    )
                                                    .child(cur_src_name)
                                                    .child(
                                                        icon(IconName::ChevronDown, 11.0)
                                                            .text_color(c(TEXT_MUTED)),
                                                    ),
                                            )
                                            .dropdown_menu(move |mut menu, _, _| {
                                                if sources_menu_items.is_empty() {
                                                    menu = menu.item(
                                                        PopupMenuItem::new("暂无 SQL 数据源")
                                                            .disabled(true),
                                                    );
                                                } else {
                                                    for (sid, sname, badge) in &sources_menu_items {
                                                        let checked =
                                                            cur_src_for_src_menu.as_deref()
                                                                == Some(sid.as_str());
                                                        let sid = sid.clone();
                                                        let label = format!("{sname} ({badge})");
                                                        let view = view_for_src.clone();
                                                        menu = menu.item(
                                                            PopupMenuItem::new(label)
                                                                .checked(checked)
                                                                .on_click(
                                                                    move |_, window, cx| {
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
                                                                    },
                                                                ),
                                                        );
                                                    }
                                                }
                                                menu.min_w(px(200.0))
                                                    .max_h(px(280.0))
                                                    .scrollable(true)
                                            }),
                                    )
                                    .when(cur_src_id.is_some(), |d| {
                                        let db_label = cur_db
                                            .clone()
                                            .unwrap_or_else(|| "选择数据库".to_owned());
                                        d.child(
                                            Button::new("sql-toolbar-db-dd")
                                                .xsmall()
                                                .ghost()
                                                .h(px(24.0))
                                                .px_2()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .rounded_sm()
                                                .tooltip("切换当前数据库 / Schema")
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .text_xs()
                                                        .text_color(c(TEXT_SECONDARY))
                                                        .child(db_label)
                                                        .child(
                                                            icon(IconName::ChevronDown, 11.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                )
                                                .dropdown_menu(move |mut menu, _, _| {
                                                    if dbs_for_menu.is_empty() {
                                                        if let Some(sid) =
                                                            cur_src_for_db_menu.clone()
                                                        {
                                                            let view = view_for_db.clone();
                                                            menu = menu.item(
                                                                PopupMenuItem::new("加载数据库列表...")
                                                                    .on_click(
                                                                        move |_, window, cx| {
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
                                                                        },
                                                                    ),
                                                            );
                                                        }
                                                    } else {
                                                        for db_name in &dbs_for_menu {
                                                            let checked = cur_db_for_menu
                                                                .as_deref()
                                                                == Some(db_name.as_str());
                                                            let db_name_click = db_name.clone();
                                                            let view = view_for_db.clone();
                                                            menu = menu.item(
                                                                PopupMenuItem::new(db_name.clone())
                                                                    .checked(checked)
                                                                    .on_click(
                                                                        move |_, window, cx| {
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
                                                                        },
                                                                    ),
                                                            );
                                                        }
                                                    }
                                                    menu.min_w(px(180.0))
                                                        .max_h(px(320.0))
                                                        .scrollable(true)
                                                }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("sql-btn-result-panel")
                                            .h(px(24.0))
                                            .px_1p5()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(if !result_collapsed {
                                                c(BG_ACTIVE)
                                            } else {
                                                c(EDITOR_BG)
                                            })
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip(if result_collapsed {
                                                "展开结果面板"
                                            } else {
                                                "收起结果面板"
                                            }))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(px(11.0))
                                            .text_color(if !result_collapsed {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.toggle_result_collapsed(cx);
                                            }))
                                            .child(icon(dock_icon, 11.5))
                                            .child("结果"),
                                    ),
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
                                &tab.id,
                                result_sets,
                                messages,
                                last_message.as_deref(),
                                last_error.as_deref(),
                                *bottom_tab,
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

    #[allow(clippy::too_many_arguments)]
    fn render_console_result_pane(
        &self,
        tab_id: &str,
        result_sets: &[ConsoleResultSet],
        messages: &[String],
        last_message: Option<&str>,
        last_error: Option<&str>,
        bottom_tab: BottomPaneTab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
                        .text_size(px(11.0))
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
                                .text_size(px(11.0))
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
                let max_w = (f32::from(viewport.width) - 420.0).max(300.0);
                self.store.result_width.clamp(260.0, max_w)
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
                        .text_size(px(11.0))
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
                    .text_size(px(11.0))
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
                        .text_xs()
                        .text_color(c(TEXT_MUTED))
                        .child("按 Ctrl+Enter 执行（选中时执行选中 SQL，未选中时执行全部 SQL 并分标签展示）")
                        .into_any_element()
                }
            }
            BottomPaneTab::Message => div()
                .flex_1()
                .p_3()
                .id("sql-message-scroll")
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_2()
                .when_some(last_error.map(ToOwned::to_owned), |d, err| {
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
                .when(!messages.is_empty(), |d| {
                    d.children(messages.iter().enumerate().map(|(i, line)| {
                        let is_err = line.contains("执行失败");
                        div()
                            .id(SharedString::from(format!("sql-msg-line-{i}")))
                            .px_2p5()
                            .py_1p5()
                            .rounded_sm()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(if is_err {
                                c(ACCENT_RED)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .text_xs()
                            .text_color(if is_err {
                                c(ACCENT_RED)
                            } else {
                                c(TEXT_PRIMARY)
                            })
                            .child(line.clone())
                    }))
                })
                .when(messages.is_empty(), |d| {
                    d.when_some(last_message.map(ToOwned::to_owned), |d, msg| {
                        d.child(div().text_xs().text_color(c(TEXT_PRIMARY)).child(msg))
                    })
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

    fn render_result_copy_actions(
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
                        .text_size(px(11.0))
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
                                .text_size(px(11.0))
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
                                        this.copy_active_result("cell", cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制当前行 (TSV)").on_click(
                                move |_, _, cx| {
                                    let _ = v2.update(cx, |this, cx| {
                                        this.copy_active_result("row", cx);
                                    });
                                },
                            ))
                            .separator()
                            .item(PopupMenuItem::new("复制为 CSV").on_click(
                                move |_, _, cx| {
                                    let _ = v3.update(cx, |this, cx| {
                                        this.copy_active_result("csv", cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制为 JSON").on_click(
                                move |_, _, cx| {
                                    let _ = v4.update(cx, |this, cx| {
                                        this.copy_active_result("json", cx);
                                    });
                                },
                            ))
                            .item(PopupMenuItem::new("复制为 SQL INSERT").on_click(
                                move |_, _, cx| {
                                    let _ = v5.update(cx, |this, cx| {
                                        this.copy_active_result("insert", cx);
                                    });
                                },
                            ))
                            .min_w(px(160.0))
                        }),
                )
            })
    }

    fn render_history_drawer(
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
            .w(px(320.0))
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
                                    .text_xs()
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
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("加载历史记录中..."),
                        )
                    })
                    .when(!drawer.loading && filtered.is_empty(), |d| {
                        d.child(
                            div()
                                .py_6()
                                .text_center()
                                .text_xs()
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
                                    .text_xs()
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
                    .child(format!("{total_sources} 个数据源"))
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
                        SqlOverlay::ConfirmDeleteSource {
                            source_id,
                            source_name,
                            is_redis,
                        } => self
                            .render_delete_source_modal(source_id, source_name, is_redis, cx)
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
        let is_redis = form.preset.is_redis();
        let ssh_enabled = form.ssh_mode != SshTunnelMode::Disabled;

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
            // Header with sleek General / SSH Tunnel tab switch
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
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        icon(IconName::Database, 15.0)
                                            .text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(title),
                                    ),
                            )
                            .when(!is_file, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .p(px(2.0))
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .child(modal_section_tab(
                                            "sql-tab-general",
                                            "常规",
                                            form.active_tab == ConnectionFormTab::General,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(SqlOverlay::ConnectionForm(f)) =
                                                    &mut this.overlay
                                                {
                                                    f.active_tab = ConnectionFormTab::General;
                                                    cx.notify();
                                                }
                                            }),
                                        ))
                                        .child(modal_section_tab(
                                            "sql-tab-ssh",
                                            if ssh_enabled {
                                                "SSH 隧道 ●"
                                            } else {
                                                "SSH 隧道"
                                            },
                                            form.active_tab == ConnectionFormTab::SshTunnel,
                                            cx.listener(|this, _, _, cx| {
                                                if let Some(SqlOverlay::ConnectionForm(f)) =
                                                    &mut this.overlay
                                                {
                                                    f.active_tab = ConnectionFormTab::SshTunnel;
                                                    cx.notify();
                                                }
                                            }),
                                        )),
                                )
                            }),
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
                    .when(form.active_tab == ConnectionFormTab::General, |d| {
                        d
                            // Row 1: Engine dropdown + Connection name
                            .child(
                                div()
                                    .flex()
                                    .gap_3()
                                    .child(
                                        div()
                                            .w(px(260.0))
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(field_label("数据库引擎"))
                                            .child(self.render_engine_dropdown(&form, cx)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(field_label("连接名称"))
                                            .child(form_input(&self.f_name, false)),
                                    ),
                            )
                            // Row 2: IDEA-style Connection Type segmented control (+ Redis deploy mode)
                            .when(!is_file, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_3()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2p5()
                                                .child(field_label("连接类型:"))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .rounded_md()
                                                        .bg(c(BG_INPUT))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .overflow_hidden()
                                                        .children(
                                                            [
                                                                (ConnectionType::Default, "default"),
                                                                (
                                                                    ConnectionType::UnixSocket,
                                                                    "Unix Socket",
                                                                ),
                                                                (ConnectionType::UrlOnly, "URL only"),
                                                            ]
                                                            .into_iter()
                                                            .map(|(ct, label)| {
                                                                let active =
                                                                    form.connection_type == ct;
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "sql-ct-{ct:?}"
                                                                    )))
                                                                    .h(px(28.0))
                                                                    .px_3()
                                                                    .cursor_pointer()
                                                                    .bg(if active {
                                                                        c(BG_ACTIVE)
                                                                    } else {
                                                                        c(BG_INPUT)
                                                                    })
                                                                    .border_1()
                                                                    .border_color(if active {
                                                                        c(BORDER_STRONG)
                                                                    } else {
                                                                        c(BG_INPUT)
                                                                    })
                                                                    .rounded_md()
                                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                                    .flex()
                                                                    .items_center()
                                                                    .text_xs()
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
                                                                                f.connection_type = ct;
                                                                                f.test_feedback = None;
                                                                                cx.notify();
                                                                            }
                                                                        },
                                                                    ))
                                                                    .child(label)
                                                            }),
                                                        ),
                                                ),
                                        )
                                        .when(is_redis, |d| {
                                            d.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .rounded_md()
                                                            .bg(c(BG_INPUT))
                                                            .border_1()
                                                            .border_color(c(BORDER_SUBTLE))
                                                            .children(
                                                                [
                                                                    (
                                                                        RedisDeployMode::Standalone,
                                                                        "单机",
                                                                    ),
                                                                    (
                                                                        RedisDeployMode::Cluster,
                                                                        "Cluster",
                                                                    ),
                                                                ]
                                                                .into_iter()
                                                                .map(|(mode, label)| {
                                                                    let active =
                                                                        form.redis_mode == mode;
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "redis-mode-{mode:?}"
                                                                            ),
                                                                        ))
                                                                        .h(px(28.0))
                                                                        .px_2p5()
                                                                        .rounded_md()
                                                                        .cursor_pointer()
                                                                        .bg(if active {
                                                                            c(BG_ACTIVE)
                                                                        } else {
                                                                            c(BG_INPUT)
                                                                        })
                                                                        .flex()
                                                                        .items_center()
                                                                        .text_xs()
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
                                                                                    f.redis_mode =
                                                                                        mode;
                                                                                    cx.notify();
                                                                                }
                                                                            },
                                                                        ))
                                                                        .child(label)
                                                                }),
                                                            ),
                                                    )
                                                    .child(toggle_chip(
                                                        "redis-toggle-tls",
                                                        "TLS",
                                                        form.redis_tls,
                                                        cx.listener(|this, _, _, cx| {
                                                            if let Some(
                                                                SqlOverlay::ConnectionForm(f),
                                                            ) = &mut this.overlay
                                                            {
                                                                f.redis_tls = !f.redis_tls;
                                                                cx.notify();
                                                            }
                                                        }),
                                                    )),
                                            )
                                        }),
                                )
                            })
                            // File-based (SQLite)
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
                            // Network fields driven by ConnectionType
                            .when(!is_file && form.connection_type == ConnectionType::UrlOnly, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(field_label("连接 URL"))
                                        .child(form_input(&self.f_url, false)),
                                )
                            })
                            .when(
                                !is_file && form.connection_type == ConnectionType::UnixSocket,
                                |d| {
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
                                                    .child(field_label("Unix Socket 路径"))
                                                    .child(form_input(&self.f_socket, false)),
                                            )
                                            .child(
                                                div()
                                                    .w(px(160.0))
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .child(field_label(if is_redis {
                                                        "DB 索引 (0-15)"
                                                    } else {
                                                        "默认数据库"
                                                    }))
                                                    .child(form_input(&self.f_database, false)),
                                            ),
                                    )
                                },
                            )
                            .when(!is_file && form.connection_type == ConnectionType::Default, |d| {
                                d.when(is_redis && form.redis_mode == RedisDeployMode::Cluster, |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(field_label("Cluster 种子节点（逗号分隔 host:port）"))
                                            .child(form_input(&self.f_cluster_nodes, false)),
                                    )
                                })
                                .when(
                                    !(is_redis && form.redis_mode == RedisDeployMode::Cluster),
                                    |d| {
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
                                                        .w(px(160.0))
                                                        .flex()
                                                        .flex_col()
                                                        .gap_1()
                                                        .child(field_label(if is_redis {
                                                            "DB 索引 (0-15)"
                                                        } else {
                                                            "默认数据库"
                                                        }))
                                                        .child(form_input(&self.f_database, false)),
                                                ),
                                        )
                                    },
                                )
                            })
                            // Credentials row (User + Password with saved-password clear button)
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
                                                .child(field_label(if is_redis {
                                                    "用户名（ACL 可选）"
                                                } else {
                                                    "用户名"
                                                }))
                                                .child(form_input(&self.f_user, false)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .child(field_label("密码"))
                                                .child(self.render_password_field(&form, cx)),
                                        ),
                                )
                            })
                            // SSH-style Tags field
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(field_label("标签（添加「生产」或「prod」自动开启写保护确认）"))
                                    .child(self.render_tag_editor(&form, cx)),
                            )
                    })
                    // Secondary SSH Tunnel Tab (keeps General clean while preserving AIO SSH Host reuse!)
                    .when(
                        !is_file && form.active_tab == ConnectionFormTab::SshTunnel,
                        |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(field_label("跳板机隧道方式"))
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
                                                                .h(px(26.0))
                                                                .px_2p5()
                                                                .rounded_sm()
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
                                                                .flex()
                                                                .items_center()
                                                                .text_xs()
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
                                    .when(form.ssh_mode == SshTunnelMode::Disabled, |d| {
                                        d.child(
                                            div()
                                                .p_3()
                                                .rounded_md()
                                                .bg(c(BG_CARD))
                                                .text_xs()
                                                .text_color(c(TEXT_MUTED))
                                                .child("直连数据库。如需经由跳板机访问内网库，可在上方一键复用 AIO「SSH 主机」或自定义 SSH。"),
                                        )
                                    })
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
                        },
                    )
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

    fn render_engine_dropdown(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = form.preset;
        let locked_edit = form.editing_id.is_some();
        let editing_is_redis = form.editing_is_redis;
        let view = cx.entity().downgrade();

        let trigger = Button::new("sql-engine-dropdown")
            .ghost()
            .w_full()
            .h(px(34.0))
            .px_2p5()
            .bg(c(BG_INPUT))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .rounded(px(6.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(selected.label()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(selected.short_tag()),
                            ),
                    )
                    .child(icon(IconName::ChevronDown, 13.0).text_color(c(TEXT_MUTED))),
            );

        if locked_edit && editing_is_redis {
            // Keep Redis editing locked to Redis so SQL/Redis storage stays clean.
            return trigger.into_any_element();
        }

        trigger
            .dropdown_menu(move |mut menu, _, _| {
                for preset in DbPreset::ALL {
                    if locked_edit && preset.is_redis() != editing_is_redis {
                        continue;
                    }
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .w(px(90.0))
                                        .flex_shrink_0()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(preset.label()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .truncate()
                                        .child(preset.description()),
                                )
                        })
                        .checked(selected == preset)
                        .on_click(move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                this.switch_form_preset(preset, window, cx);
                            });
                        }),
                    );
                }
                menu.min_w(px(340.0)).max_h(px(320.0)).scrollable(true)
            })
            .into_any_element()
    }

    fn render_password_field(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !form.has_saved_password {
            return form_input(&self.f_password, false).into_any_element();
        }
        let (sym, hint) = if form.forget_password {
            (IconName::RefreshCw, "撤销清除原密码")
        } else {
            (IconName::X, "保存时清除原密码")
        };
        form_input_frame(false)
            .h(px(34.0))
            .pr_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.f_password).small().appearance(false)),
            )
            .child(
                div()
                    .id("sql-forget-password")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .tooltip(tip(hint))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay {
                            f.forget_password = !f.forget_password;
                            let msg = if f.forget_password {
                                "保存时将清除原密码，输入新密码可替换"
                            } else {
                                "已保存密码（留空保持不变）"
                            };
                            this.f_password
                                .update(cx, |st, cx| st.set_placeholder(msg, window, cx));
                            cx.notify();
                        }
                    }))
                    .child(icon(sym, 12.0).text_color(c(TEXT_MUTED))),
            )
            .into_any_element()
    }

    fn render_tag_editor(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let known: Vec<String> = self
            .store
            .all_known_tags()
            .into_iter()
            .filter(|t| !form.tags.contains(t))
            .collect();
        let view = cx.entity().downgrade();
        let input = self.f_tag_input.clone();

        let chips = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .children(form.tags.iter().enumerate().map(|(i, tag)| {
                let tag = tag.clone();
                Button::new(("remove-db-tag", i))
                    .xsmall()
                    .ghost()
                    .bg(c(BG_ACTIVE))
                    .tooltip(format!("移除标签「{tag}」"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .child(div().max_w(px(160.0)).truncate().child(tag.clone()))
                            .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay {
                            f.tags.retain(|name| name != &tag);
                            cx.notify();
                        }
                    }))
            }))
            .child(
                div()
                    .min_w(px(120.0))
                    .flex_1()
                    .child(Input::new(&self.f_tag_input).small().appearance(false)),
            );

        form_input_frame(false)
            .min_h(px(34.0))
            .py_1()
            .gap_1()
            .when(!form.tags.is_empty(), |d| d.pl_1p5())
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                input.update(cx, |st, cx| st.focus(w, cx));
            })
            .child(chips)
            .when(!known.is_empty(), |d| {
                d.pr_1().child(
                    Button::new("sql-choose-tag")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ChevronDown)
                        .tooltip("选择已有标签")
                        .dropdown_menu(move |mut menu, _, _| {
                            for tag in &known {
                                let view = view.clone();
                                let tag = tag.clone();
                                menu = menu.item(PopupMenuItem::new(tag.clone()).on_click(
                                    move |_, _, cx| {
                                        let _ = view.update(cx, |this, cx| {
                                            if let Some(SqlOverlay::ConnectionForm(f)) =
                                                &mut this.overlay
                                                && !f.tags.contains(&tag)
                                            {
                                                f.tags.push(tag.clone());
                                                cx.notify();
                                            }
                                        });
                                    },
                                ));
                            }
                            menu.min_w(px(160.0)).max_h(px(220.0)).scrollable(true)
                        }),
                )
            })
            .into_any_element()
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

    fn render_delete_source_modal(
        &self,
        source_id: String,
        source_name: String,
        is_redis: bool,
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
                                this.confirm_delete_source(
                                    source_id.clone(),
                                    is_redis,
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
    }
}

fn modal_section_tab(
    id: &'static str,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(22.0))
        .px_2p5()
        .rounded_sm()
        .cursor_pointer()
        .bg(if active { c(BG_ACTIVE) } else { c(BG_CARD) })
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
        .flex_shrink_0()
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
