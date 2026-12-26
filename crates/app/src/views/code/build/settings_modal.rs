//! IDEA-style two-pane Build Tools configuration dialog (`CodeOverlay::BuildSettings`)
//! aligned with Vibrancy Obsidian / Light Mist form primitives and featuring an embedded
//! Local/WSL visual file & directory picker for custom toolchain paths.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::input::InputState;

use super::{
    BuildPathPicker, BuildPathPickerKind, BuildSettingsField, BuildSettingsTab, build_kind_color,
};
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER,
    BG_INPUT, BG_PANEL, BG_SIDEBAR, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, compact_button, icon, primary_button, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, icon_action_trigger, menu_panel,
    sidebar_selectable_row, status_badge, surface_card,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::{form_input, modal_shadow};

impl CodeWorkbenchView {
    pub(crate) fn render_build_settings_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ws_name = self
            .active_workspace()
            .map(|w| w.name.clone())
            .unwrap_or_else(|| "当前工作空间".to_owned());
        let env_badge = if self.build.toolchain_probing {
            "探测中...".to_owned()
        } else if let Some(ref probe) = self.build.toolchain_probe {
            probe.env_display_label()
        } else {
            "等待探测".to_owned()
        };

        // Order left navigation tabs with detected workspace tools first (like IDEA's project-scoped tree).
        let mut ordered_tabs: Vec<(BuildSettingsTab, bool)> = BuildSettingsTab::ALL
            .into_iter()
            .map(|tab| {
                let detected = self
                    .build
                    .projects
                    .iter()
                    .any(|p| p.kind == tab.build_kind());
                (tab, detected)
            })
            .collect();
        ordered_tabs.sort_by_key(|&(_, detected)| !detected);

