use aio_db::{ConnectionType, DbPreset, RedisDeployMode, SqlRisk};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::ButtonVariants as _;
use gpui_component::checkbox::Checkbox;
use gpui_component::input::Input;
use gpui_component::popover::Popover;

use super::engine_icons::db_engine_icon;
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN_BG, ACCENT_GREEN_BORDER, ACCENT_GREEN_TEXT, ACCENT_RED,
    ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_FLOAT, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_FLOAT, BORDER_SUBTLE, EDITOR_BG, IconName, ModalSize, RADIUS_LG, RADIUS_MD, RADIUS_SM,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, compact_button,
    compact_ghost_button, icon, primary_button, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    control_inset_shadow, form_field, icon_action_trigger, menu_item_row, menu_panel,
    segmented_item, segmented_track, select_trigger_button,
};
use crate::views::modals::{form_input, form_input_frame, modal_backdrop, modal_shadow};
use crate::views::sql::{ConnectionFormState, SqlOverlay, SqlWorkbenchView};

struct ConfirmSqlModalData {
    tab_id: String,
    target_id: String,
    source_name: String,
    risk: SqlRisk,
    statements: Vec<String>,
}

impl SqlWorkbenchView {
    pub(super) fn render_overlay(
        &self,
        overlay: SqlOverlay,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        modal_backdrop("sql-modal-backdrop")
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
                                ConfirmSqlModalData {
                                    tab_id,
                                    target_id,
                                    source_name,
                                    risk,
                                    statements,
                                },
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
        let locked_redis_edit = form.editing_id.is_some() && form.editing_is_redis;
        let connection_card = self.render_connection_params_card(&form, cx);

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .max_h(px(680.0))
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(BORDER_FLOAT))
            .rounded(px(RADIUS_LG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(db_engine_icon(form.preset, 17.0))
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            ),
                    )
                    .child(
                        icon_action_trigger("sql-conn-close", false)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = None;
                                cx.notify();
                            }))
                            .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            // Body (block scroll viewport wrapping flex_col content so cards never shrink)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-conn-body")
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3p5()
                            // Row 1: Display Name + Engine (50% / 50%)
                            .child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_3()
                                    .child(
                                        form_field(
                                            "连接名称",
                                            None,
                                            form_input(&self.form_inputs.name, false),
                                        )
                                        .flex_1(),
                                    )
                                    .child(
                                        form_field(
                                            "数据库引擎",
                                            locked_redis_edit.then_some("已锁定"),
                                            self.render_engine_dropdown(&form, cx),
                                        )
                                        .flex_1(),
                                    ),
                            )
                            // Row 2: Grouped connection parameters card
                            .child(connection_card)
                            // Row 3: Tags
                            .child(form_field(
                                "标签",
                                None,
                                self.render_tag_editor(&form, cx),
                            ))
                            // Test feedback banner
                            .when_some(form.test_feedback.as_ref(), |d, fb| {
                                d.child(render_connection_feedback_banner(fb))
                            }),
                    ),
            )
            // Footer
            .child(
                div()
                    .px_5()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        compact_button("sql-conn-test")
                            .h(px(30.0))
                            .icon(IconName::Activity)
                            .label(if form.testing {
                                "测试中…"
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
                                compact_ghost_button("sql-conn-cancel")
                                    .h(px(30.0))
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.overlay = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                primary_button("sql-conn-save")
                                    .label("保存连接")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_connection_form(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_connection_params_card(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_file = form.preset.is_file_based();
        let is_redis = form.preset.is_redis();

        div()
            .w_full()
            .rounded(px(RADIUS_LG))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3p5()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_size(text_micro())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_MUTED))
                            .child(if is_file { "文件配置" } else { "连接配置" }),
                    )
                    .when(!is_file, |d| {
                        d.child(
                            segmented_track().children(
                                [
                                    (ConnectionType::Default, "标准连接"),
                                    (ConnectionType::UnixSocket, "Socket"),
                                    (ConnectionType::UrlOnly, "URL"),
                                ]
                                .into_iter()
                                .map(|(ct, label)| {
                                    let active = form.connection_type == ct;
                                    segmented_item(
                                        SharedString::from(format!("sql-ct-{ct:?}")),
                                        active,
                                    )
                                    .h(px(22.0))
                                    .px_2p5()
                                    .text_size(text_micro())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(SqlOverlay::ConnectionForm(f)) =
                                            &mut this.overlay
                                        {
                                            f.connection_type = ct;
                                            f.test_feedback = None;
                                            cx.notify();
                                        }
                                    }))
                                    .child(label)
                                }),
                            ),
                        )
                    }),
            )
            .child(
                div()
                    .p_3p5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(is_file, |d| {
                        d.child(form_field(
                            "SQLite 文件路径",
                            None,
                            form_input(&self.form_inputs.file, false),
                        ))
                    })
                    .when(
                        !is_file && form.connection_type == ConnectionType::UrlOnly,
                        |d| {
                            d.child(form_field(
                                "连接 URL",
                                None,
                                form_input(&self.form_inputs.url, false),
                            ))
                        },
                    )
                    .when(
                        !is_file && form.connection_type == ConnectionType::UnixSocket,
                        |d| {
                            d.child(form_field(
                                "Unix Socket 路径",
                                None,
                                form_input(&self.form_inputs.socket, false),
                            ))
                        },
                    )
                    .when(
                        !is_file && form.connection_type == ConnectionType::Default,
                        |d| {
                            d.when(
                                is_redis && form.redis_mode == RedisDeployMode::Cluster,
                                |d| {
                                    d.child(form_field(
                                        "集群种子节点",
                                        Some("逗号分隔 host:port"),
                                        form_input(&self.form_inputs.cluster_nodes, false),
                                    ))
                                },
                            )
                            .when(
                                !(is_redis && form.redis_mode == RedisDeployMode::Cluster),
                                |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_start()
                                            .gap_3()
                                            .child(
                                                form_field(
                                                    "主机地址",
                                                    None,
                                                    form_input(&self.form_inputs.host, false),
                                                )
                                                .flex_1(),
                                            )
                                            .child(
                                                form_field(
                                                    "端口",
                                                    None,
                                                    form_input(&self.form_inputs.port, false),
                                                )
                                                .w(px(108.0))
                                                .flex_shrink_0(),
                                            ),
                                    )
                                },
                            )
                        },
                    )
                    .when(!is_file, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_start()
                                .gap_3()
                                .child(
                                    form_field(
                                        "用户名",
                                        is_redis.then_some("ACL 可选"),
                                        form_input(&self.form_inputs.user, false),
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    form_field(
                                        "密码",
                                        None,
                                        self.render_password_field(form, cx),
                                    )
                                    .flex_1(),
                                ),
                        )
                    })
                    .when(
                        !is_file && form.connection_type != ConnectionType::UrlOnly,
                        |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_start()
                                    .gap_3()
                                    .child(
                                        form_field(
                                            if is_redis { "DB 索引" } else { "默认数据库" },
                                            is_redis.then_some("0–15"),
                                            form_input(&self.form_inputs.database, false),
                                        )
                                        .flex_1(),
                                    )
                                    .when(is_redis, |d| {
                                        d.child(
                                            form_field(
                                                "部署与传输",
                                                None,
                                                div()
                                                    .h(px(34.0))
                                                    .flex()
                                                    .items_center()
                                                    .gap_3()
                                                    .child(
                                                        segmented_track().children(
                                                            [
                                                                (
                                                                    RedisDeployMode::Standalone,
                                                                    "单机",
                                                                ),
                                                                (
                                                                    RedisDeployMode::Cluster,
                                                                    "集群",
                                                                ),
                                                            ]
                                                            .into_iter()
                                                            .map(|(mode, label)| {
                                                                let active =
                                                                    form.redis_mode == mode;
                                                                segmented_item(
                                                                    SharedString::from(format!(
                                                                        "redis-mode-{mode:?}"
                                                                    )),
                                                                    active,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if let Some(
                                                                            SqlOverlay::ConnectionForm(
                                                                                f,
                                                                            ),
                                                                        ) = &mut this.overlay
                                                                        {
                                                                            f.redis_mode = mode;
                                                                            cx.notify();
                                                                        }
                                                                    },
                                                                ))
                                                                .child(label)
                                                            }),
                                                        ),
                                                    )
                                                    .child(
                                                        Checkbox::new("redis-toggle-tls")
                                                            .small()
                                                            .label("TLS")
                                                            .checked(form.redis_tls)
                                                            .on_change(cx.listener(
                                                                |this, checked: &bool, _, cx| {
                                                                    if let Some(
                                                                        SqlOverlay::ConnectionForm(
                                                                            f,
                                                                        ),
                                                                    ) = &mut this.overlay
                                                                    {
                                                                        f.redis_tls = *checked;
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            )),
                                                    ),
                                            )
                                            .flex_1(),
                                        )
                                    }),
                            )
                        },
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

        if locked_edit && editing_is_redis {
            return div()
                .w_full()
                .h(px(34.0))
                .px_3()
                .rounded(px(RADIUS_MD))
                .bg(c(BG_INPUT))
                .border_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_center()
                .gap_2()
                .text_size(text_ui())
                .text_color(c(TEXT_SECONDARY))
                .child(db_engine_icon(selected, 15.0))
                .child(selected.label())
                .into_any_element();
        }

        let trigger = select_trigger_button("sql-engine-dropdown")
            .shadow(control_inset_shadow())
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(db_engine_icon(selected, 15.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(text_ui())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(selected.label()),
                            ),
                    )
                    .child(icon(IconName::ChevronDown, 14.0).text_color(c(TEXT_MUTED))),
            );

        Popover::new("sql-engine-popover")
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(trigger)
            .content(move |_, _, cx| {
                let pop = cx.entity();
                menu_panel().w(px(304.0)).child(
                    div()
                        .id("sql-engine-list-scroll")
                        .max_h(px(300.0))
                        .overflow_y_scroll()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .children(DbPreset::ALL.into_iter().enumerate().filter_map(
                                    |(i, preset)| {
                                        if locked_edit && preset.is_redis() != editing_is_redis {
                                            return None;
                                        }
                                        let is_sel = selected == preset;
                                        let view = view.clone();
                                        let pop = pop.clone();
                                        Some(
                                            menu_item_row(("sql-engine-opt", i), is_sel)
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
                                                                .w(px(80.0))
                                                                .flex_shrink_0()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(preset.label()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_size(text_caption())
                                                                .text_color(c(TEXT_MUTED))
                                                                .truncate()
                                                                .child(preset.description()),
                                                        ),
                                                )
                                                .when(is_sel, |d| {
                                                    d.child(
                                                        icon(IconName::Check, 13.0)
                                                            .text_color(c(ACCENT_BLUE)),
                                                    )
                                                })
                                                .on_click(move |_, window, cx| {
                                                    pop.update(cx, |st, cx| st.dismiss(window, cx));
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.switch_form_preset(preset, window, cx);
                                                    });
                                                }),
                                        )
                                    },
                                )),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_password_field(
        &self,
        form: &ConnectionFormState,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !form.has_saved_password {
            return form_input(&self.form_inputs.password, false).into_any_element();
        }
        let (sym, hint) = if form.forget_password {
            (IconName::RefreshCw, "撤销清除原密码")
        } else {
            (IconName::X, "保存时清除原密码")
        };
        form_input_frame(false)
            .h(px(34.0))
            .pr_1p5()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Input::new(&self.form_inputs.password)
                            .h(px(32.0))
                            .px_0()
                            .text_size(text_ui())
                            .appearance(false),
                    ),
            )
            .child(
                div()
                    .id("sql-forget-password")
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(RADIUS_SM))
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
                            this.form_inputs.password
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
        crate::ui::render_tag_editor(
            "remove-db-tag",
            "sql-choose-tag",
            &form.tags,
            known,
            &self.form_inputs.tag_input,
            |this, tag, cx| {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay {
                    f.tags.retain(|name| name != &tag);
                    cx.notify();
                }
            },
            |this, tag, cx| {
                if let Some(SqlOverlay::ConnectionForm(f)) = &mut this.overlay
                    && !f.tags.contains(&tag)
                {
                    f.tags.push(tag);
                    cx.notify();
                }
            },
            cx,
        )
        .into_any_element()
    }

    fn render_confirm_sql_modal(
        &self,
        data: ConfirmSqlModalData,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ConfirmSqlModalData {
            tab_id,
            target_id,
            source_name,
            risk,
            statements,
        } = data;
        let preview = statements.join(";\n");
        div()
            .w(px(ModalSize::Md.width_px()))
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(ACCENT_RED))
            .rounded(px(RADIUS_LG))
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
                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(BORDER_FLOAT))
            .rounded(px(RADIUS_LG))
            .shadow(modal_shadow())
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("删除数据源「{source_name}」？")),
            )
            .child(
                div()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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

fn render_connection_feedback_banner(feedback: &Result<String, String>) -> gpui::Div {
    match feedback {
        Ok(msg) => div()
            .px_3()
            .py_2()
            .rounded(px(RADIUS_MD))
            .bg(c(ACCENT_GREEN_BG))
            .border_1()
            .border_color(c(ACCENT_GREEN_BORDER))
            .flex()
            .items_center()
            .gap_2()
            .text_size(text_caption())
            .text_color(c(ACCENT_GREEN_TEXT))
            .child(icon(IconName::Check, 14.0).flex_shrink_0())
            .child(msg.clone()),
        Err(err) => div()
            .px_3()
            .py_2()
            .rounded(px(RADIUS_MD))
            .bg(c(ACCENT_RED_BG))
            .border_1()
            .border_color(c(ACCENT_RED_BORDER))
            .flex()
            .items_center()
            .gap_2()
            .text_size(text_caption())
            .text_color(c(ACCENT_RED_TEXT))
            .child(icon(IconName::TriangleAlert, 14.0).flex_shrink_0())
            .child(err.clone()),
    }
}
