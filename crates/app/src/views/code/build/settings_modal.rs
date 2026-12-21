//! IDEA-style Maven & Build Tools configuration dialog (`CodeOverlay::BuildSettings`).

use aio_code::NodePackageManager;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::{Input, InputState};

use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c,
    fs, icon,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::modal_shadow;

impl CodeWorkbenchView {
    pub(crate) fn render_build_settings_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "当前工作空间".to_owned());

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_h(px(620.0))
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
                            .child(icon(IconName::Settings, 15.0).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .text_size(fs(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("构建工具配置 · {ws_name}")),
                            ),
                    )
                    .child(
                        div()
                            .id("code-build-settings-close")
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
            // Scrollable form body
            .child(
                div()
                    .id("code-build-settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Section 1: Maven (IDEA Build Tools -> Maven)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .text_size(fs(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child("Maven 与 JDK"),
                            )
                            .child(render_field_row(
                                "Maven 可执行文件",
                                &self.build.maven_exec_input,
                            ))
                            .child(render_field_row(
                                "User settings file (settings.xml)",
                                &self.build.maven_settings_input,
                            ))
                            .child(render_field_row(
                                "Local repository (.m2/repository)",
                                &self.build.maven_repo_input,
                            ))
                            .child(render_field_row("JAVA_HOME (JDK)", &self.build.java_home_input))
                            .child(render_field_row(
                                "附加构建参数",
                                &self.build.maven_extra_input,
                            ))
                            .child(
                                div()
                                    .pt_1()
                                    .flex()
                                    .items_center()
                                    .gap_5()
                                    .child(self.render_settings_checkbox(
                                        "code-build-cfg-skip-tests",
                                        "默认跳过测试 (-DskipTests)",
                                        self.build.draft_skip_tests,
                                        cx.listener(|this, _, _, cx| {
                                            this.build.draft_skip_tests =
                                                !this.build.draft_skip_tests;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(self.render_settings_checkbox(
                                        "code-build-cfg-offline",
                                        "离线模式 (-o)",
                                        self.build.draft_offline,
                                        cx.listener(|this, _, _, cx| {
                                            this.build.draft_offline = !this.build.draft_offline;
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    // Section 2: Node / Go / Python / Cargo
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .text_size(fs(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_BLUE))
                                    .child("其他语言工具链（留空自动探测）"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_size(fs(11.5))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("Node 包管理器"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .children(NodePackageManager::ALL.into_iter().map(
                                                |pm| {
                                                    let active = self.build.draft_node_pm == pm;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "code-build-pm-{pm:?}"
                                                        )))
                                                        .h(px(26.0))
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
                                                        .flex()
                                                        .items_center()
                                                        .text_size(fs(11.5))
                                                        .text_color(if active {
                                                            c(ACCENT_BLUE)
                                                        } else {
                                                            c(TEXT_SECONDARY)
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.build.draft_node_pm = pm;
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(pm.label())
                                                },
                                            )),
                                    ),
                            )
                            .child(render_field_row("Go 命令路径", &self.build.go_exec_input))
                            .child(render_field_row(
                                "Python 解释器路径",
                                &self.build.python_exec_input,
                            ))
                            .child(render_field_row(
                                "Cargo 命令路径",
                                &self.build.cargo_exec_input,
                            )),
                    ),
            )
            // Footer buttons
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
                            .child("配置按工作空间独立保存；WSL 仓库将填写的路径直接传入 WSL 执行"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("code-build-settings-cancel")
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
                                    .id("code-build-settings-save")
                                    .h(px(30.0))
                                    .px_4()
                                    .rounded_md()
                                    .bg(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .text_size(fs(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(0xFFFFFF))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_build_settings_modal(window, cx);
                                    }))
                                    .child("保存配置"),
                            ),
                    ),
            )
    }

    fn render_settings_checkbox(
        &self,
        id: &'static str,
        label: &'static str,
        checked: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(on_click)
            .child(
                div()
                    .w(px(14.0))
                    .h(px(14.0))
                    .rounded(px(3.0))
                    .bg(if checked { c(ACCENT_BLUE) } else { c(BG_INPUT) })
                    .border_1()
                    .border_color(if checked {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_STRONG)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(checked, |d| {
                        d.child(icon(IconName::Check, 10.0).text_color(c(0xFFFFFF)))
                    }),
            )
            .child(
                div()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_PRIMARY))
                    .child(label),
            )
    }
}

fn render_field_row(label: &'static str, input: &Entity<InputState>) -> impl IntoElement {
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
