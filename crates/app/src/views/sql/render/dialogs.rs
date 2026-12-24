use aio_db::{ConnectionType, DbPreset, RedisDeployMode, SqlRisk};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::Input;
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};

use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN_BG, ACCENT_GREEN_BORDER, ACCENT_GREEN_TEXT, ACCENT_RED,
    ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_ACTIVE, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, EDITOR_BG, IconName, ModalSize, RADIUS_LG, RADIUS_MD, RADIUS_SM,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, action_button, c, icon, is_light_theme,
    matched_dropdown_menu, text_caption, text_subtitle, text_ui, tip, width_probe,
};
use crate::ui::{
    form_field, form_helper, form_section_divider, icon_action_trigger, segmented_item,
    segmented_track, select_trigger_button,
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
        let locked_redis_edit = form.editing_id.is_some() && form.editing_is_redis;

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_w_full()
            .max_h(px(680.0))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .rounded(px(RADIUS_LG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .px_5()
                    .py_4()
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
                            .gap_2p5()
                            .child(icon(IconName::Database, 16.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(text_subtitle())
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
            // Body (disciplined 50% / 50% Swiss grid)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("sql-conn-body")
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Section 1: Engine + Display Name (exact 50% / 50% axis)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_3()
                            .child(
                                form_field(
                                    "数据库引擎",
                                    locked_redis_edit.then_some("已锁定"),
                                    self.render_engine_dropdown(&form, cx),
                                )
                                .flex_1(),
                            )
                            .child(
                                form_field(
                                    "连接名称",
                                    None,
                                    form_input(&self.f_name, false),
                                )
                                .flex_1(),
                            ),
                    )
                    .child(form_section_divider())
                    // Section 2: Connection Parameters & Credentials
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            // Connection type (+ Redis deploy mode & TLS)
                            .when(!is_file, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_start()
                                        .gap_3()
                                        .child(
                                            form_field(
                                                "连接方式",
                                                None,
                                                segmented_track().w_full().children(
                                                    [
                                                        (ConnectionType::Default, "标准连接"),
                                                        (ConnectionType::UnixSocket, "Unix Socket"),
                                                        (ConnectionType::UrlOnly, "连接 URL"),
                                                    ]
                                                    .into_iter()
                                                    .map(|(ct, label)| {
                                                        let active = form.connection_type == ct;
                                                        segmented_item(
                                                            SharedString::from(format!(
                                                                "sql-ct-{ct:?}"
                                                            )),
                                                            active,
                                                        )
                                                        .flex_1()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if let Some(
                                                                    SqlOverlay::ConnectionForm(f),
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
                                            )
                                            .when(is_redis, |f| f.flex_1())
                                            .when(!is_redis, |f| f.w(px(294.0))),
                                        )
                                        .when(is_redis, |d| {
                                            d.child(
                                                form_field(
                                                    "部署与传输",
                                                    None,
                                                    div()
                                                        .h(px(30.0))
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
                                                                        SharedString::from(
                                                                            format!(
                                                                                "redis-mode-{mode:?}"
                                                                            ),
                                                                        ),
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
                                                        .child(
                                                            Checkbox::new("redis-toggle-tls")
                                                                .small()
                                                                .label("TLS")
                                                                .checked(form.redis_tls)
                                                                .on_change(cx.listener(
                                                                    |this,
                                                                     checked: &bool,
                                                                     _,
                                                                     cx| {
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
                            })
                            // File-based (SQLite)
                            .when(is_file, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1p5()
                                        .child(form_field(
                                            "SQLite 文件路径",
                                            None,
                                            form_input(&self.f_file, false),
                                        ))
                                        .child(form_helper("目标文件不存在时将在连接后自动创建")),
                                )
                            })
                            // Network fields driven by ConnectionType
                            .when(
                                !is_file && form.connection_type == ConnectionType::UrlOnly,
                                |d| {
                                    d.child(form_field(
                                        "连接 URL",
                                        None,
                                        form_input(&self.f_url, false),
                                    ))
                                },
                            )
                            .when(
                                !is_file && form.connection_type == ConnectionType::UnixSocket,
                                |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .items_start()
                                            .gap_3()
                                            .child(
                                                form_field(
                                                    "Unix Socket 路径",
                                                    None,
                                                    form_input(&self.f_socket, false),
                                                )
                                                .flex_1(),
                                            )
                                            .child(
                                                form_field(
                                                    if is_redis { "DB 索引" } else { "默认数据库" },
                                                    is_redis.then_some("0–15"),
                                                    form_input(&self.f_database, false),
                                                )
                                                .w(px(186.0))
                                                .flex_shrink_0(),
                                            ),
                                    )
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
                                                form_input(&self.f_cluster_nodes, false),
                                            ))
                                        },
                                    )
                                    .when(
                                        !(is_redis && form.redis_mode == RedisDeployMode::Cluster),
                                        |d| {
                                            // Exact 50% / 50% spine: Host (50%) | Port (96px) + Default DB (flex_1)
                                            d.child(
                                                div()
                                                    .flex()
                                                    .items_start()
                                                    .gap_3()
                                                    .child(
                                                        form_field(
                                                            "主机地址",
                                                            None,
                                                            form_input(&self.f_host, false),
                                                        )
                                                        .flex_1(),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .items_start()
                                                            .gap_3()
                                                            .child(
                                                                form_field(
                                                                    "端口",
                                                                    None,
                                                                    form_input(&self.f_port, false),
                                                                )
                                                                .w(px(96.0))
                                                                .flex_shrink_0(),
                                                            )
                                                            .child(
                                                                form_field(
                                                                    if is_redis {
                                                                        "DB 索引"
                                                                    } else {
                                                                        "默认数据库"
                                                                    },
                                                                    is_redis.then_some("0–15"),
                                                                    form_input(
                                                                        &self.f_database,
                                                                        false,
                                                                    ),
                                                                )
                                                                .flex_1(),
                                                            ),
                                                    ),
                                            )
                                        },
                                    )
                                },
                            )
                            // Credentials row (50% / 50% axis aligned with Engine / Host)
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
                                                form_input(&self.f_user, false),
                                            )
                                            .flex_1(),
                                        )
                                        .child(
                                            form_field(
                                                "密码",
                                                None,
                                                self.render_password_field(&form, cx),
                                            )
                                            .flex_1(),
                                        ),
                                )
                            }),
                    )
                    .child(form_section_divider())
                    // Section 3: Tags & Write-Protection Hint
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(form_field(
                                "标签",
                                Some("回车添加"),
                                self.render_tag_editor(&form, cx),
                            ))
                            .child(form_helper(
                                "添加「生产」或「prod」标签将自动开启写操作二次确认",
                            )),
                    )
                    // Test feedback banner
                    .when_some(form.test_feedback.clone(), |d, fb| match fb {
                        Ok(msg) => d.child(
                            div()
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
                                .child(msg),
                        ),
                        Err(err) => d.child(
                            div()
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
                                .child(err),
                        ),
                    }),
            )
            // Footer
            .child(
                div()
                    .px_5()
                    .py_3p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        action_button("sql-conn-test")
                            .secondary()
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
                                action_button("sql-conn-cancel")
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

        if locked_edit && editing_is_redis {
            // Keep Redis editing locked to Redis so SQL/Redis storage stays clean.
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
                .text_size(text_ui())
                .text_color(c(TEXT_SECONDARY))
                .child(selected.label())
                .into_any_element();
        }

        let trigger = select_trigger_button("sql-engine-dropdown").child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text_ui())
                        .text_color(c(TEXT_PRIMARY))
                        .child(selected.label()),
                )
                .child(icon(IconName::ChevronDown, 14.0).text_color(c(TEXT_MUTED))),
        );

        matched_dropdown_menu(trigger, true, 294.0, move |mut menu, _, _| {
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
                            .gap_2p5()
                            .child(
                                div()
                                    .w(px(86.0))
                                    .flex_shrink_0()
                                    .text_size(text_ui())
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
            .pr_1p5()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        Input::new(&self.f_password)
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
        let light = is_light_theme();

        let chips = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .children(form.tags.iter().enumerate().map(|(i, tag)| {
                let tag = tag.clone();
                Button::new(("remove-db-tag", i))
                    .xsmall()
                    .ghost()
                    .rounded(px(RADIUS_SM))
                    .bg(c(BG_ACTIVE))
                    .when(light, |b| b.border_1().border_color(c(BORDER_SUBTLE)))
                    .tooltip(format!("移除标签「{tag}」"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(div().max_w(px(160.0)).truncate().child(tag.clone()))
                            .child(icon(IconName::X, 12.0).text_color(c(TEXT_MUTED))),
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
                    .child(
                        Input::new(&self.f_tag_input)
                            .h(px(26.0))
                            .px_0()
                            .text_size(text_ui())
                            .appearance(false),
                    ),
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
            .rounded(px(RADIUS_LG))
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
