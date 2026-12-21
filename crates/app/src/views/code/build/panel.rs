//! IDEA-style right-side `Maven / 构建` tool window (`M` / Build tree: Lifecycle, Profiles, Modules, Scripts).

use aio_code::{BuildKind, BuildProject, BuildTaskItem, default_maven_lifecycles};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::Input;

use super::build_kind_color;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BORDER_STRONG, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG, TREE_ROW_HOVER_BG, c, fs, icon, tip,
};
use crate::views::code::CodeWorkbenchView;

impl CodeWorkbenchView {
    pub(crate) fn render_build_tool_window(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let skip_tests = self.build.active_config.maven_skip_tests;
        let offline = self.build.active_config.maven_offline;
        let has_maven = self.build.has_maven();
        let running = self.build.is_running();
        let has_last_spec = self.build.last_spec.is_some();
        let has_custom_settings = !self.build.active_config.maven_settings_xml.is_empty()
            || !self.build.active_config.java_home.is_empty()
            || !self.build.active_config.maven_local_repo.is_empty();

        div()
            .w(px(self.build.panel_width))
            .h_full()
            .flex_shrink_0()
            .bg(c(TREE_BG))
            .flex()
            .flex_col()
            .overflow_hidden()
            // IDEA-style right tool window header (`Maven` + close)
            .child(
                div()
                    .h(px(32.0))
                    .px_2p5()
                    .flex_shrink_0()
                    .bg(c(TREE_BG))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .italic()
                                    .text_size(fs(14.0))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(c(ACCENT_AMBER))
                                    .child("m"),
                            )
                            .child(
                                div()
                                    .text_size(fs(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(if has_maven { "Maven" } else { "构建工具" }),
                            ),
                    )
                    .child(
                        div()
                            .id("code-build-close-panel")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                            .tooltip(tip("收起构建面板 (Alt+8)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.build.panel_open = false;
                                cx.notify();
                            }))
                            .child(icon(IconName::Minus, 12.5).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            // IDEA Maven icon action toolbar (Reload | Generate Sources | Download Deps |
            // Run/Stop | Execute Goal | Offline -o | Skip Tests | Expand | Collapse | Settings)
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
                            if self.build.show_custom_goal_bar {
                                ACCENT_BLUE
                            } else {
                                TEXT_SECONDARY
                            },
                            self.build.show_custom_goal_bar,
                            "执行自定义 Maven 目标 (Execute Maven Goal...)",
                            cx.listener(|this, _, window, cx| {
                                this.build.show_custom_goal_bar = !this.build.show_custom_goal_bar;
                                if this.build.show_custom_goal_bar {
                                    this.build.custom_goal_input.update(cx, |st, cx| {
                                        st.focus(window, cx);
                                    });
                                }
                                cx.notify();
                            }),
                        ))
                        .child(render_maven_toolbar_btn(
                            "code-maven-offline",
                            IconName::CloudOff,
                            if offline { ACCENT_BLUE } else { TEXT_SECONDARY },
                            offline,
                            "切换离线模式 (Maven -o)",
                            cx.listener(|this, _, _, cx| {
                                this.toggle_maven_offline(cx);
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
            // Inline `Execute Maven Goal...` bar when toggled
            .when(self.build.show_custom_goal_bar, |d| {
                d.child(
                    div()
                        .px_2()
                        .py_1p5()
                        .bg(c(BG_CHROME))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .h(px(26.0))
                                .rounded_sm()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(ACCENT_BLUE))
                                .px_1p5()
                                .flex()
                                .items_center()
                                .child(
                                    Input::new(&self.build.custom_goal_input)
                                        .w_full()
                                        .appearance(false)
                                        .bordered(false),
                                ),
                        )
                        .child(
                            div()
                                .id("code-mvn-exec-goal-run")
                                .h(px(26.0))
                                .px_2()
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .flex()
                                .items_center()
                                .text_size(fs(11.0))
                                .text_color(c(0xFFFFFF))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.run_custom_maven_goal(window, cx);
                                }))
                                .child("运行"),
                        ),
                )
            })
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
                        d.child(render_build_empty("请先打开一个代码工作空间"))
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
        let collapsed = self.build.collapsed_projects.contains(&proj.id);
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
                        if !this.build.collapsed_projects.remove(&toggle_id) {
                            this.build.collapsed_projects.insert(toggle_id.clone());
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
                            .text_size(fs(9.5))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(kind_color))
                            .child(proj.kind.badge()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(fs(12.0))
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
                                                            .text_color(c(0xFFFFFF)),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(fs(11.5))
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
                            let mod_lifecycles: Vec<BuildTaskItem> = default_maven_lifecycles()
                                .into_iter()
                                .filter(|t| {
                                    matches!(
                                        t.label.as_str(),
                                        "clean" | "compile" | "test" | "package" | "install"
                                    )
                                })
                                .collect();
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
                                                        .text_size(fs(11.5))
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
                    .text_size(fs(11.0))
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
        let label = task.label.clone();
        let detail = task.detail.clone();
        div()
            .id(id)
            .h(px(25.0))
            .pl(px(indent_px))
            .pr_2()
            .cursor_pointer()
            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run_build_task(project.clone(), module_rel.clone(), task.clone(), cx);
            }))
            .child(icon(IconName::Play, 10.5).text_color(c(ACCENT_GREEN)))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_PRIMARY))
                    .child(label),
            )
            .when_some(detail, |d, desc| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(fs(10.5))
                        .text_color(c(TEXT_MUTED))
                        .child(desc),
                )
            })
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
    div()
        .id(id)
        .w(px(22.0))
        .h(px(22.0))
        .rounded_sm()
        .flex_shrink_0()
        .cursor_pointer()
        .bg(if active { c(active_bg) } else { c(BG_CHROME) })
        .hover(|s| {
            s.bg(if active {
                c(active_bg)
            } else {
                c(TREE_ROW_HOVER_BG)
            })
        })
        .tooltip(tip(tooltip_text))
        .flex()
        .items_center()
        .justify_center()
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
                .text_size(fs(12.0))
                .text_color(c(TEXT_MUTED))
                .text_center()
                .child(msg),
        )
}
