//! IDEA / DataGrip-style inline floating database/schema visibility picker.
//!
//! Opens beside a datasource row (from its `x/y` pill, right-click menu, or console toolbar),
//! supports live search, instant check/uncheck persistence, and one-click hiding of built-in
//! system schemas (`INFORMATION_SCHEMA`, `METRICS_SCHEMA`, `PERFORMANCE_SCHEMA`, etc.).

use std::collections::HashSet;

use aio_db::ide_db::DbDriver;
use aio_db::is_system_database;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, anchored, deferred, div, point, px,
};

use super::engine_icons::db_source_icon;
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_FLOAT, BG_HOVER, BG_INPUT, BORDER_FLOAT,
    BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD, SYN_FUNCTION, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, text_caption, text_micro,
};
use crate::ui::{compact_search_filter_input, icon_action_trigger};
use crate::views::modals::modal_shadow;
use crate::views::sql::{SqlSchemaPicker, SqlWorkbenchView};

impl SqlWorkbenchView {
    pub(super) fn render_schema_picker(
        &self,
        picker: SqlSchemaPicker,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let sid = picker.source_id.clone();
        let src = self.source_by_id(&sid);
        let source_name = src
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "数据源".to_owned());
        let driver = src.map(|s| s.driver).unwrap_or(DbDriver::Mysql);
        let default_db = src.map(|s| s.database.trim().to_owned()).unwrap_or_default();
        let source_icon = src
            .map(|s| db_source_icon(s, 15.0))
            .unwrap_or_else(|| {
                icon(IconName::Database, 14.0)
                    .text_color(c(ACCENT_BLUE))
                    .into_any_element()
            });

        let all_dbs = self.all_databases_for_source(&sid);
        let visible_dbs = self.visible_databases_for_source(&sid);
        let visible_set: HashSet<&str> = visible_dbs.iter().map(String::as_str).collect();
        let loading = self.loading_nodes.contains(&format!("src:{sid}"));
        let load_err = self.source_errors.get(&sid).cloned();

        let query = self
            .schema_picker_filter
            .read(cx)
            .value()
            .trim()
            .to_ascii_lowercase();
        let has_query = !query.is_empty();

        let mut business_dbs = Vec::new();
        let mut system_dbs = Vec::new();
        let mut any_system_total = false;
        for db in &all_dbs {
            let is_sys = is_system_database(driver, db);
            if is_sys {
                any_system_total = true;
            }
            if !query.is_empty() && !db.to_ascii_lowercase().contains(&query) {
                continue;
            }
            if is_sys {
                system_dbs.push(db.clone());
            } else {
                business_dbs.push(db.clone());
            }
        }
        let matched_all: Vec<String> = business_dbs
            .iter()
            .chain(system_dbs.iter())
            .cloned()
            .collect();

        let vp = window.viewport_size();
        let vp_w = f32::from(vp.width);
        let vp_h = f32::from(vp.height);
        let panel_w = 286.0_f32;
        let approx_h = 436.0_f32;
        let x = (f32::from(picker.position.x) + 10.0).clamp(8.0, (vp_w - panel_w - 8.0).max(8.0));
        let y = (f32::from(picker.position.y) - 18.0).clamp(44.0, (vp_h - approx_h - 12.0).max(44.0));
        let pos = point(px(x), px(y));

        let sid_all = sid.clone();
        let matched_for_all = has_query.then(|| matched_all.clone());
        let sid_biz = sid.clone();
        let sid_clear = sid.clone();
        let matched_for_clear = has_query.then(|| matched_all.clone());

        let has_customized = self.store.visible_databases_by_source.contains_key(&sid);
        let footer_hint = if has_customized {
            "勾选即生效并自动保存"
        } else if !default_db.is_empty() && all_dbs.iter().any(|d| d == &default_db) {
            "默认仅展示连接默认库，可自由勾选"
        } else {
            "默认已隐藏系统库，勾选即生效"
        };

