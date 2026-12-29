use aio_db::ide_db::DbTableKind;
use aio_db::{DbPreset, RedisDeployMode};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};

use super::db_color_hex;
use super::engine_icons::{db_engine_icon, db_engine_icon_with_status, db_source_icon};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG, BG_CARD, BG_HOVER,
    BORDER_SUBTLE, IconName, RADIUS_MD, SUBBAR_HEIGHT, SYN_ANNOTATION, SYN_FUNCTION, SYN_NUMBER,
    SYN_PROPERTY, SYN_STRING, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, compact_button, icon,
    tip,
};
use crate::ui::{count_pill, icon_action_trigger, search_filter_input, sidebar_selectable_row};
use crate::views::sql::{
    SqlTreeContextMenu, SqlTreeMenuTarget, SqlTreeSubmenu, SqlWorkbenchView,
};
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
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filter = self
            .tree_filter_input
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let total_sources = self.sources.len() + self.store.redis_sources.len();
        let add_menu_open = self
            .tree_context_menu
            .as_ref()
            .is_some_and(|m| matches!(m.target, SqlTreeMenuTarget::AddNew));

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Header toolbar (aligned with SUBBAR_HEIGHT & right tab bar)
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3()
                    .flex_shrink_0()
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
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("数据库"),
                            )
                            .when(total_sources > 0, |d| d.child(count_pill(total_sources, false))),
                    )
                    .child(
                        icon_action_trigger("sql-tree-add-source", add_menu_open)
                            .w(px(26.0))
                            .h(px(26.0))
                            .tooltip(tip("新建数据源或控制台"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    if this
                                        .tree_context_menu
                                        .as_ref()
                                        .is_some_and(|m| matches!(m.target, SqlTreeMenuTarget::AddNew))
                                    {
                                        this.tree_context_menu = None;
                                    } else {
                                        this.tree_context_menu = Some(SqlTreeContextMenu {
                                            target: SqlTreeMenuTarget::AddNew,
                                            position: gpui::point(
                                                ev.position.x,
                                                ev.position.y + px(14.0),
                                            ),
                                            submenu: Some(SqlTreeSubmenu::AddDataSource),
                                        });
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(icon(IconName::Plus, 14.0)),
                    ),
            )
            .child(
                // Unified new-style search filter bar
                div()
                    .px_2p5()
                    .py_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(search_filter_input(
                        "sql-tree-filter-frame",
                        "sql-tree-filter-clear",
                        &self.tree_filter_input,
                        window,
                        cx,
                    )),
            )
            .child(self.render_sidebar_tags(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-tree-scroll")
                    .track_scroll(&self.tree_scroll)
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .px_2()
                            .py_2()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .when(total_sources == 0, |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_4()
                                        .flex()
                                        .flex_col()
                                        .gap_2p5()
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .line_height(crate::theme::lh_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child("尚未配置数据库连接"),
                                        )
                                        .child(
                                            compact_button("sql-tree-empty-add")
                                                .w_full()
                                                .h(px(30.0))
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
                    ),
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
            .px_2p5()
            .py_2()
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .px_1p5()
                    .pb_0p5()
                    .text_size(crate::theme::text_micro())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_MUTED))
                    .child("标签"),
            )
            .child(
                sidebar_selectable_row("sql-tag-filter-all", all_active)
                    .h(px(28.0))
                    .pl_3()
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(crate::theme::text_caption())
                    .line_height(crate::theme::lh_caption())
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
                        c(TEXT_MUTED)
                    }))
                    .child(div().flex_1().min_w_0().truncate().child("全部数据源"))
                    .when(total > 0, |d| d.child(count_pill(total, all_active))),
            )
            .children(tags.into_iter().enumerate().map(|(i, (tag, count))| {
                let active = self.selected_tag.as_deref() == Some(tag.as_str());
                let tag_click = tag.clone();
                sidebar_selectable_row(("sql-tag-filter", i), active)
                    .h(px(28.0))
                    .pl_3()
                    .pr_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(crate::theme::text_caption())
                    .line_height(crate::theme::lh_caption())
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
                        c(TEXT_MUTED)
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(tag))
                    .when(count > 0, |d| d.child(count_pill(count, active)))
            }))
            .into_any_element()
    }

    fn render_tree_rows(&self, filter: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = Vec::new();
        self.push_sql_source_rows(&mut rows, filter, cx);
        self.push_redis_source_rows(&mut rows, filter, cx);
        rows
    }

    fn push_sql_source_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        filter: &str,
        cx: &mut Context<Self>,
    ) {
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
            let sid_ctx = sid.clone();
            let sname_ctx = src.name.clone();
            let sid_more = sid.clone();
            let sname_more = src.name.clone();

            let all_dbs = self.all_databases_for_source(&sid);
            let visible_dbs = self.visible_databases_for_source(&sid);
            let show_db_badge = self.databases_by_source.contains_key(&sid)
                && (all_dbs.len() > 1 || visible_dbs.len() != all_dbs.len());
            let db_count_badge = show_db_badge.then_some((visible_dbs.len(), all_dbs.len()));
            let schema_picker_open = self
                .schema_picker
                .as_ref()
                .is_some_and(|p| p.source_id == sid);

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
                } else if self.databases_by_source.contains_key(&sid) {
                    if visible_dbs.is_empty() && filter.is_empty() {
                        let sid_empty = sid.clone();
                        child_rows.push(
                            div()
                                .id(SharedString::from(format!("sql-db-empty-{sid}")))
                                .h(px(25.0))
                                .pl(px(22.0))
                                .pr_2()
                                .rounded(px(RADIUS_MD - 2.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.open_schema_picker(
                                            sid_empty.clone(),
                                            ev.position,
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .child(icon(IconName::ListTree, 12.0).text_color(c(ACCENT_BLUE)))
                                .child("未选中任何数据库 · 点击选择")
                                .into_any_element(),
                        );
                    }
                    for db_name in visible_dbs {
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
                            let sid_db_ctx = sid.clone();
                            let db_ctx = db_name.clone();
                            child_rows.push(
                                div()
                                    .id(SharedString::from(format!("sql-db-{sid}-{db_name}")))
                                    .h(px(25.0))
                                    .pl(px(20.0))
                                    .pr_2()
                                    .rounded(px(RADIUS_MD - 2.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(crate::theme::text_caption())
                                    .line_height(crate::theme::lh_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.toggle_database_node(
                                            sid_db.clone(),
                                            db_click.clone(),
                                            window,
                                            cx,
                                        );
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.tree_context_menu = Some(SqlTreeContextMenu {
                                                target: SqlTreeMenuTarget::Database {
                                                    sid: sid_db_ctx.clone(),
                                                    db_name: db_ctx.clone(),
                                                },
                                                position: ev.position,
                                                submenu: None,
                                            });
                                            cx.notify();
                                        }),
                                    )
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

            let leading = icon(
                if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                11.0,
            )
            .text_color(c(TEXT_MUTED))
            .into_any_element();
            let title = if loading {
                format!("{} ...", src.name)
            } else {
                src.name.clone()
            };
            let ssh_tag = has_ssh.then_some(if linked_aio { "SSH*" } else { "SSH" });
            let _ = (sid_more, sname_more);
            rows.push(self.render_source_tree_row(
                SourceTreeRowSpec {
                    id_prefix: "sql",
                    source_id: &sid,
                    leading,
                    icon_el: db_engine_icon_with_status(
                        db_source_icon(src, 15.0),
                        15.0,
                        connected,
                        env_color,
                    )
                    .into_any_element(),
                    title,
                    read_only: src.read_only,
                    ssh_tag,
                    db_count_badge,
                    schema_picker_open,
                    badge_label: badge,
                    badge_bg: BG_CARD,
                    badge_fg: TEXT_SECONDARY,
                    menu_target: SqlTreeMenuTarget::Source {
                        sid: sid_ctx,
                        name: sname_ctx,
                    },
                },
                cx.listener(move |this, _, window, cx| {
                    this.toggle_source_node(sid_toggle.clone(), window, cx);
                }),
                cx,
            ));
            rows.extend(child_rows);
        }
    }

    fn push_redis_source_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        filter: &str,
        cx: &mut Context<Self>,
    ) {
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
            let badge = if rsrc.mode == RedisDeployMode::Cluster {
                "Cluster"
            } else {
                "Redis"
            };
            rows.push(self.render_source_tree_row(
                SourceTreeRowSpec {
                    id_prefix: "redis",
                    source_id: &rid,
                    leading: div().w(px(11.0)).flex_shrink_0().into_any_element(),
                    icon_el: db_engine_icon_with_status(
                        db_engine_icon(DbPreset::Redis, 15.0).into_any_element(),
                        15.0,
                        connected,
                        is_prod.then_some(ACCENT_RED),
                    )
                    .into_any_element(),
                    title: rsrc.name.clone(),
                    read_only: rsrc.read_only,
                    ssh_tag: None,
                    db_count_badge: None,
                    schema_picker_open: false,
                    badge_label: badge,
                    badge_bg: ACCENT_RED_BG,
                    badge_fg: ACCENT_RED,
                    menu_target: SqlTreeMenuTarget::RedisSource {
                        rid: rid.clone(),
                        name: rsrc.name.clone(),
                    },
                },
                cx.listener(move |this, _, window, cx| {
                    this.open_redis_tab(rid_open.clone(), window, cx);
                }),
                cx,
            ));
        }
    }

    fn render_source_tree_row(
        &self,
        spec: SourceTreeRowSpec<'_>,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let group_name = SharedString::from(format!("{}-src-g-{}", spec.id_prefix, spec.source_id));
        let row_id = SharedString::from(format!("{}-src-{}", spec.id_prefix, spec.source_id));
        let more_id = SharedString::from(format!("{}-src-more-{}", spec.id_prefix, spec.source_id));
        let target_ctx = spec.menu_target.clone();
        let target_more = spec.menu_target;

        div()
            .id(row_id)
            .group(group_name.clone())
            .h(px(28.0))
            .pl(px(6.0))
            .pr_1p5()
            .rounded(px(RADIUS_MD - 2.0))
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_HOVER)))
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(on_click)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.tree_context_menu = Some(SqlTreeContextMenu {
                        target: target_ctx.clone(),
                        position: ev.position,
                        submenu: None,
                    });
                    cx.notify();
                }),
            )
            .child(spec.leading)
            .child(spec.icon_el)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::text_caption())
                    .line_height(crate::theme::lh_caption())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(spec.title),
            )
            .when(spec.read_only, |d| {
                d.child(icon(IconName::Lock, 11.0).text_color(c(ACCENT_AMBER)))
            })
            .when_some(spec.ssh_tag, |d, label| {
                d.child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .bg(c(ACCENT_BLUE_BG))
                        .text_size(crate::theme::text_micro())
                        .text_color(c(ACCENT_BLUE))
                        .child(label),
                )
            })
            .when_some(spec.db_count_badge, |d, (vis, total)| {
                let is_filtered = vis < total;
                let active = spec.schema_picker_open;
                let sid_pick = spec.source_id.to_owned();
                let pill_id = SharedString::from(format!(
                    "{}-src-dbs-{}",
                    spec.id_prefix, spec.source_id
                ));
                d.child(
                    div()
                        .id(pill_id)
                        .flex_shrink_0()
                        .px_1p5()
                        .py(px(1.0))
                        .rounded_sm()
                        .cursor_pointer()
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_micro())
                        .bg(c(if active || is_filtered {
                            ACCENT_BLUE_BG
                        } else {
                            BG_CARD
                        }))
                        .text_color(c(if active || is_filtered {
                            ACCENT_BLUE
                        } else {
                            TEXT_MUTED
                        }))
                        .hover(|s| s.bg(c(ACCENT_BLUE_BG)).text_color(c(ACCENT_BLUE)))
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(format!(
                                "已显示 {vis} / {total} 个数据库（点击选择）"
                            ))
                            .build(window, cx)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                if this
                                    .schema_picker
                                    .as_ref()
                                    .is_some_and(|p| p.source_id == sid_pick)
                                {
                                    this.schema_picker = None;
                                    cx.notify();
                                } else {
                                    this.open_schema_picker(
                                        sid_pick.clone(),
                                        ev.position,
                                        window,
                                        cx,
                                    );
                                }
                            }),
                        )
                        .child(format!("{vis}/{total}")),
                )
            })
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .px_1p5()
                            .py(px(1.0))
                            .rounded_sm()
                            .bg(c(spec.badge_bg))
                            .text_size(crate::theme::text_micro())
                            .text_color(c(spec.badge_fg))
                            .group_hover(group_name.clone(), |s| s.opacity(0.0))
                            .child(spec.badge_label),
                    )
                    .child(
                        icon_action_trigger(more_id, false)
                            .absolute()
                            .right_0()
                            .w(px(22.0))
                            .h(px(22.0))
                            .opacity(0.0)
                            .group_hover(group_name, |s| s.opacity(1.0))
                            .tooltip(tip("实例操作（也可右键）"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.tree_context_menu = Some(SqlTreeContextMenu {
                                        target: target_more.clone(),
                                        position: ev.position,
                                        submenu: None,
                                    });
                                    cx.notify();
                                }),
                            )
                            .child(icon(IconName::Ellipsis, 13.0)),
                    ),
            )
            .into_any_element()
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

            let sid_ctx = sid.to_owned();
            let db_ctx = db_name.to_owned();
            let sc_ctx = schema.to_owned();
            let tn_ctx = tbl.name.clone();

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
                    .h(px(24.0))
                    .pl(px(indent))
                    .pr_2()
                    .rounded(px(RADIUS_MD - 2.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_HOVER)))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(crate::theme::text_caption())
                    .line_height(crate::theme::lh_caption())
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
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.tree_context_menu = Some(SqlTreeContextMenu {
                                target: SqlTreeMenuTarget::Table {
                                    sid: sid_ctx.clone(),
                                    db_name: db_ctx.clone(),
                                    schema: sc_ctx.clone(),
                                    table_name: tn_ctx.clone(),
                                },
                                position: ev.position,
                                submenu: None,
                            });
                            cx.notify();
                        }),
                    )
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
}

struct SourceTreeRowSpec<'a> {
    id_prefix: &'static str,
    source_id: &'a str,
    leading: AnyElement,
    icon_el: AnyElement,
    title: String,
    read_only: bool,
    ssh_tag: Option<&'static str>,
    db_count_badge: Option<(usize, usize)>,
    schema_picker_open: bool,
    badge_label: &'static str,
    badge_bg: u32,
    badge_fg: u32,
    menu_target: SqlTreeMenuTarget,
}
