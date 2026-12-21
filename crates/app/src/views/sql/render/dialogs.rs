use aio_db::{ConnectionType, DbPreset, RedisDeployMode, SqlRisk};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use super::{field_label, toggle_chip};
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_HOVER,
    BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, ModalSize, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, matched_dropdown_menu, tip, width_probe,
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
        let is_file = form.preset.is_file_based();
        let is_redis = form.preset.is_redis();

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
            // Clean Header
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
                    .when(true, |d| {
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
                                    .text_size(crate::theme::fs(11.0))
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

        matched_dropdown_menu(trigger, true, 260.0, move |mut menu, _, _| {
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
                            .gap_2()
                            .child(
                                div()
                                    .w(px(76.0))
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
                                    .text_size(crate::theme::fs(11.0))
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
            menu.max_h(px(320.0)).scrollable(true)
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

        let measured = std::rc::Rc::new(std::cell::Cell::new(0.0_f32));
        let probe_slot = std::rc::Rc::clone(&measured);
        form_input_frame(false)
            .relative()
            .min_h(px(34.0))
            .py_1()
            .gap_1()
            .when(!form.tags.is_empty(), |d| d.pl_1p5())
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                input.update(cx, |st, cx| st.focus(w, cx));
            })
            .child(width_probe(probe_slot))
            .child(chips)
            .when(!known.is_empty(), |d| {
                d.pr_1().child(
                    Button::new("sql-choose-tag")
                        .xsmall()
                        .ghost()
                        .icon(IconName::ChevronDown)
                        .tooltip("选择已有标签")
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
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
                            let w = measured.get();
                            let width = px(if w > 1.0 { w } else { 220.0 });
                            menu.min_w(width)
                                .max_w(width)
                                .max_h(px(220.0))
                                .scrollable(true)
                        }),
                )
            })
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
