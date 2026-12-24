use aio_db::ide_db::DbTableKind;
use aio_db::{DbPreset, RedisDeployMode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::button::ButtonVariants as _;

use super::{SQL_TOOLBAR_HEIGHT, compact_bar_input, db_color_hex};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CARD, BG_HOVER, BG_PANEL, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, SYN_ANNOTATION,
    SYN_FUNCTION, SYN_NUMBER, SYN_PROPERTY, SYN_STRING, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    action_button, c, icon, tip,
};
use crate::views::sql::{SqlOverlay, SqlWorkbenchView};
use crate::views::workspace_sidebar::SidebarLayout;

struct TableRowsScope<'a> {
    sid: &'a str,
    db_name: &'a str,
    schema: &'a str,
    indent: f32,
    filter: &'a str,
}

impl SqlWorkbenchView {
    pub(super) fn render_database_tree(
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                    .text_size(crate::theme::text_caption())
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                            .text_size(crate::theme::text_caption())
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                            .text_size(crate::theme::text_caption())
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
                            .text_size(crate::theme::text_caption())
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
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                            TableRowsScope {
                                                sid: &sid,
                                                db_name: &db_name,
                                                schema,
                                                indent: 48.0,
                                                filter,
                                            },
                                            cx,
                                        );
                                    }
                                } else {
                                    self.push_table_rows(
                                        &mut db_children,
                                        TableRowsScope {
                                            sid: &sid,
                                            db_name: &db_name,
                                            schema,
                                            indent: 34.0,
                                            filter,
                                        },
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
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                .text_size(crate::theme::text_micro())
                                .text_color(c(ACCENT_BLUE))
                                .child(if linked_aio { "SSH*" } else { "SSH" }),
                        )
                    })
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(c(BG_CARD))
                            .text_size(crate::theme::text_micro())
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                            .text_size(crate::theme::text_micro())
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

    fn push_table_rows(
        &self,
        out: &mut Vec<AnyElement>,
        scope: TableRowsScope<'_>,
        cx: &mut Context<Self>,
    ) {
        let TableRowsScope {
            sid,
            db_name,
            schema,
            indent,
            filter,
        } = scope;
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                    .text_size(crate::theme::text_micro())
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
                                    .text_size(crate::theme::text_micro())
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
                            .text_size(crate::theme::text_caption())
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
                                            .text_size(crate::theme::text_micro())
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
                                    .text_size(crate::theme::text_micro())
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

}
