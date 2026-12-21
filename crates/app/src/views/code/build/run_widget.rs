//! IDEA New UI Run Widget dropdown (`CodeOverlay::RunConfigurations`) and
//! `Edit Configurations...` modal (`CodeOverlay::EditRunConfig`).

use aio_code::{CURRENT_FILE_CONFIG_ID, RunConfigKind};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::{Input, InputState};

use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_ROW_HOVER_BG, c, fs, icon, tip,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::modal_shadow;

pub(crate) const CODE_RUN_WIDGET_WIDTH: f32 = 280.0;

/// Renders the compact monogram/icon badge for a `RunConfigKind` (Spring Boot green leaf/S, etc.).
pub(crate) fn render_run_kind_badge(kind: RunConfigKind) -> impl IntoElement {
    let (text, fg, bg) = match kind {
        RunConfigKind::SpringBoot => ("S", 0x6DB33F, 0x1E2F1E),
        RunConfigKind::JavaMain => ("J", 0xE07A5F, 0x2F221E),
        RunConfigKind::NodeScript => ("JS", 0x6AB078, 0x1E2C22),
        RunConfigKind::GoMain => ("Go", 0x4EB0B8, 0x1C2B2D),
        RunConfigKind::CargoBin => ("Rs", 0xD4A847, 0x2E281B),
        RunConfigKind::PythonScript => ("Py", 0x5B93E8, 0x1D283A),
        RunConfigKind::ShellCustom => ("$_", 0xA8B1BD, 0x282B30),
    };
    div()
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(4.0))
        .flex_shrink_0()
        .bg(c(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(fs(9.5))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(c(fg))
        .child(text)
}

impl CodeWorkbenchView {
    /// IDEA New UI Run Configurations dropdown anchored beneath the top-right Run Widget pill.
    pub(crate) fn render_run_configurations_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_id = self.build.selected_run_id.as_deref();
        let current_file_selected = selected_id == Some(CURRENT_FILE_CONFIG_ID);
        let active_file_name = self
            .active_file()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .map(ToOwned::to_owned);

        div()
            .w(px(CODE_RUN_WIDGET_WIDTH))
            .max_h(px(440.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .py_1p5()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Discovered + saved run configurations
            .when(!self.build.run_configs.is_empty(), |d| {
                d.child(
                    div()
                        .id("code-run-configs-list")
                        .max_h(px(300.0))
                        .overflow_y_scroll()
                        .px_1p5()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .children(self.build.run_configs.iter().enumerate().map(|(ix, cfg)| {
                            let is_selected = selected_id == Some(cfg.id.as_str());
                            let sel_id = cfg.id.clone();
                            let run_id = cfg.id.clone();
                            let edit_id = cfg.id.clone();
                            let profile_tag = (!cfg.active_profiles.is_empty())
                                .then(|| cfg.active_profiles.clone());

                            div()
                                .id(SharedString::from(format!("code-run-cfg-row-{ix}")))
                                .h(px(30.0))
                                .px_2()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(if is_selected {
                                    c(0x2E436E)
                                } else {
                                    c(BG_PANEL)
                                })
                                .hover(|s| {
                                    s.bg(if is_selected {
                                        c(0x2E436E)
                                    } else {
                                        c(TREE_ROW_HOVER_BG)
                                    })
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_run_configuration(sel_id.clone(), cx);
                                    this.close_overlay(window, cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(render_run_kind_badge(cfg.kind))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(fs(12.5))
                                                .font_weight(if is_selected {
                                                    gpui::FontWeight::MEDIUM
                                                } else {
                                                    gpui::FontWeight::NORMAL
                                                })
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(cfg.name.clone()),
                                        )
                                        .when_some(profile_tag, |row, prof| {
                                            row.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px_1()
                                                    .rounded_sm()
                                                    .bg(c(BG_CARD))
                                                    .text_size(fs(10.0))
                                                    .text_color(c(ACCENT_AMBER))
                                                    .child(prof),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(is_selected, |r| {
                                            r.child(
                                                div()
                                                    .w(px(1.0))
                                                    .h(px(14.0))
                                                    .mr_0p5()
                                                    .bg(c(BORDER_STRONG)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-run-cfg-play-{ix}"
                                                )))
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .tooltip(tip("立即运行"))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.close_overlay(window, cx);
                                                    this.run_configuration_by_id(run_id.clone(), cx);
                                                }))
                                                .child(
                                                    icon(IconName::Play, 12.0)
                                                        .text_color(c(ACCENT_GREEN)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-run-cfg-edit-{ix}"
                                                )))
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .tooltip(tip("编辑此启动配置"))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.open_edit_run_configs_modal(
                                                        Some(edit_id.clone()),
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(IconName::Pencil, 11.0)
                                                        .text_color(c(TEXT_SECONDARY)),
                                                ),
                                        ),
                                )
                        })),
                )
                .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
            })
            .when(self.build.run_configs.is_empty(), |d| {
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .text_size(fs(11.5))
                        .text_color(c(TEXT_MUTED))
                        .child("未自动发现应用启动类（支持 Spring Boot / Java / Node / Go / Cargo / Python）"),
                )
                .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
            })
            // Current File row (matching IDEA Run Widget!)
            .child(
                div()
                    .id("code-run-current-file-row")
                    .mx_1p5()
                    .h(px(30.0))
                    .px_2p5()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if current_file_selected {
                        c(0x2E436E)
                    } else {
                        c(BG_PANEL)
                    })
                    .hover(|s| {
                        s.bg(if current_file_selected {
                            c(0x2E436E)
                        } else {
                            c(TREE_ROW_HOVER_BG)
                        })
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select_run_configuration(CURRENT_FILE_CONFIG_ID.to_owned(), cx);
                        this.close_overlay(window, cx);
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::FileCode, 13.0).text_color(c(TEXT_SECONDARY)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(fs(12.5))
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("Current File"),
                            )
                            .when_some(active_file_name, |row, fname| {
                                row.child(
                                    div()
                                        .truncate()
                                        .text_size(fs(11.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(fname),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("code-run-current-file-play")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("运行当前文件"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.select_run_configuration(
                                    CURRENT_FILE_CONFIG_ID.to_owned(),
                                    cx,
                                );
                                this.close_overlay(window, cx);
                                this.run_current_file(cx);
                            }))
                            .child(icon(IconName::Play, 12.0).text_color(c(ACCENT_GREEN))),
                    ),
            )
            .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
            // Edit Configurations...
            .child(
                div()
                    .id("code-run-edit-configurations")
                    .mx_1p5()
                    .h(px(30.0))
                    .px_2p5()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(fs(12.5))
                    .text_color(c(TEXT_PRIMARY))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_edit_run_configs_modal(None, window, cx);
                    }))
                    .child(icon(IconName::Settings, 13.0).text_color(c(TEXT_SECONDARY)))
                    .child("Edit Configurations..."),
            )
    }

    /// IDEA-style `Edit Configurations...` modal with left configuration list and right form.
    pub(crate) fn render_edit_run_config_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let editing_id = self.build.editing_run_id.as_deref();
        let editing_kind = self.build.editing_run_kind;
        let target_label = match editing_kind {
            RunConfigKind::SpringBoot | RunConfigKind::JavaMain => "主类 (Main class)",
            RunConfigKind::NodeScript => "package.json 脚本名",
            RunConfigKind::GoMain => "Go 包 / 入口文件",
            RunConfigKind::CargoBin => "Cargo Binary 名称（留空默认）",
            RunConfigKind::PythonScript => "Python 脚本路径",
            RunConfigKind::ShellCustom => "Shell 执行命令",
        };

        div()
            .w(px(760.0))
            .h(px(560.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .px_4()
                    .py_3()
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
                            .gap_2()
                            .child(icon(IconName::Play, 14.0).text_color(c(ACCENT_GREEN)))
                            .child(
                                div()
                                    .text_size(fs(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("运行配置 (Run Configurations)"),
                            ),
                    )
                    .child(
                        div()
                            .id("code-run-modal-close")
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            }))
                            .child(icon(IconName::X, 13.0).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            // Error banner
            .when_some(self.overlay_error.clone(), |d, err| {
                d.child(
                    div()
                        .px_4()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(11.5))
                        .text_color(c(ACCENT_RED))
                        .child(err),
                )
            })
            // Split body: Left list + Right form
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    // Left sidebar list of configurations
                    .child(
                        div()
                            .w(px(230.0))
                            .h_full()
                            .flex_shrink_0()
                            .bg(c(BG_CHROME))
                            .border_r_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(34.0))
                                    .px_2p5()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(fs(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child("配置列表"),
                                    )
                                    .child(
                                        div()
                                            .id("code-run-cfg-add")
                                            .h(px(22.0))
                                            .px_2()
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .bg(c(ACCENT_BLUE_BG))
                                            .hover(|s| s.opacity(0.9))
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(fs(11.0))
                                            .text_color(c(ACCENT_BLUE))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.create_custom_run_config(window, cx);
                                            }))
                                            .child(
                                                icon(IconName::Plus, 11.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                            .child("新建"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-run-modal-list-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_scroll()
                                    .p_1p5()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .children(self.build.run_configs.iter().enumerate().map(
                                        |(ix, cfg)| {
                                            let active = editing_id == Some(cfg.id.as_str());
                                            let click_id = cfg.id.clone();
                                            let del_id = cfg.id.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-run-modal-item-{ix}"
                                                )))
                                                .h(px(30.0))
                                                .px_2()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(if active {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CHROME)
                                                })
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1p5()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.load_run_config_into_editor(
                                                        &click_id, window, cx,
                                                    );
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(render_run_kind_badge(cfg.kind))
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(fs(12.0))
                                                                .text_color(if active {
                                                                    c(TEXT_PRIMARY)
                                                                } else {
                                                                    c(TEXT_SECONDARY)
                                                                })
                                                                .child(cfg.name.clone()),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "code-run-modal-del-{ix}"
                                                        )))
                                                        .w(px(20.0))
                                                        .h(px(20.0))
                                                        .rounded_sm()
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .hover(|s| {
                                                            s.bg(c(ACCENT_RED_BG))
                                                                .text_color(c(ACCENT_RED))
                                                        })
                                                        .tooltip(tip("删除此配置"))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| cx.stop_propagation(),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.delete_run_config(
                                                                    del_id.clone(),
                                                                    window,
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            icon(IconName::Trash, 11.0)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                )
                                        },
                                    )),
                            ),
                    )
                    // Right configuration form
                    .child(
                        div()
                            .id("code-run-modal-form-scroll")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .px_5()
                            .py_4()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(render_run_kind_badge(editing_kind))
                                    .child(
                                        div()
                                            .text_size(fs(12.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(editing_kind.label()),
                                    ),
                            )
                            .child(render_run_form_row("配置名称", &self.build.run_name_input))
                            .child(render_run_form_row(
                                target_label,
                                &self.build.run_target_input,
                            ))
                            .child(render_run_form_row(
                                "工作目录 (Working directory)",
                                &self.build.run_wd_input,
                            ))
                            .when(editing_kind == RunConfigKind::SpringBoot, |d| {
                                d.child(render_run_form_row(
                                    "Active profiles (Spring Boot)",
                                    &self.build.run_profiles_input,
                                ))
                            })
                            .when(editing_kind.is_jvm(), |d| {
                                d.child(render_run_form_row(
                                    "VM options (JVM 参数)",
                                    &self.build.run_vm_input,
                                ))
                            })
                            .child(render_run_form_row(
                                "Program arguments (启动参数)",
                                &self.build.run_args_input,
                            ))
                            .child(render_run_form_row(
                                "Environment variables (环境变量)",
                                &self.build.run_env_input,
                            )),
                    ),
            )
            // Footer
            .child(
                div()
                    .px_5()
                    .py_3()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child("自动复用当前工作空间的 Maven settings.xml 与 JAVA_HOME 配置"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("code-run-modal-cancel")
                                    .h(px(30.0))
                                    .px_3p5()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .text_size(fs(12.0))
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("code-run-modal-save")
                                    .h(px(30.0))
                                    .px_3p5()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(ACCENT_BLUE_BG)))
                                    .flex()
                                    .items_center()
                                    .text_size(fs(12.0))
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_edit_run_config(false, window, cx);
                                    }))
                                    .child("保存"),
                            )
                            .child(
                                div()
                                    .id("code-run-modal-save-run")
                                    .h(px(30.0))
                                    .px_4()
                                    .rounded_md()
                                    .bg(c(ACCENT_GREEN))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(fs(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(0x1E1F22))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_edit_run_config(true, window, cx);
                                    }))
                                    .child(icon(IconName::Play, 12.0).text_color(c(0x1E1F22)))
                                    .child("保存并运行"),
                            ),
                    ),
            )
    }
}

fn render_run_form_row(label: &'static str, input: &Entity<InputState>) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(fs(11.5))
                .text_color(c(TEXT_SECONDARY))
                .child(label),
        )
        .child(
            div()
                .h(px(30.0))
                .w_full()
                .rounded_md()
                .bg(c(BG_INPUT))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .px_2()
                .flex()
                .items_center()
                .child(
                    Input::new(input)
                        .w_full()
                        .appearance(false)
                        .bordered(false),
                ),
        )
}