        let mut list_rows: Vec<AnyElement> = Vec::new();
        for (i, db_name) in business_dbs.iter().enumerate() {
            let checked = visible_set.contains(db_name.as_str());
            let is_default = !default_db.is_empty() && db_name == &default_db;
            list_rows.push(self.render_schema_picker_row(
                ("sql-sp-biz", i),
                &sid,
                db_name,
                checked,
                is_default,
                false,
                cx,
            ));
        }
        if !system_dbs.is_empty() {
            list_rows.push(
                div()
                    .pt_2()
                    .pb_1()
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(text_micro())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_MUTED))
                    .child("系统库")
                    .child(format!("{}", system_dbs.len()))
                    .into_any_element(),
            );
            for (i, db_name) in system_dbs.iter().enumerate() {
                let checked = visible_set.contains(db_name.as_str());
                let is_default = !default_db.is_empty() && db_name == &default_db;
                list_rows.push(self.render_schema_picker_row(
                    ("sql-sp-sys", i),
                    &sid,
                    db_name,
                    checked,
                    is_default,
                    true,
                    cx,
                ));
            }
        }

        deferred(
            div()
                .id("sql-schema-picker-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.schema_picker = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.schema_picker = None;
                        cx.notify();
                    }),
                )
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    anchored().position(pos).child(
                        div()
                            .id("sql-schema-picker-card")
                            .w(px(panel_w))
                            .rounded(px(RADIUS_LG))
                            .bg(c(BG_FLOAT))
                            .border_1()
                            .border_color(c(BORDER_FLOAT))
                            .shadow(modal_shadow())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            // Header: Source + live visible/total pill + Close
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(source_icon)
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(text_caption())
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(source_name),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .when(!all_dbs.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .px_1p5()
                                                        .py(px(1.0))
                                                        .rounded_sm()
                                                        .bg(c(ACCENT_BLUE_BG))
                                                        .font_family("JetBrains Mono")
                                                        .text_size(text_micro())
                                                        .text_color(c(ACCENT_BLUE))
                                                        .child(format!(
                                                            "{}/{}",
                                                            visible_dbs.len(),
                                                            all_dbs.len()
                                                        )),
                                                )
                                            })
                                            .child(
                                                icon_action_trigger("sql-sp-close", false)
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.schema_picker = None;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(IconName::X, 12.5)
                                                            .text_color(c(TEXT_MUTED)),
                                                    ),
                                            ),
                                    ),
                            )
                            // Search + Quick Actions
                            .child(
                                div()
                                    .px_2p5()
                                    .pt_2()
                                    .pb_1p5()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .flex_col()
                                    .gap_1p5()
                                    .child(compact_search_filter_input(
                                        "sql-sp-search-frame",
                                        "sql-sp-search-clear",
                                        &self.schema_picker_filter,
                                        window,
                                        cx,
                                    ))
                                    .when(!all_dbs.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .child(
                                                    picker_quick_chip(
                                                        "sql-sp-act-all",
                                                        if has_query { "全选匹配" } else { "全选" },
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.select_all_databases(
                                                            &sid_all,
                                                            matched_for_all.as_deref(),
                                                            cx,
                                                        );
                                                    })),
                                                )
                                                .when(any_system_total && !has_query, |d| {
                                                    d.child(
                                                        picker_quick_chip(
                                                            "sql-sp-act-biz",
                                                            "仅业务库",
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.select_business_databases(
                                                                    &sid_biz, cx,
                                                                );
                                                            },
                                                        )),
                                                    )
                                                })
                                                .child(
                                                    picker_quick_chip(
                                                        "sql-sp-act-clear",
                                                        if has_query { "取消匹配" } else { "清空" },
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.clear_visible_databases(
                                                            &sid_clear,
                                                            matched_for_clear.as_deref(),
                                                            cx,
                                                        );
                                                    })),
                                                ),
                                        )
                                    }),
                            )
                            // Body: Scrollable checkbox list
                            .child(
                                div()
                                    .id("sql-sp-list-scroll")
                                    .max_h(px(286.0))
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .p_1p5()
                                            .flex()
                                            .flex_col()
                                            .gap(px(1.0))
                                            .when(loading && all_dbs.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .px_2p5()
                                                        .py_5()
                                                        .text_size(text_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("正在加载数据库列表..."),
                                                )
                                            })
                                            .when_some(load_err.filter(|_| all_dbs.is_empty()), |d, err| {
                                                d.child(
                                                    div()
                                                        .px_2p5()
                                                        .py_4()
                                                        .text_size(text_caption())
                                                        .text_color(c(ACCENT_RED))
                                                        .child(format!("加载失败：{err}")),
                                                )
                                            })
                                            .when(!loading && !all_dbs.is_empty() && list_rows.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .px_2p5()
                                                        .py_5()
                                                        .text_size(text_caption())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("没有匹配的数据库"),
                                                )
                                            })
                                            .children(list_rows),
                                    ),
                            )
                            // Footer hint
                            .child(
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .border_t_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(footer_hint),
                            ),
                    ),
                ),
        )
        .with_priority(3)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_schema_picker_row(
        &self,
        id: (&'static str, usize),
        sid: &str,
        db_name: &str,
        checked: bool,
        is_default: bool,
        is_system: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let sid_owned = sid.to_owned();
        let db_owned = db_name.to_owned();
        let label = if db_name.is_empty() {
            "默认库".to_owned()
        } else {
            db_name.to_owned()
        };

        div()
            .id(id)
            .h(px(26.0))
            .px_2()
            .rounded(px(RADIUS_MD - 2.0))
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_HOVER)))
            .flex()
            .items_center()
            .gap_2()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.toggle_database_visibility(&sid_owned, &db_owned, cx);
            }))
            .child(
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .flex_shrink_0()
                    .rounded(px(3.5))
                    .border_1()
                    .border_color(c(if checked { ACCENT_BLUE } else { BORDER_STRONG }))
                    .bg(c(if checked { ACCENT_BLUE } else { BG_INPUT }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |d| {
                        d.child(icon(IconName::Check, 10.0).text_color(gpui::white()))
                    }),
            )
            .child(
                icon(IconName::Database, 12.0).text_color(c(if is_system {
                    TEXT_MUTED
                } else {
                    SYN_FUNCTION
                })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text_caption())
                    .text_color(c(if is_system && !checked {
                        TEXT_MUTED
                    } else {
                        TEXT_PRIMARY
                    }))
                    .child(label),
            )
            .when(is_default, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded_sm()
                        .bg(c(ACCENT_BLUE_BG))
                        .text_size(text_micro())
                        .text_color(c(ACCENT_BLUE))
                        .child("默认"),
                )
            })
            .into_any_element()
    }
}

fn picker_quick_chip(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id))
        .h(px(22.0))
        .px_2()
        .rounded(px(RADIUS_MD - 2.0))
        .bg(c(BG_INPUT))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
        .flex()
        .items_center()
        .justify_center()
        .text_size(text_micro())
        .text_color(c(TEXT_SECONDARY))
        .child(label)
}