        let active_tab = self.build.settings_tab;
        let active_detected = self
            .build
            .projects
            .iter()
            .any(|p| p.kind == active_tab.build_kind());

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
            .w(px(880.0))
            .h(px(640.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.build.open_settings_dropdown.is_some() {
                        this.build.open_settings_dropdown = None;
                        cx.notify();
                    }
                    window.blur(cx);
                }),
            )
            // Modal header
            .child(
                div()
                    .h(px(46.0))
                    .px_4()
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
                            .gap_2()
                            .min_w_0()
                            .child(icon(IconName::Settings, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("构建工具配置"),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(BORDER_STRONG))
                                    .child("/"),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(ws_name),
                            )
                            .child(status_badge(
                                env_badge,
                                if self.build.toolchain_probing {
                                    BadgeTone::Blue
                                } else {
                                    BadgeTone::Green
                                },
                            )),
                    )
                    .child(
                        icon_action_trigger("code-build-settings-close", false)
                            .tooltip(tip("关闭 (Esc)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            }))
                            .child(icon(IconName::X, 14.0)),
                    ),
            )
            // 2-pane body: Left Build Tools nav + Right config form
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .child(self.render_build_settings_nav(ordered_tabs, active_tab, cx))
                    .child(
                        div()
                            .id("code-build-settings-scroll")
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .bg(c(BG_CANVAS))
                            .overflow_y_scroll()
                            .child(self.render_build_settings_tool_cards(
                                active_tab,
                                active_detected,
                                linked_local_repo,
                                cx,
                            )),
                    ),
            )
            // Modal footer
            .child(
                div()
                    .h(px(52.0))
                    .px_5()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        compact_button("code-build-settings-cancel")
                            .h(px(32.0))
                            .px_4()
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            })),
                    )
                    .child(
                        primary_button("code-build-settings-save")
                            .h(px(32.0))
                            .px_4()
                            .label("保存配置")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_build_settings_modal(window, cx);
                            })),
                    ),
            )
    }

    fn render_build_settings_nav(
        &self,
        ordered_tabs: Vec<(BuildSettingsTab, bool)>,
        active_tab: BuildSettingsTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w(px(200.0))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_SIDEBAR))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .p_2p5()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_2p5()
                    .pt_1()
                    .pb_1()
                    .text_size(crate::theme::text_micro())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_MUTED))
                    .child("构建工具"),
            )
            .children(ordered_tabs.into_iter().map(|(tab, detected)| {
                let is_active = active_tab == tab;
                let kind_color = build_kind_color(tab.build_kind());
                sidebar_selectable_row(
                    SharedString::from(format!("code-build-tab-{tab:?}")),
                    is_active,
                )
                .w_full()
                .h(px(34.0))
                .pl_3()
                .pr_2p5()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.build.settings_tab = tab;
                    this.build.open_settings_dropdown = None;
                    this.build.path_picker = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .min_w_0()
                        .child(
                            div()
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(5.0))
                                .flex_shrink_0()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(if is_active {
                                    c(kind_color)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(crate::theme::text_micro())
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(c(kind_color))
                                .child(tab.build_kind().badge()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(crate::theme::text_ui())
                                .font_weight(if is_active {
                                    gpui::FontWeight::SEMIBOLD
                                } else {
                                    gpui::FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .child(tab.label()),
                        ),
                )
                .when(detected, |row| {
                    row.child(
                        div()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded_full()
                            .flex_shrink_0()
                            .bg(c(ACCENT_GREEN)),
                    )
                })
            }))
    }

    fn render_build_settings_tool_cards(
        &self,
        active_tab: BuildSettingsTab,
        active_detected: bool,
        linked_local_repo: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .px_6()
            .py_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .text_size(crate::theme::text_subtitle())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(active_tab.label()),
                    )
                    .when(active_detected, |row| {
                        row.child(status_badge("已检测", BadgeTone::Green))
                    }),
            )
            .when(active_tab == BuildSettingsTab::Maven, |form| {
                form.child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .gap_3p5()
                        .child(self.render_probed_dropdown_field(
                            "JDK (JAVA_HOME)",
                            BuildSettingsField::JavaHome,
                            None,
                            cx,
                        ))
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
                        )),
                )
                .child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .gap_3p5()
                        .child(self.render_plain_field_row(
                            "附加构建参数",
                            &self.build.maven_extra_input,
                            cx,
                        ))
                        .child(div().h_px().w_full().bg(c(BORDER_SUBTLE)))
                        .child(self.render_settings_switch_row(
                            "code-build-cfg-skip-tests",
                            "默认跳过测试 (-DskipTests)",
                            self.build.draft_skip_tests,
                            cx.listener(|this, _, _, cx| {
                                this.build.draft_skip_tests = !this.build.draft_skip_tests;
                                cx.notify();
                            }),
                        )),
                )
            })
            .when(active_tab == BuildSettingsTab::Node, |form| {
                form.child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .gap_3p5()
                        .child(self.render_probed_dropdown_field(
                            "Node 运行时",
                            BuildSettingsField::NodeRuntime,
                            None,
                            cx,
                        ))
                        .child(self.render_probed_dropdown_field(
                            "包管理器",
                            BuildSettingsField::NodePackageManager,
                            None,
                            cx,
                        )),
                )
            })
            .when(active_tab == BuildSettingsTab::Go, |form| {
                form.child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .gap_3p5()
                        .child(self.render_probed_dropdown_field(
                            "Go 可执行文件",
                            BuildSettingsField::GoExec,
                            None,
                            cx,
                        ))
                        .child(self.render_probed_dropdown_field(
                            "GOROOT",
                            BuildSettingsField::GoRoot,
                            None,
                            cx,
                        ))
                        .child(self.render_probed_dropdown_field(
                            "GOPATH",
                            BuildSettingsField::GoPath,
                            None,
                            cx,
                        )),
                )
                .child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .child(self.render_go_proxy_field(cx)),
                )
            })
            .when(active_tab == BuildSettingsTab::Python, |form| {
                form.child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .child(self.render_probed_dropdown_field(
                            "Python 解释器",
                            BuildSettingsField::PythonExec,
                            None,
                            cx,
                        )),
                )
            })
            .when(active_tab == BuildSettingsTab::Cargo, |form| {
                form.child(
                    surface_card()
                        .flex_shrink_0()
                        .p_4()
                        .child(self.render_probed_dropdown_field(
                            "Cargo 可执行文件",
                            BuildSettingsField::CargoExec,
                            None,
                            cx,
                        )),
                )
            })
    }

    /// Centered Level-2 visual path picker modal floating above `BuildSettings`.
    pub(crate) fn render_build_path_picker_modal(
        &self,
        picker: &BuildPathPicker,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let kind = picker.field.picker_kind();
        let filter_query = self
            .build
            .path_picker_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let filtered_entries: Vec<_> = picker
            .entries
            .iter()
            .filter(|e| filter_query.is_empty() || e.name.to_lowercase().contains(&filter_query))
            .cloned()
            .collect();

        let confirm_target = match kind {
            BuildPathPickerKind::Directory => picker
                .selected_path
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    (!picker.current_dir.trim().is_empty()).then(|| picker.current_dir.clone())
                }),
            BuildPathPickerKind::File => picker
                .selected_path
                .clone()
                .filter(|s| !s.trim().is_empty()),
        };
        let can_confirm = confirm_target.is_some();
        let confirm_label = match kind {
            BuildPathPickerKind::Directory => "选择此目录",
            BuildPathPickerKind::File => "选择此文件",
        };
        let is_xml_field = picker.field == BuildSettingsField::MavenSettings;

        div()
            .w(px(660.0))
            .h(px(520.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.blur(cx);
                cx.stop_propagation();
            })
            // Level-2 modal header
            .child(
                div()
                    .h(px(46.0))
                    .px_4()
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
                            .gap_2()
                            .min_w_0()
                            .child(
                                icon(IconName::FolderOpen, 15.0)
                                    .flex_shrink_0()
                                    .text_color(c(ACCENT_BLUE)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(picker.field.picker_title()),
                            )
                            .child(badge(picker.env.label(), BadgeTone::Neutral)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(crate::ui::path_picker_nav_capsule(
                                "code-build-picker",
                                cx.listener(|this, _, window, cx| {
                                    this.browse_build_path_picker_parent(window, cx);
                                }),
                                cx.listener(|this, _, window, cx| {
                                    this.browse_build_path_picker_home(window, cx);
                                }),
                                Some(crate::ui::PathPickerHiddenToggle {
                                    show_hidden: picker.show_hidden,
                                    hide_tip: "隐藏以 . 开头的目录与文件",
                                    show_tip: "显示隐藏目录与文件 (.sdkman / .m2 / .venv)",
                                    on_toggle: Box::new(cx.listener(|this, _, window, cx| {
                                        this.toggle_build_path_picker_hidden(window, cx);
                                    })),
                                }),
                            ))
                            .child(
                                icon_action_trigger("code-build-picker-close", false)
                                    .tooltip(tip("关闭 (Esc)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_build_path_picker(cx);
                                    }))
                                    .child(icon(IconName::X, 14.0)),
                            ),
                    ),
            )
            // Body: current path + filter bar
            .child(
                div()
                    .px_5()
                    .pt_4()
                    .pb_3()
                    .flex_shrink_0()
                    .bg(c(BG_CANVAS))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.0))
                            .px_3()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                icon(IconName::Folder, 13.5)
                                    .flex_shrink_0()
                                    .text_color(c(ACCENT_BLUE)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if picker.current_dir.is_empty() {
                                        "正在定位目录...".to_owned()
                                    } else {
                                        picker.current_dir.clone()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .w(px(210.0))
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .child(form_input(&self.build.path_picker_filter_input, false)),
                    ),
            )
            // Scrollable directory / file list card
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(c(BG_CANVAS))
                    .px_5()
                    .pb_4()
                    .flex()
                    .flex_col()
                    .child(
                        surface_card()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("code-build-path-picker-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .overflow_y_scroll()
                                    .child(
                                        div()
                                            .w_full()
                                            .p_1p5()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .when(picker.loading, |d| {
                                        d.child(
                                            div()
                                                .px_3()
                                                .py_6()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child("正在读取目录内容..."),
                                        )
                                    })
                                    .when_some(picker.error.clone(), |d, err| {
                                        d.child(
                                            div()
                                                .px_3()
                                                .py_4()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(ACCENT_RED))
                                                .child(err),
                                        )
                                    })
                                    .when(
                                        !picker.loading
                                            && picker.error.is_none()
                                            && filtered_entries.is_empty(),
                                        |d| {
                                            d.child(
                                                div()
                                                    .px_3()
                                                    .py_6()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(if filter_query.is_empty() {
                                                        "当前目录下没有可选项"
                                                    } else {
                                                        "没有匹配筛选条件的目录或文件"
                                                    }),
                                            )
                                        },
                                    )
                                    .children(filtered_entries.into_iter().enumerate().map(
                                        |(ix, entry)| {
                                            let is_selected = picker.selected_path.as_deref()
                                                == Some(entry.env_path.as_str());
                                            let is_xml = !entry.is_dir
                                                && entry
                                                    .name
                                                    .to_ascii_lowercase()
                                                    .ends_with(".xml");
                                            let entry_icon = if entry.is_dir {
                                                IconName::Folder
                                            } else if is_xml_field && is_xml {
                                                IconName::FileCode
                                            } else {
                                                IconName::Terminal
                                            };
                                            let icon_color = if entry.is_dir {
                                                ACCENT_BLUE
                                            } else if is_xml_field && is_xml {
                                                ACCENT_GREEN
                                            } else {
                                                TEXT_SECONDARY
                                            };
                                            let path_click = entry.env_path.clone();
                                            let path_enter = entry.env_path.clone();
                                            let is_dir = entry.is_dir;

                                            div()
                                                .id(("code-build-picker-entry", ix))
                                                .h(px(32.0))
                                                .w_full()
                                                .px_2p5()
                                                .rounded(px(RADIUS_MD))
                                                .cursor_pointer()
                                                .bg(if is_selected {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    gpui::transparent_black()
                                                })
                                                .hover(move |s| {
                                                    s.bg(if is_selected {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_HOVER)
                                                    })
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.select_build_path_entry(
                                                        path_click.clone(),
                                                        is_dir,
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2p5()
                                                        .child(
                                                            icon(entry_icon, 14.0)
                                                                .flex_shrink_0()
                                                                .text_color(c(icon_color)),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .font_family("JetBrains Mono")
                                                                .text_size(
                                                                    crate::theme::text_caption(),
                                                                )
                                                                .text_color(if is_selected {
                                                                    c(TEXT_PRIMARY)
                                                                } else {
                                                                    c(TEXT_SECONDARY)
                                                                })
                                                                .child(entry.name),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .flex_shrink_0()
                                                        .when(is_selected, |r| {
                                                            r.child(
                                                                icon(IconName::Check, 13.5)
                                                                    .text_color(c(ACCENT_BLUE)),
                                                            )
                                                        })
                                                        .when(
                                                            is_dir
                                                                && kind
                                                                    == BuildPathPickerKind::Directory,
                                                            |r| {
                                                                r.child(
                                                                    div()
                                                                        .id((
                                                                            "code-build-picker-enter",
                                                                            ix,
                                                                        ))
                                                                        .h(px(22.0))
                                                                        .px_1p5()
                                                                        .rounded(px(RADIUS_SM))
                                                                        .cursor_pointer()
                                                                        .hover(|s| s.bg(c(BG_CARD)))
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_0p5()
                                                                        .text_size(
                                                                            crate::theme::text_micro(),
                                                                        )
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            |_, _, cx| {
                                                                                cx.stop_propagation();
                                                                            },
                                                                        )
                                                                        .on_click(cx.listener(
                                                                            move |this,
                                                                                  _,
                                                                                  window,
                                                                                  cx| {
                                                                                this.browse_build_path_picker(
                                                                                    Some(
                                                                                        path_enter
                                                                                            .clone(),
                                                                                    ),
                                                                                    window,
                                                                                    cx,
                                                                                );
                                                                            },
                                                                        ))
                                                                        .child("进入")
                                                                        .child(icon(
                                                                            IconName::ChevronRight,
                                                                            11.0,
                                                                        )),
                                                                )
                                                            },
                                                        )
                                                        .when(
                                                            is_dir
                                                                && kind == BuildPathPickerKind::File,
                                                            |r| {
                                                                r.child(
                                                                    icon(
                                                                        IconName::ChevronRight,
                                                                        13.0,
                                                                    )
                                                                    .text_color(c(TEXT_MUTED)),
                                                                )
                                                            },
                                                        ),
                                                )
                                        },
                                    )),
                                    ),
                            ),
                    ),
            )
            // Picker bottom action bar
            .child(
                div()
                    .h(px(52.0))
                    .px_5()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child(confirm_target.unwrap_or_else(|| {
                                match kind {
                                    BuildPathPickerKind::Directory => "请点击选择目录".to_owned(),
                                    BuildPathPickerKind::File => "请先点击选择一个文件".to_owned(),
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                compact_button("code-build-picker-cancel")
                                    .h(px(32.0))
                                    .px_3p5()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_build_path_picker(cx);
                                    })),
                            )
                            .child(
                                primary_button("code-build-picker-confirm")
                                    .h(px(32.0))
                                    .px_4()
                                    .disabled(!can_confirm)
                                    .label(confirm_label)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_build_path_picker(window, cx);
                                    })),
                            ),
                    ),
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
        let probing = self.build.toolchain_probing;

        let auto_summary = if let Some(ref hint) = auto_override_hint {
            format!("来自 settings.xml · {hint}")
        } else if field == BuildSettingsField::NodePackageManager {
            if let Some(first) = candidates.first() {
                format!("按 lockfile 识别（当前默认 {}）", first.label)
            } else if probing {
                "正在探测...".to_owned()
            } else {
                "按 lockfile 自动识别".to_owned()
            }
        } else if let Some(first) = candidates.first() {
            format!("{} ({})", first.label, first.value)
        } else if probing {
            "正在探测...".to_owned()
        } else {
            "未探测到本机安装项".to_owned()
        };

        let matched = (!current_value.is_empty())
            .then(|| {
                candidates.iter().find(|c| {
                    c.value == current_value
                        || (field == BuildSettingsField::NodePackageManager
                            && c.label.eq_ignore_ascii_case(&current_value))
                })
            })
            .flatten();

        let is_node_field = matches!(
            field,
            BuildSettingsField::NodeRuntime | BuildSettingsField::NodePackageManager
        );

        let (badge_opt, display_primary, display_secondary, display_trailing) =
            if current_value.is_empty() {
                let trailing = if is_node_field && field == BuildSettingsField::NodeRuntime {
                    candidates.first().and_then(|c| c.detail.clone())
                } else {
                    None
                };
                (
                    Some(("自动", BadgeTone::Blue)),
                    auto_summary.clone(),
                    None::<String>,
                    trailing,
                )
            } else if let Some(cand) = matched {
                let trailing = is_node_field.then(|| cand.detail.clone()).flatten();
                (None, cand.label.clone(), Some(cand.value.clone()), trailing)
            } else {
                (
                    Some(("自定义", BadgeTone::Amber)),
                    current_value.clone(),
                    None,
                    None,
                )
            };

        let browse_label = match field.picker_kind() {
            BuildPathPickerKind::Directory => "浏览选择目录...",
            BuildPathPickerKind::File => "浏览选择文件...",
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_SECONDARY))
                    .child(label),
            )
            // Recessed new-style select control + 1-click visual folder/file picker trigger
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id(SharedString::from(format!("code-build-select-{field:?}")))
                            .h(px(36.0))
                            .flex_1()
                            .min_w_0()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(if is_open {
                                c(ACCENT_BLUE)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .shadow(control_inset_shadow())
                            .px_3()
                            .cursor_pointer()
                            .hover(move |s| {
                                s.border_color(if is_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_STRONG)
                                })
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                                window.blur(cx);
                                cx.stop_propagation();
                            })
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
                                    .gap_2()
                                    .when_some(badge_opt, |d, (text, tone)| {
                                        d.child(badge(text, tone))
                                    })
                                    .child(
                                        div()
                                            .when(display_secondary.is_none(), |d| {
                                                d.flex_1().min_w_0().truncate()
                                            })
                                            .when(display_secondary.is_some(), |d| {
                                                d.flex_shrink_0()
                                            })
                                            .text_size(crate::theme::text_ui())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(display_primary),
                                    )
                                    .when_some(display_secondary, |d, sec| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .font_family("JetBrains Mono")
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child(sec),
                                        )
                                    }),
                            )
                            .when_some(display_trailing, |row, ver| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child(ver),
                                )
                            })
                            .child(
                                icon(
                                    if is_open {
                                        IconName::ChevronUp
                                    } else {
                                        IconName::ChevronDown
                                    },
                                    13.0,
                                )
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                            ),
                    )
                    .child(
                        compact_button(SharedString::from(format!("code-build-browse-{field:?}")))
                            .w(px(36.0))
                            .h(px(36.0))
                            .px_0()
                            .tooltip(browse_label)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_build_path_picker(field, window, cx);
                            }))
                            .child(icon(IconName::FolderOpen, 14.5).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            // Floating-style dropdown menu (`ui::menu_panel`) with independent scroll
            .when(is_open, |d| {
                let is_auto_selected = current_value.is_empty();
                d.child(
                    menu_panel()
                        .w_full()
                        .mt_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                        div()
                            .id(SharedString::from(format!("code-build-menu-{field:?}")))
                            .w_full()
                            .max_h(px(220.0))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    // Option 0: Auto-detect
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-build-opt-auto-{field:?}"
                                    )))
                                    .w_full()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(RADIUS_MD))
                                    .cursor_pointer()
                                    .bg(if is_auto_selected {
                                        c(BG_ACTIVE)
                                    } else {
                                        gpui::transparent_black()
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
                                                    .text_size(crate::theme::text_ui())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("自动探测（推荐）"),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(auto_summary),
                                            ),
                                    )
                                    .when(is_auto_selected, |row| {
                                        row.child(
                                            icon(IconName::Check, 13.5).text_color(c(ACCENT_BLUE)),
                                        )
                                    }),
                            )
                            // Probed candidates
                            .children(candidates.into_iter().enumerate().map(|(ix, cand)| {
                                let selected =
                                    !current_value.is_empty() && cand.value == current_value;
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
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(RADIUS_MD))
                                    .cursor_pointer()
                                    .bg(if selected {
                                        c(BG_ACTIVE)
                                    } else {
                                        gpui::transparent_black()
                                    })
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
                                                            .text_size(crate::theme::text_ui())
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(cand.label),
                                                    )
                                                    .when_some(badge_text, |r, b| {
                                                        r.child(badge(b, BadgeTone::Neutral))
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(cand.value),
                                            ),
                                    )
                                    .when(selected, |row| {
                                        row.child(
                                            icon(IconName::Check, 13.5).text_color(c(ACCENT_BLUE)),
                                        )
                                    })
                            }))
                            // Visual Local/WSL path picker entry
                            .child(div().h_px().w_full().my_1().bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-build-opt-custom-{field:?}"
                                    )))
                                    .w_full()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(RADIUS_MD))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(crate::theme::text_ui())
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_build_path_picker(field, window, cx);
                                    }))
                                    .child(
                                        icon(IconName::FolderOpen, 14.0)
                                            .text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(browse_label),
                            ),
                            ),
                    ),
                )
            })
    }

    fn render_settings_switch_row(
        &self,
        id: &'static str,
        title: &'static str,
        checked: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .w_full()
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .on_click(on_click)
            .child(
                div()
                    .text_size(crate::theme::text_ui())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(title),
            )
            // Modern tactile pill toggle switch
            .child(crate::ui::pill_toggle(checked))
    }
    fn render_go_proxy_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.build.go_proxy_input.read(cx).value().trim().to_owned();
        let detected_env = self
            .build
            .toolchain_probe
            .as_ref()
            .and_then(|p| p.go_proxies.first())
            .map(|c| c.value.clone());

        let mut presets: Vec<(&'static str, String)> = vec![
            ("跟随环境", String::new()),
            ("goproxy.cn", "https://goproxy.cn,direct".to_owned()),
            ("阿里云", "https://mirrors.aliyun.com/goproxy/,direct".to_owned()),
            ("官方默认", "https://proxy.golang.org,direct".to_owned()),
        ];
        if let Some(env_proxy) = detected_env
            && !presets.iter().any(|(_, v)| v == &env_proxy)
        {
            presets.insert(1, ("当前 go env", env_proxy));
        }

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.render_plain_field_row("GOPROXY", &self.build.go_proxy_input, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1p5()
                    .children(presets.into_iter().enumerate().map(|(ix, (name, value))| {
                        let active = current == value;
                        let val_click = value.clone();
                        div()
                            .id(("code-build-goproxy-preset", ix))
                            .h(px(24.0))
                            .px_2p5()
                            .rounded_full()
                            .cursor_pointer()
                            .bg(if active {
                                c(ACCENT_BLUE).opacity(0.14)
                            } else {
                                c(BG_INPUT)
                            })
                            .border_1()
                            .border_color(if active {
                                c(ACCENT_BLUE).opacity(0.35)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .hover(move |s| {
                                s.border_color(if active {
                                    c(ACCENT_BLUE).opacity(0.5)
                                } else {
                                    c(BORDER_STRONG)
                                })
                            })
                            .flex()
                            .items_center()
                            .text_size(crate::theme::text_micro())
                            .font_weight(if active {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if active {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let v = val_click.clone();
                                this.build
                                    .go_proxy_input
                                    .update(cx, |st, cx| st.set_value(v, window, cx));
                                cx.notify();
                            }))
                            .child(name)
                    })),
            )
    }

    fn render_plain_field_row(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_SECONDARY))
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.build.open_settings_dropdown.is_some() {
                                this.build.open_settings_dropdown = None;
                                cx.notify();
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(form_input(input, false)),
            )
    }
}
