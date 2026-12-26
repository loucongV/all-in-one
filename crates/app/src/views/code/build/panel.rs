//! IDEA-style right-side `Maven / 构建` tool window (`M` / Build tree: Lifecycle, Profiles, Modules, Scripts).

use aio_code::{BuildKind, BuildProject, BuildTaskItem, default_maven_lifecycles};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;

use super::build_kind_color;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, RADIUS_SM, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY,
    TEXT_SECONDARY, TREE_ROW_HOVER_BG, c, icon, tip,
};
use crate::views::code::{CodeOverlay, CodeWorkbenchView};
use crate::views::modals::modal_shadow;

impl CodeWorkbenchView {
    pub(crate) fn render_build_tool_window(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let skip_tests = self.build.active_config.maven_skip_tests;
        let has_maven = self.build.has_maven();
        let running = self.build.is_running();
        let has_last_spec = self.build.last_spec.is_some();
        let run_goal_open = matches!(self.overlay, Some(CodeOverlay::RunMavenGoal));
        let has_custom_settings = !self.build.active_config.maven_settings_xml.is_empty()
            || !self.build.active_config.java_home.is_empty()
            || !self.build.active_config.maven_local_repo.is_empty();

        div()
            .w(px(self.build.panel_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Right tool window header aligned pixel-for-pixel to 40px SUBBAR_HEIGHT
            .child(
                div()
                    .h(px(crate::theme::SUBBAR_HEIGHT))
                    .px_3()
                    .flex_shrink_0()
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
                            .child(
                                div()
                                    .italic()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child("m"),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if has_maven { "Maven" } else { "构建工具" }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                crate::ui::icon_action_trigger(
                                    "code-build-output-toggle",
                                    self.build.output_open,
                                )
                                .tooltip(tip("切换底部构建输出面板"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_build_output_panel(cx);
                                }))
                                .child(icon(IconName::SquareTerminal, 13.5).text_color(
                                    if self.build.output_open {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    },
                                )),
                            )
                            .child(
                                crate::ui::icon_action_trigger("code-build-close-panel", false)
                                    .tooltip(tip("收起构建面板 (Alt+8)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.build.panel_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Minus, 14.0)),
                            ),
                    ),
            )
            // IDEA Maven icon action toolbar (Reload | Generate Sources | Download Deps |
            // Run/Stop | Execute Goal | Skip Tests | Expand | Collapse | Settings)
            .child(
                div()
                    .h(px(30.0))
                    .px_1p5()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(render_maven_toolbar_btn(
                        "code-build-refresh",
                        IconName::RefreshCw,
                        if self.build.loading {
                            ACCENT_BLUE
                        } else {
                            TEXT_SECONDARY
                        },
                        false,
                        "重新加载所有 Maven / 构建项目",
                        cx.listener(|this, _, _, cx| {
                            this.refresh_build_projects(cx);
                        }),
                    ))
                    .when(has_maven, |bar| {
                        bar.child(render_maven_toolbar_btn(
                            "code-mvn-gen-sources",
                            IconName::FolderSync,
                            ACCENT_BLUE,
                            false,
                            "生成源码 (mvn generate-sources)",
                            cx.listener(|this, _, _, cx| {
                                this.run_maven_quick_goal("generate-sources", cx);
                            }),
                        ))
                        .child(render_maven_toolbar_btn(
                            "code-mvn-download-deps",
                            IconName::Download,
                            TEXT_SECONDARY,
                            false,
                            "解析并下载依赖 (mvn dependency:resolve)",
                            cx.listener(|this, _, _, cx| {
                                this.run_maven_quick_goal("dependency:resolve", cx);
                            }),
                        ))
                    })
                    .child(render_toolbar_sep())
                    .child(if running {
                        render_maven_toolbar_btn(
                            "code-mvn-stop-run",
                            IconName::Square,
                            ACCENT_RED,
                            true,
                            "停止当前构建",
                            cx.listener(|this, _, _, cx| {
                                this.stop_running_build(cx);
                            }),
                        )
                    } else {
                        render_maven_toolbar_btn(
                            "code-mvn-rerun",
                            IconName::Play,
                            if has_last_spec {
                                ACCENT_GREEN
                            } else {
                                TEXT_MUTED
                            },
                            false,
                            if has_last_spec {
                                "重新运行上次构建目标"
                            } else {
                                "点击下方任务开始构建"
                            },
                            cx.listener(|this, _, _, cx| {
                                this.rerun_last_build(cx);
                            }),
                        )
                    })
                    .when(has_maven, |bar| {
                        bar.child(render_maven_toolbar_btn(
                            "code-mvn-exec-goal",
                            IconName::Terminal,
                            if run_goal_open {
                                ACCENT_BLUE
                            } else {
                                TEXT_SECONDARY
                            },
                            run_goal_open,
                            "执行 Maven 目标 (Run Anything)",
                            cx.listener(|this, _, window, cx| {
                                this.open_run_maven_goal_modal(window, cx);
                            }),
                        ))
                        .child(render_maven_toolbar_btn(
                            "code-maven-skip-tests",
                            IconName::Ban,
                            if skip_tests {
                                ACCENT_AMBER
                            } else {
                                TEXT_SECONDARY
                            },
                            skip_tests,
                            "切换跳过测试模式 (Maven -DskipTests)",
                            cx.listener(|this, _, _, cx| {
                                this.toggle_maven_skip_tests(cx);
                            }),
                        ))
                    })
                    .child(render_toolbar_sep())
                    .child(render_maven_toolbar_btn(
                        "code-build-expand-all",
                        IconName::ChevronsUpDown,
                        TEXT_SECONDARY,
                        false,
                        "全部展开",
                        cx.listener(|this, _, _, cx| {
                            this.expand_all_build_tree(cx);
                        }),
                    ))
                    .child(render_maven_toolbar_btn(
                        "code-build-collapse-all",
                        IconName::ChevronsDownUp,
                        TEXT_SECONDARY,
                        false,
                        "全部折叠",
                        cx.listener(|this, _, _, cx| {
                            this.collapse_all_build_tree(cx);
                        }),
                    ))
                    .child(render_toolbar_sep())
                    .child(render_maven_toolbar_btn(
                        "code-build-settings-btn",
                        IconName::Settings,
                        if has_custom_settings {
                            ACCENT_BLUE
                        } else {
                            TEXT_SECONDARY
                        },
                        has_custom_settings,
                        "Maven 与 JDK 构建工具配置",
                        cx.listener(|this, _, window, cx| {
                            this.open_build_settings_modal(window, cx);
                        }),
                    )),
            )
            // Project / Lifecycle / Profiles / Modules tree
            .child(
                div()
                    .id("code-build-tree-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .py_1()
                    .when(self.active_workspace().is_none(), |d| {
                        d.child(render_build_empty("请先打开一个工作区"))
                    })
                    .when(
                        self.active_workspace().is_some()
                            && self.build.projects.is_empty()
                            && !self.build.loading,
                        |d| {
                            d.child(render_build_empty(
                                "未检测到 pom.xml / package.json / go.mod / Cargo.toml",
                            ))
                        },
                    )
                    .when(self.build.loading && self.build.projects.is_empty(), |d| {
                        d.child(render_build_empty("正在扫描构建项目..."))
                    })
                    .children(
                        self.build
                            .projects
                            .iter()
                            .enumerate()
                            .map(|(pidx, proj)| self.render_build_project_node(pidx, proj, cx)),
                    ),
            )
    }

    fn render_build_project_node(
        &self,
        pidx: usize,
        proj: &BuildProject,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let collapsed = !self.build.expanded_projects.contains(&proj.id);
        let toggle_id = proj.id.clone();
        let kind_color = build_kind_color(proj.kind);
        let quick_proj = proj.clone();
        let quick_task = if proj.kind == BuildKind::Maven {
            proj.tasks
                .iter()
                .find(|t| t.label == "compile")
                .or_else(|| proj.tasks.first())
                .cloned()
        } else {
            proj.tasks
                .iter()
                .find(|t| t.label == "build" || t.label == "check")
                .or_else(|| proj.tasks.first())
                .cloned()
        };

        let lifecycle_key = format!("life:{}", proj.id);
        let lifecycle_collapsed = self.build.collapsed_sections.contains(&lifecycle_key);
        let profiles_key = format!("prof:{}", proj.id);
        let profiles_collapsed = self.build.collapsed_sections.contains(&profiles_key);
        let modules_key = format!("mods:{}", proj.id);
        let modules_collapsed = self.build.collapsed_sections.contains(&modules_key);

        div()
            .w_full()
            .flex()
            .flex_col()
            // Project root header row
            .child(
                div()
                    .id(SharedString::from(format!("code-build-proj-{pidx}")))
                    .group("build-proj-row")
                    .h(px(28.0))
                    .px_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.build.expanded_projects.remove(&toggle_id) {
                            this.build.expanded_projects.insert(toggle_id.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        icon(
                            if collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            },
                            11.5,
                        )
                        .text_color(c(TEXT_MUTED)),
                    )
                    .child(
                        div()
                            .px_1()
                            .py(px(0.5))
                            .rounded_sm()
                            .flex_shrink_0()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(kind_color))
                            .text_size(crate::theme::text_micro())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(kind_color))
                            .child(proj.kind.badge()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_caption())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(proj.name.clone()),
                    )
                    .when_some(quick_task, |d, qtask| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("code-build-quick-{pidx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded_sm()
                                .invisible()
                                .group_hover("build-proj-row", |s| s.visible())
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip("快速编译当前项目"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.run_build_task(
                                        quick_proj.clone(),
                                        None,
                                        qtask.clone(),
                                        cx,
                                    );
                                }))
                                .child(icon(IconName::Play, 11.0).text_color(c(ACCENT_GREEN))),
                        )
                    }),
            )
            // Expanded project contents
            .when(!collapsed, |d| {
                if proj.kind == BuildKind::Maven {
                    let lk = lifecycle_key.clone();
                    let pk = profiles_key.clone();
                    let mk = modules_key.clone();
                    d
                        // 1. Lifecycle section
                        .child(self.render_build_section_header(
                            SharedString::from(format!("code-build-life-hdr-{pidx}")),
                            "Lifecycle",
                            lifecycle_collapsed,
                            cx.listener(move |this, _, _, cx| {
                                if !this.build.collapsed_sections.remove(&lk) {
                                    this.build.collapsed_sections.insert(lk.clone());
                                }
                                cx.notify();
                            }),
                        ))
                        .when(!lifecycle_collapsed, |s| {
                            s.children(proj.tasks.iter().enumerate().map(|(tix, task)| {
                                self.render_build_task_row(
                                    SharedString::from(format!("code-mvn-life-{pidx}-{tix}")),
                                    proj.clone(),
                                    None,
                                    task.clone(),
                                    30.0,
                                    cx,
                                )
                            }))
                        })
                        // 2. Profiles section (if pom.xml defines any profiles)
                        .when(!proj.profiles.is_empty(), |s| {
                            s.child(self.render_build_section_header(
                                SharedString::from(format!("code-build-prof-hdr-{pidx}")),
                                "Profiles",
                                profiles_collapsed,
                                cx.listener(move |this, _, _, cx| {
                                    if !this.build.collapsed_sections.remove(&pk) {
                                        this.build.collapsed_sections.insert(pk.clone());
                                    }
                                    cx.notify();
                                }),
                            ))
                            .when(!profiles_collapsed, |list| {
                                list.children(proj.profiles.iter().enumerate().map(|(ix, prof)| {
                                    let active = self
                                        .build
                                        .active_config
                                        .maven_active_profiles
                                        .iter()
                                        .any(|p| p == prof);
                                    let p_toggle = prof.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-mvn-prof-{pidx}-{ix}"
                                        )))
                                        .h(px(24.0))
                                        .pl(px(30.0))
                                        .pr_2()
                                        .cursor_pointer()
                                        .hover(|h| h.bg(c(TREE_ROW_HOVER_BG)))
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.toggle_maven_profile(p_toggle.clone(), cx);
                                        }))
                                        .child(
                                            div()
                                                .w(px(13.0))
                                                .h(px(13.0))
                                                .rounded(px(3.0))
                                                .bg(if active {
                                                    c(ACCENT_BLUE)
                                                } else {
                                                    c(BG_INPUT)
                                                })
                                                .border_1()
                                                .border_color(if active {
                                                    c(ACCENT_BLUE)
                                                } else {
                                                    c(BORDER_STRONG)
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(active, |chk| {
                                                    chk.child(
                                                        icon(IconName::Check, 9.5)
                                                            .text_color(c(TEXT_ON_PRIMARY)),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(if active {
                                                    c(TEXT_PRIMARY)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                })
                                                .child(prof.clone()),
                                        )
                                }))
                            })
                        })
                        // 3. Multi-module subprojects
                        .when(!proj.modules.is_empty(), |s| {
                            let mod_lifecycles = default_maven_lifecycles();
                            s.child(self.render_build_section_header(
                                SharedString::from(format!("code-build-mods-hdr-{pidx}")),
                                "Modules",
                                modules_collapsed,
                                cx.listener(move |this, _, _, cx| {
                                    if !this.build.collapsed_sections.remove(&mk) {
                                        this.build.collapsed_sections.insert(mk.clone());
                                    }
                                    cx.notify();
                                }),
                            ))
                            .when(!modules_collapsed, |list| {
                                list.children(proj.modules.iter().enumerate().map(|(mix, m)| {
                                    let mkey = format!("mod:{}:{}", proj.id, m.rel_path);
                                    // Submodules default collapsed so large multi-module trees stay tidy.
                                    let m_expanded = self.build.collapsed_sections.contains(&mkey);
                                    let toggle_mkey = mkey.clone();
                                    let m_rel = m.rel_path.clone();
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-mvn-mod-{pidx}-{mix}"
                                                )))
                                                .h(px(24.0))
                                                .pl(px(28.0))
                                                .pr_2()
                                                .cursor_pointer()
                                                .hover(|h| h.bg(c(TREE_ROW_HOVER_BG)))
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if !this
                                                        .build
                                                        .collapsed_sections
                                                        .remove(&toggle_mkey)
                                                    {
                                                        this.build
                                                            .collapsed_sections
                                                            .insert(toggle_mkey.clone());
                                                    }
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(
                                                        if m_expanded {
                                                            IconName::ChevronDown
                                                        } else {
                                                            IconName::ChevronRight
                                                        },
                                                        10.5,
                                                    )
                                                    .text_color(c(TEXT_MUTED)),
                                                )
                                                .child(
                                                    icon(IconName::Folder, 11.5)
                                                        .text_color(c(ACCENT_AMBER)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(m.name.clone()),
                                                ),
                                        )
                                        .when(m_expanded, |tasks_box| {
                                            tasks_box.children(
                                                mod_lifecycles.iter().enumerate().map(
                                                    |(tix, task)| {
                                                        self.render_build_task_row(
                                                            SharedString::from(format!(
                                                                "code-mvn-mt-{pidx}-{mix}-{tix}"
                                                            )),
                                                            proj.clone(),
                                                            Some(m_rel.clone()),
                                                            task.clone(),
                                                            44.0,
                                                            cx,
                                                        )
                                                    },
                                                ),
                                            )
                                        })
                                }))
                            })
                        })
                } else {
                    // Node scripts / Go / Cargo / Python tasks
                    d.children(proj.tasks.iter().enumerate().map(|(tix, task)| {
                        self.render_build_task_row(
                            SharedString::from(format!("code-build-task-{pidx}-{tix}")),
                            proj.clone(),
                            None,
                            task.clone(),
                            26.0,
                            cx,
                        )
                    }))
                }
            })
    }

    fn render_build_section_header(
        &self,
        id: SharedString,
        title: &'static str,
        collapsed: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .h(px(24.0))
            .pl(px(16.0))
            .pr_2()
            .cursor_pointer()
            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
            .flex()
            .items_center()
            .gap_1()
            .on_click(on_click)
            .child(
                icon(
                    if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    },
                    10.5,
                )
                .text_color(c(TEXT_MUTED)),
            )
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_SECONDARY))
                    .child(title),
            )
    }

    fn render_build_task_row(
        &self,
        id: SharedString,
        project: BuildProject,
        module_rel: Option<String>,
        task: BuildTaskItem,
        indent_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_maven = project.kind == BuildKind::Maven;
        let label = task.label.clone();
        let detail = task.detail.clone();
        div()
            .id(id)
            .h(px(26.0))
            .mx_1()
            .pl(px((indent_px - 4.0).max(8.0)))
            .pr_2()
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run_build_task(project.clone(), module_rel.clone(), task.clone(), cx);
            }))
            .child(if is_maven {
                icon(IconName::Settings, 12.5).text_color(c(TEXT_SECONDARY))
            } else {
                icon(IconName::Play, 10.5).text_color(c(ACCENT_GREEN))
            })
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_PRIMARY))
                    .child(label),
            )
            .when_some(detail, |d, desc| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(crate::theme::text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(desc),
                )
            })
    }

    /// Centered IDEA-style `Run Anything` modal for executing Maven goals (`CodeOverlay::RunMavenGoal`).
    pub(crate) fn render_run_maven_goal_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let maven_projects: Vec<(String, String, String)> = self
            .build
            .projects
            .iter()
            .filter(|p| p.kind == BuildKind::Maven)
            .map(|p| (p.id.clone(), p.name.clone(), p.env_root.clone()))
            .collect();

        let active_proj_id = self
            .build
            .run_goal_project_id
            .as_deref()
            .filter(|id| maven_projects.iter().any(|(pid, _, _)| pid == id))
            .map(ToOwned::to_owned)
            .or_else(|| maven_projects.first().map(|(pid, _, _)| pid.clone()));

        let active_proj_name = active_proj_id
            .as_deref()
            .and_then(|id| {
                maven_projects
                    .iter()
                    .find(|(pid, _, _)| pid == id)
                    .map(|(_, name, _)| name.clone())
            })
            .unwrap_or_else(|| "Project".to_owned());

        let skip_tests = self.build.active_config.maven_skip_tests;
        let items = self.filtered_maven_goal_items(cx);
        let selected_idx = self.build.run_goal_selection.clamped(items.len());
        let weak_view = cx.weak_entity();

        let project_picker = (!maven_projects.is_empty()).then(|| {
            let proj_items: Vec<(String, String, String, bool)> = maven_projects
                .iter()
                .map(|(id, name, rel)| {
                    let is_active = active_proj_id.as_deref() == Some(id.as_str());
                    (id.clone(), name.clone(), rel.clone(), is_active)
                })
                .collect();
            let view = weak_view.clone();
            Popover::new("code-run-mvn-project-popover")
                .anchor(Anchor::TopRight)
                .appearance(false)
                .trigger(
                    Button::new("code-run-mvn-project-trigger")
                        .ghost()
                        .xsmall()
                        .compact()
                        .h(px(24.0))
                        .px_2()
                        .rounded(px(RADIUS_SM))
                        .tooltip("选择执行目标的 Maven 项目")
                        .child(
                            div()
                                .max_w(px(190.0))
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(active_proj_name.clone()),
                                )
                                .child(
                                    icon(IconName::ChevronDown, 11.0)
                                        .flex_shrink_0()
                                        .text_color(c(TEXT_MUTED)),
                                ),
                        ),
                )
                .content(move |_, _, cx| {
                    let pop = cx.entity();
                    let items_c = proj_items.clone();
                    let view_c = view.clone();
                    crate::ui::menu_panel()
                        .w(px(240.0))
                        .mt_1()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("code-run-mvn-project-list")
                                .w_full()
                                .max_h(px(240.0))
                                .overflow_y_scroll()
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(items_c.into_iter().enumerate().map(
                                    move |(ix, (pid, name, rel, is_active))| {
                                        let pop_item = pop.clone();
                                        let view_item = view_c.clone();
                                        div()
                                            .id(("code-run-mvn-proj-item", ix))
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(RADIUS_SM))
                                            .cursor_pointer()
                                            .bg(if is_active {
                                                c(BG_ACTIVE)
                                            } else {
                                                gpui::transparent_black()
                                            })
                                            .hover(move |s| {
                                                s.bg(if is_active {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_HOVER)
                                                })
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(move |_, _, cx| {
                                                let pid_c = pid.clone();
                                                let _ = view_item.update(cx, |this, cx| {
                                                    this.select_run_maven_goal_project(pid_c, cx);
                                                });
                                                pop_item.update(cx, |_, cx| {
                                                    cx.emit(gpui::DismissEvent);
                                                });
                                            })
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(crate::theme::text_ui())
                                                            .text_color(if is_active {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(TEXT_PRIMARY)
                                                            })
                                                            .child(name),
                                                    )
                                                    .when(!rel.is_empty(), |d| {
                                                        d.child(
                                                            div()
                                                                .truncate()
                                                                .text_size(
                                                                    crate::theme::text_micro(),
                                                                )
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(rel),
                                                        )
                                                    }),
                                            )
                                            .when(is_active, |row| {
                                                row.child(
                                                    icon(IconName::Check, 12.0)
                                                        .flex_shrink_0()
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            })
                                    },
                                )),
                                ),
                        )
                })
        });

        div()
            .w(px(560.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Modal header: title + Project picker + close
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT))
                    .px_3p5()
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
                            .text_size(crate::theme::text_ui())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("执行 Maven 目标"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .when_some(project_picker, |row, picker| row.child(picker))
                            .child(
                                crate::ui::icon_action_trigger("code-run-mvn-close", false)
                                    .tooltip(tip("关闭 (Esc)"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_overlay(window, cx);
                                    }))
                                    .child(icon(IconName::X, 13.5)),
                            ),
                    ),
            )
            // Command input bar: italic blue `m` + `mvn` prefix + live-filtering input
            .child(
                div()
                    .h(px(44.0))
                    .px_3p5()
                    .flex_shrink_0()
                    .bg(c(BG_PANEL))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(16.0))
                            .flex_shrink_0()
                            .font_family("JetBrains Mono")
                            .italic()
                            .text_size(crate::theme::text_ui())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(ACCENT_BLUE))
                            .child("m"),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family("JetBrains Mono")
                            .text_size(crate::theme::text_ui())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child("mvn"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("JetBrains Mono")
                            .child(
                                Input::new(&self.build.custom_goal_input)
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded(px(RADIUS_SM))
                            .bg(c(BG_HOVER))
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child("Enter"),
                    ),
            )
            // Section divider: "Maven Goals ——————"
            .child(
                div()
                    .px_3p5()
                    .pt_2()
                    .pb_1()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_MUTED))
                            .child("Maven Goals"),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(c(BORDER_SUBTLE))),
            )
            // Scrollable Maven Goals list
            .child(
                div()
                    .id("code-run-maven-goals-scroll")
                    .max_h(px(360.0))
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(self.build.run_goal_selection.scroll_handle())
                    .child(
                        div()
                            .w_full()
                            .py_1()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .children(items.into_iter().enumerate().map(|(idx, item)| {
                        let is_selected = idx == selected_idx;
                        let goal_for_click = item.goal.clone();
                        div()
                            .id(("code-run-mvn-goal-row", idx))
                            .h(px(30.0))
                            .mx_1p5()
                            .px_2p5()
                            .rounded(px(RADIUS_SM))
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
                            .gap_3()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.run_maven_goal_command(&goal_for_click, window, cx);
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .flex_shrink_0()
                                            .font_family("JetBrains Mono")
                                            .italic()
                                            .text_size(crate::theme::text_ui())
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(c(ACCENT_BLUE))
                                            .child("m"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .font_family("JetBrains Mono")
                                            .text_size(crate::theme::text_ui())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("mvn {}", item.goal)),
                                    ),
                            )
                            .child(if item.is_custom {
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(ACCENT_BLUE_BG))
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(ACCENT_BLUE))
                                    .child("自定义")
                            } else {
                                div()
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(item.desc)
                            })
                    })),
                    ),
            )
            // Subtle footer bar
            .child(
                div()
                    .h(px(28.0))
                    .px_3p5()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .when(skip_tests, |row| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(RADIUS_SM))
                                        .bg(c(ACCENT_AMBER_BG))
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(ACCENT_AMBER))
                                        .child("-DskipTests"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child("↑↓ 选择 · Enter 执行 · Esc 关闭"),
                    ),
            )
    }
}

