//! IDEA-style Maven & Build Tools configuration dialog (`CodeOverlay::BuildSettings`)
//! with auto-probed Local/WSL toolchain dropdown selectors and custom-path fallback.

use aio_code::NodePackageManager;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::{Input, InputState};

use super::BuildSettingsField;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, BG_ACTIVE, BG_CARD,
    BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, ModalSize,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::modal_shadow;

impl CodeWorkbenchView {
    pub(crate) fn render_build_settings_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "当前工作空间".to_owned());
        let env_badge = if self.build.toolchain_probing {
            "正在探测本机工具链...".to_owned()
        } else if let Some(ref probe) = self.build.toolchain_probe {
            format!("已探测 · {}", probe.env_display_label())
        } else {
            "等待探测".to_owned()
        };

        // If user selected a specific settings.xml whose probe detail contains `:: <localRepo>`,
        // surface that repository path as the automatic default for Local Repository.
        let selected_settings = self
            .build
            .maven_settings_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let linked_local_repo = self
            .build
            .probed_candidates(BuildSettingsField::MavenSettings)
            .iter()
            .find(|c| {
                if selected_settings.is_empty() {
                    true
                } else {
                    c.value == selected_settings
                }
            })
            .and_then(|c| c.detail.as_deref())
            .and_then(|d| d.split_once(" :: ").map(|(_, repo)| repo.trim().to_owned()))
            .filter(|r| !r.is_empty());

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_h(px(640.0))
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
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(icon(IconName::Settings, 15.0).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("构建工具配置 · {ws_name}")),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_full()
                                    .bg(if self.build.toolchain_probing {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(ACCENT_GREEN_BG)
                                    })
                                    .text_size(crate::theme::text_micro())
                                    .text_color(if self.build.toolchain_probing {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(ACCENT_GREEN)
                                    })
                                    .child(env_badge),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("code-build-probe-refresh")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                    .tooltip(tip("重新扫描当前环境中的 Maven / JDK / Go / Python / Cargo"))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_toolchain_probe(cx);
                                    }))
                                    .child(icon(IconName::RefreshCw, 11.5).text_color(
                                        if self.build.toolchain_probing {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        },
                                    ))
                                    .child("重新探测"),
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
                    // Section 1: Maven & JDK
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child("Maven 与 JDK"),
                            )
                            .child(self.render_probed_dropdown_field(
                                "Maven 可执行文件",
                                BuildSettingsField::MavenExec,
                                None,
                                cx,
                            ))
                            .child(self.render_probed_dropdown_field(
                                "User settings file (settings.xml)",
                                BuildSettingsField::MavenSettings,
                                None,
                                cx,
                            ))
                            .child(self.render_probed_dropdown_field(
                                "Local repository (.m2/repository)",
                                BuildSettingsField::MavenLocalRepo,
                                linked_local_repo,
                                cx,
                            ))
                            .child(self.render_probed_dropdown_field(
                                "JAVA_HOME (JDK)",
                                BuildSettingsField::JavaHome,
                                None,
                                cx,
                            ))
                            .child(render_plain_field_row(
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
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(ACCENT_BLUE))
                                    .child("其他语言工具链"),
                            )
                            .child(self.render_node_pm_selector(cx))
                            .child(self.render_probed_dropdown_field(
                                "Go 工具链",
                                BuildSettingsField::GoExec,
                                None,
                                cx,
                            ))
                            .child(self.render_probed_dropdown_field(
                                "Python 解释器",
                                BuildSettingsField::PythonExec,
                                None,
                                cx,
                            ))
                            .child(self.render_probed_dropdown_field(
                                "Cargo 工具链",
                                BuildSettingsField::CargoExec,
                                None,
                                cx,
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
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("配置按工作空间独立保存；下拉直接展示当前环境已探测到的工具链与配置"),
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
                                    .text_size(crate::theme::text_caption())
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
                                    .text_size(crate::theme::text_caption())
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

    fn render_node_pm_selector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let probed_pms = self
            .build
            .toolchain_probe
            .as_ref()
            .map(|p| p.node_managers.clone())
            .unwrap_or_default();

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_SECONDARY))
                    .child("Node 包管理器"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1p5()
                    .children(NodePackageManager::ALL.into_iter().map(|pm| {
                        let active = self.build.draft_node_pm == pm;
                        let detected = probed_pms
                            .iter()
                            .find(|c| c.value.eq_ignore_ascii_case(pm.label()));
                        let label = match detected {
                            Some(c) if pm != NodePackageManager::Auto => c.label.clone(),
                            _ => pm.label().to_owned(),
                        };
                        let installed = pm == NodePackageManager::Auto || detected.is_some();
                        div()
                            .id(SharedString::from(format!("code-build-pm-{pm:?}")))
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
                            .gap_1()
                            .text_size(crate::theme::text_caption())
                            .text_color(if active {
                                c(ACCENT_BLUE)
                            } else if installed {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.build.draft_node_pm = pm;
                                cx.notify();
                            }))
                            .child(label)
                    })),
            )
    }

    fn render_probed_dropdown_field(
        &self,
        label: &'static str,
        field: BuildSettingsField,
        auto_override_hint: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let input = self.build.settings_input(field);
        let current_value = input.read(cx).value().trim().to_owned();
        let candidates = self.build.probed_candidates(field).to_vec();
        let is_open = self.build.open_settings_dropdown == Some(field);
        let is_custom = self.build.custom_input_fields.contains(&field);
        let probing = self.build.toolchain_probing;

        let auto_summary = if let Some(ref hint) = auto_override_hint {
            format!("来自 settings.xml · {hint}")
        } else if let Some(first) = candidates.first() {
            format!("{} ({})", first.label, first.value)
        } else if probing {
            "正在探测...".to_owned()
        } else {
            "未探测到本机安装项".to_owned()
        };

        let matched = (!current_value.is_empty())
            .then(|| candidates.iter().find(|c| c.value == current_value))
            .flatten();

        let (display_primary, display_secondary, is_auto_badge) = if current_value.is_empty() {
            ("自动探测".to_owned(), Some(auto_summary.clone()), true)
        } else if let Some(cand) = matched {
            (cand.label.clone(), Some(cand.value.clone()), false)
        } else {
            (current_value.clone(), Some("自定义路径".to_owned()), false)
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .child(label),
                    )
                    .when(!candidates.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(format!("已探测 {} 项", candidates.len())),
                        )
                    }),
            )
            // Select trigger box (full width)
            .child(
                div()
                    .id(SharedString::from(format!("code-build-select-{field:?}")))
                    .h(px(32.0))
                    .w_full()
                    .rounded_md()
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(if is_open {
                        c(ACCENT_BLUE)
                    } else {
                        c(BORDER_STRONG)
                    })
                    .px_2p5()
                    .cursor_pointer()
                    .hover(|s| s.border_color(c(ACCENT_BLUE)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.build.open_settings_dropdown =
                            if this.build.open_settings_dropdown == Some(field) {
                                None
                            } else {
                                Some(field)
                            };
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(is_auto_badge, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .bg(c(ACCENT_BLUE_BG))
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(ACCENT_BLUE))
                                        .child("自动"),
                                )
                            })
                            .when(!is_auto_badge, |d| {
                                d.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(display_primary),
                                )
                            })
                            .when_some(display_secondary, |d, sec| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(if is_auto_badge {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_MUTED)
                                        })
                                        .child(sec),
                                )
                            }),
                    )
                    .child(
                        icon(
                            if is_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            12.5,
                        )
                        .text_color(c(TEXT_MUTED)),
                    ),
            )
            // Same-width inline dropdown menu
            .when(is_open, |d| {
                let is_auto_selected = current_value.is_empty();
                d.child(
                    div()
                        .w_full()
                        .rounded_md()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_STRONG))
                        .p_1()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        // Option 0: Auto-detect
                        .child(
                            div()
                                .id(SharedString::from(format!("code-build-opt-auto-{field:?}")))
                                .w_full()
                                .px_2()
                                .py_1p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if is_auto_selected {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_CARD)
                                })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_build_settings_value(
                                        field,
                                        String::new(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child("自动探测（推荐）"),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(auto_summary),
                                        ),
                                )
                                .when(is_auto_selected, |row| {
                                    row.child(icon(IconName::Check, 13.0).text_color(c(ACCENT_BLUE)))
                                }),
                        )
                        // Probed candidates
                        .children(candidates.into_iter().enumerate().map(|(ix, cand)| {
                            let selected = !current_value.is_empty() && cand.value == current_value;
                            let val_click = cand.value.clone();
                            let badge_text = cand
                                .detail
                                .as_deref()
                                .map(|d| d.split(" :: ").next().unwrap_or(d).to_owned());
                            div()
                                .id(SharedString::from(format!(
                                    "code-build-opt-{field:?}-{ix}"
                                )))
                                .w_full()
                                .px_2()
                                .py_1p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if selected { c(BG_ACTIVE) } else { c(BG_CARD) })
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.select_build_settings_value(
                                        field,
                                        val_click.clone(),
                                        window,
                                        cx,
                                    );
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(crate::theme::text_caption())
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(cand.label),
                                                )
                                                .when_some(badge_text, |r, b| {
                                                    r.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px_1()
                                                            .rounded_sm()
                                                            .bg(c(BG_CHROME))
                                                            .text_size(crate::theme::text_micro())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(b),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(cand.value),
                                        ),
                                )
                                .when(selected, |row| {
                                    row.child(icon(IconName::Check, 13.0).text_color(c(ACCENT_BLUE)))
                                })
                        }))
                        // Custom path fallback
                        .child(div().h(px(1.0)).w_full().my_0p5().bg(c(BORDER_SUBTLE)))
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "code-build-opt-custom-{field:?}"
                                )))
                                .w_full()
                                .px_2()
                                .py_1p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.enable_custom_build_settings_field(field, window, cx);
                                }))
                                .child(icon(IconName::Pencil, 11.5).text_color(c(ACCENT_BLUE)))
                                .child("手动输入自定义路径..."),
                        ),
                )
            })
            // Inline custom input (only shown when user explicitly chose custom input)
            .when(is_custom, |d| {
                d.child(
                    div()
                        .h(px(30.0))
                        .w_full()
                        .rounded_md()
                        .bg(c(BG_INPUT))
                        .border_1()
                        .border_color(c(ACCENT_BLUE))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            Input::new(input)
                                .w_full()
                                .appearance(false)
                                .bordered(false),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "code-build-custom-done-{field:?}"
                                )))
                                .flex_shrink_0()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(c(BG_CARD))
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.build.custom_input_fields.remove(&field);
                                    cx.notify();
                                }))
                                .child("完成"),
                        ),
                )
            })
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
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_PRIMARY))
                    .child(label),
            )
    }
}

fn render_plain_field_row(label: &'static str, input: &Entity<InputState>) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(crate::theme::text_caption())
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