fn render_maven_toolbar_btn(
    id: &'static str,
    symbol: IconName,
    fg: u32,
    active: bool,
    tooltip_text: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let active_bg = if fg == ACCENT_AMBER {
        ACCENT_AMBER_BG
    } else if fg == ACCENT_RED {
        ACCENT_RED_BG
    } else {
        ACCENT_BLUE_BG
    };
    crate::ui::icon_action_trigger(id, active)
        .w(px(22.0))
        .h(px(22.0))
        .rounded_sm()
        .flex_shrink_0()
        .when(active, |d| d.bg(c(active_bg)))
        .tooltip(tip(tooltip_text))
        .on_click(on_click)
        .child(icon(symbol, 13.0).text_color(c(fg)))
}

fn render_toolbar_sep() -> impl IntoElement {
    div()
        .w(px(1.0))
        .h(px(13.0))
        .mx_0p5()
        .flex_shrink_0()
        .bg(c(BORDER_SUBTLE))
}

fn render_build_empty(msg: &'static str) -> impl IntoElement {
    div()
        .px_4()
        .py_8()
        .flex()
        .flex_col()
        .items_center()
        .gap_2()
        .child(icon(IconName::Package, 18.0).text_color(c(TEXT_MUTED)))
        .child(
            div()
                .text_size(crate::theme::text_caption())
                .text_color(c(TEXT_MUTED))
                .text_center()
                .child(msg),
        )
}
