//! GPUI rendering for `CodeWorkbenchView` following `docs/UI-SYSTEM.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use aio_code::{HttpMethod, TreeDirRole};
use aio_platform::ExecutionEnv;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
    uniform_list,
};
use gpui_base::input::{GutterColumn, InputHitArea};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::Editor;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::text::TextView;

use super::build::CODE_RIGHT_RAIL_WIDTH;
use super::build::run_widget::{CODE_RUN_WIDGET_WIDTH, render_run_kind_badge};
use super::git::CodeSideTool;
use super::git::branches_modal::CODE_BRANCH_SWITCHER_WIDTH;
use super::{
    CodeOverlay, CodePanelResize, CodePanelResizeTarget, CodeWorkbenchView, CopyPathKind,
    EditorPane, MarkdownViewMode, NavCandidate, SearchEverywhereTab, SearchResultKind,
    SplitDirection,
};
use crate::views::modals::{form_input, modal_backdrop, modal_shadow};
use crate::views::workspace_sidebar::SidebarLayout;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, CODE_TOOL_RAIL_WIDTH, EDITOR_BG, IconName, ModalSize, STATUSBAR_HEIGHT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG, TREE_DIR_EXCLUDED, TREE_DIR_MODULE,
    TREE_DIR_MODULE_BADGE, TREE_DIR_NORMAL, TREE_DIR_RESOURCES_BADGE, TREE_DIR_RESOURCES_ROOT,
    TREE_DIR_SOURCE_ROOT, TREE_DIR_TEST_ROOT, TREE_FILE_DATA, TREE_FILE_GO, TREE_FILE_IMAGE,
    TREE_FILE_JS_TS, TREE_FILE_JVM, TREE_FILE_MARKUP, TREE_FILE_MAVEN, TREE_FILE_PYTHON,
    TREE_FILE_RUST, TREE_FILE_SPRING_CONFIG, TREE_FILE_TEXT, TREE_INDENT_GUIDE,
    TREE_ROW_EXCLUDED_BG, TREE_ROW_EXCLUDED_HOVER_BG, TREE_ROW_HOVER_BG, TREE_ROW_SELECTED_BG,
    TREE_TEXT_DOTFILE, TREE_TEXT_EXCLUDED, TREE_TEXT_MODULE, TREE_TEXT_NORMAL, action_button, c,
    fs, icon, tip,
};

const CODE_PROJECT_SWITCHER_WIDTH: f32 = 240.0;

impl CodeWorkbenchView {
    pub fn render_workbench(
        &mut self,
        sidebar: Option<SidebarLayout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_split = !self.split_tabs.is_empty();
        let sidebar_visible = sidebar.is_some();
        let active_diff = self.git.active_diff.clone();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when(self.panel_resize.is_some(), |d| {
                d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.finish_code_panel_resize(cx);
                        return;
                    }
                    this.resize_code_panel(ev.position, window);
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, cx| {
                        this.finish_code_panel_resize(cx);
                    }),
                )
            })
            .child(self.render_workspace_bar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_code_tool_rail(sidebar_visible, cx))
                    .when_some(sidebar, |d, layout| {
                        d.child(match self.git.side_tool {
                            CodeSideTool::Project => {
                                self.render_project_tree(layout, cx).into_any_element()
                            }
                            CodeSideTool::Commit => {
                                self.render_commit_tool_window(layout, cx).into_any_element()
                            }
                        })
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .child(if let Some(ref diff) = active_diff {
                                self.render_git_diff_view(diff, cx).into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .when(
                                        has_split && self.split_direction == SplitDirection::Down,
                                        |d| d.flex_col(),
                                    )
                                    .overflow_hidden()
                                    .child(self.render_editor_pane(
                                        EditorPane::Primary,
                                        has_split,
                                        cx,
                                    ))
                                    .when(has_split, |d| {
                                        let vertical =
                                            self.split_direction == SplitDirection::Down;
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .when(vertical, |s| s.h(px(1.0)).w_full())
                                                .when(!vertical, |s| s.w(px(1.0)).h_full())
                                                .bg(c(BORDER_SUBTLE)),
                                        )
                                        .child(self.render_editor_pane(EditorPane::Split, true, cx))
                                    })
                                    .into_any_element()
                            })
                            .when(self.git.log_open, |d| {
                                d.child(self.render_panel_resize_handle(
                                    "code-resize-git-log",
                                    CodePanelResizeTarget::GitBottomLog,
                                    self.git.log_height,
                                    false,
                                    cx,
                                ))
                                .child(self.render_git_log_panel(cx))
                            })
                            .when(self.build.output_open, |d| {
                                d.child(self.render_panel_resize_handle(
                                    "code-resize-build-output",
                                    CodePanelResizeTarget::BuildBottomOutput,
                                    self.build.output_height,
                                    false,
                                    cx,
                                ))
                                .child(self.render_build_output_panel(cx))
                            }),
                    )
                    .when(self.build.panel_open, |d| {
                        d.child(self.render_panel_resize_handle(
                            "code-resize-build-right",
                            CodePanelResizeTarget::BuildRightPanel,
                            self.build.panel_width,
                            true,
                            cx,
                        ))
                        .child(self.render_build_tool_window(cx))
                    })
                    .child(self.render_code_right_tool_rail(cx)),
            )
            .child(self.render_status_bar(cx))
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
    }

    fn render_panel_resize_handle(
        &self,
        id: &'static str,
        target: CodePanelResizeTarget,
        current_size: f32,
        vertical_bar: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.panel_resize.is_some_and(|r| r.target == target);
        div()
            .id(id)
            .flex_shrink_0()
            .bg(if active { c(ACCENT_BLUE) } else { c(BG_CHROME) })
            .border_color(c(BORDER_SUBTLE))
            .when(vertical_bar, |d| {
                d.w(px(4.0)).h_full().border_l_1().cursor_col_resize()
            })
            .when(!vertical_bar, |d| {
                d.h(px(4.0)).w_full().border_t_1().cursor_row_resize()
            })
            .hover(|s| s.bg(c(ACCENT_BLUE)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.panel_resize = Some(CodePanelResize {
                        target,
                        start_pos: ev.position,
                        start_size: current_size,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    fn render_code_right_tool_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let build_open = self.build.panel_open;
        let output_open = self.build.output_open;
        let running = self.build.is_running();

        div()
            .w(px(CODE_RIGHT_RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("code-right-rail-build")
                            .relative()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if build_open {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if build_open {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("Maven / 构建工具窗 (Alt+8)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_build_panel(cx);
                            }))
                            .child(
                                div()
                                    .italic()
                                    .text_size(fs(15.5))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .text_color(if build_open {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child("m"),
                            )
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(5.0))
                                        .right(px(5.0))
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(c(ACCENT_GREEN)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("code-right-rail-build-output")
                            .relative()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if output_open {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if output_open {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("切换底部构建输出面板"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_build_output_panel(cx);
                            }))
                            .child(icon(IconName::Hammer, 16.5).text_color(if output_open {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            }))
                            .when(running, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(5.0))
                                        .right(px(5.0))
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(c(ACCENT_GREEN)),
                                )
                            }),
                    ),
            )
    }

    fn render_code_tool_rail(
        &self,
        sidebar_visible: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let project_active = sidebar_visible && self.git.side_tool == CodeSideTool::Project;
        let commit_active = sidebar_visible && self.git.side_tool == CodeSideTool::Commit;
        let log_active = self.git.log_open;
        let change_count = self.git.total_changes();

        div()
            .w(px(CODE_TOOL_RAIL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("code-rail-project")
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if project_active {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if project_active {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("项目文件树 (Alt+1)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_side_tool(CodeSideTool::Project, sidebar_visible, cx);
                            }))
                            .child(icon(IconName::Folder, 17.0).text_color(if project_active {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            })),
                    )
                    .child(
                        div()
                            .id("code-rail-commit")
                            .relative()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if commit_active {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if commit_active {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("Commit / Stash (Alt+0)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_side_tool(CodeSideTool::Commit, sidebar_visible, cx);
                            }))
                            .child(icon(IconName::GitCommitHorizontal, 18.0).text_color(
                                if commit_active {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .when(change_count > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .top(px(5.0))
                                        .right(px(5.0))
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(c(ACCENT_BLUE)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .id("code-rail-git-log")
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if log_active {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if log_active {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("Git 提交日志 (Alt+9)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_git_log_panel(cx);
                            }))
                            .child(icon(IconName::GitBranch, 17.0).text_color(if log_active {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            })),
                    ),
            )
    }

    fn render_workspace_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = self.store.disambiguated_workspace_labels();
        let active_ws = self.active_workspace();
        let active_label = active_ws
            .map(|ws| {
                labels
                    .get(&ws.id)
                    .cloned()
                    .unwrap_or_else(|| ws.name.clone())
            })
            .unwrap_or_else(|| "打开工作空间".to_owned());
        let switcher_open = matches!(self.overlay, Some(CodeOverlay::WorkspaceSwitcher));
        let (ws_initial, ws_badge_bg) = project_badge_style(&active_label);

        div()
            .h(px(36.0))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                // Left: IDEA New UI Project Switcher (`[F] finance ⌄`) + Git Branch Widget (`🌿 branch ⌄`)
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .id("code-project-switcher-pill")
                            .w(px(CODE_PROJECT_SWITCHER_WIDTH))
                            .h(px(26.0))
                            .px_2()
                            .rounded_md()
                            .flex_shrink_0()
                            .cursor_pointer()
                            .bg(if switcher_open {
                                c(BG_ACTIVE)
                            } else {
                                c(BG_CARD)
                            })
                            .border_1()
                            .border_color(if switcher_open {
                                c(ACCENT_BLUE)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .tooltip(tip("切换或打开代码工作空间"))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.store.workspaces.is_empty() {
                                    this.open_add_workspace_modal(window, cx);
                                } else if matches!(
                                    this.overlay,
                                    Some(CodeOverlay::WorkspaceSwitcher)
                                ) {
                                    this.close_overlay(window, cx);
                                } else {
                                    this.overlay_error = None;
                                    this.overlay = Some(CodeOverlay::WorkspaceSwitcher);
                                    cx.notify();
                                }
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded(px(4.0))
                                            .flex_shrink_0()
                                            .bg(c(ws_badge_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(fs(11.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(c(0x1E1F22))
                                            .child(ws_initial),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(fs(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(active_label),
                                    ),
                            )
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    )
                    // IDEA New UI: Git Branch Widget pill right beside the project switcher
                    .when_some(self.git.active_snapshot().cloned(), |row, snap| {
                        let branches_open = matches!(self.overlay, Some(CodeOverlay::GitBranches));
                        let branch_label = snap.branch.display_name();
                        row.child(
                            div()
                                .id("code-vcs-branch-pill")
                                .w(px(CODE_BRANCH_SWITCHER_WIDTH))
                                .h(px(26.0))
                                .px_2()
                                .rounded_md()
                                .flex_shrink_0()
                                .bg(if branches_open {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_CARD)
                                })
                                .border_1()
                                .border_color(if branches_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                .tooltip(tip("Git 分支与多仓库管理"))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .text_size(fs(11.5))
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if matches!(this.overlay, Some(CodeOverlay::GitBranches)) {
                                        this.close_overlay(window, cx);
                                    } else {
                                        this.open_git_branches_modal(window, cx);
                                    }
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            icon(IconName::GitBranch, 12.0)
                                                .text_color(c(ACCENT_BLUE)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(branch_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .when(snap.branch.ahead > 0, |b| {
                                            b.child(
                                                div()
                                                    .text_size(fs(10.5))
                                                    .text_color(c(ACCENT_GREEN))
                                                    .child(format!("↑{}", snap.branch.ahead)),
                                            )
                                        })
                                        .when(snap.branch.behind > 0, |b| {
                                            b.child(
                                                div()
                                                    .text_size(fs(10.5))
                                                    .text_color(c(ACCENT_BLUE))
                                                    .child(format!("↓{}", snap.branch.behind)),
                                            )
                                        })
                                        .child(
                                            icon(IconName::ChevronDown, 11.0)
                                                .text_color(c(TEXT_MUTED)),
                                        ),
                                ),
                        )
                    }),
            )
            // Right: IDEA New UI Run Widget (`[S FinanceLivenessApplication ⌄] ▶ ⋮`) + VCS + Search + Settings
            .child({
                let git_busy = self.git.in_flight_op.is_some();
                let has_git = !self.git.repos.is_empty();
                let build_running = self.build.is_running();
                let run_dropdown_open =
                    matches!(self.overlay, Some(CodeOverlay::RunConfigurations));
                let active_run = self.build.active_run_config().cloned();
                let run_label = match &active_run {
                    Some(cfg) => cfg.name.clone(),
                    None if self.build.is_current_file_selected() => "Current File".to_owned(),
                    None => "运行配置".to_owned(),
                };
                let has_workspace = self.active_workspace().is_some();

                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(has_workspace, |bar| {
                        bar.child(
                            div()
                                .id("code-top-run-widget-pill")
                                .w(px(CODE_RUN_WIDGET_WIDTH))
                                .h(px(26.0))
                                .px_2()
                                .rounded_md()
                                .bg(if run_dropdown_open {
                                    c(BG_ACTIVE)
                                } else {
                                    c(BG_CARD)
                                })
                                .border_1()
                                .border_color(if run_dropdown_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                .tooltip(tip("选择或编辑运行配置 (Run Configurations)"))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if matches!(this.overlay, Some(CodeOverlay::RunConfigurations))
                                    {
                                        this.close_overlay(window, cx);
                                    } else {
                                        this.overlay_error = None;
                                        this.overlay = Some(CodeOverlay::RunConfigurations);
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .when_some(active_run.as_ref(), |p, cfg| {
                                            p.child(render_run_kind_badge(cfg.kind))
                                        })
                                        .when(active_run.is_none(), |p| {
                                            p.child(
                                                icon(IconName::FileCode, 12.5)
                                                    .text_color(c(TEXT_SECONDARY)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(fs(11.5))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(run_label),
                                        ),
                                )
                                .child(icon(IconName::ChevronDown, 10.5).text_color(c(TEXT_MUTED))),
                        )
                        .child(if build_running {
                            div()
                                .id("code-top-build-stop")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                .tooltip(tip("停止当前运行 / 构建"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stop_running_build(cx);
                                }))
                                .child(icon(IconName::Square, 11.5).text_color(c(ACCENT_RED)))
                        } else {
                            div()
                                .id("code-top-build-run")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip("运行当前选中的启动配置"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.run_selected_configuration(cx);
                                }))
                                .child(icon(IconName::Play, 13.0).text_color(c(ACCENT_GREEN)))
                        })
                    })
                    .when(has_git, |bar| {
                        bar.child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                            .child(
                                div()
                                    .id("code-vcs-pull-btn")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .when(!git_busy, |b| {
                                        b.cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git_remote_op("pull", cx);
                                            }))
                                    })
                                    .tooltip(tip("更新项目 (Git Pull)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(IconName::ArrowDown, 13.0).text_color(if git_busy {
                                        c(TEXT_MUTED)
                                    } else {
                                        c(ACCENT_BLUE)
                                    })),
                            )
                            .child(
                                div()
                                    .id("code-vcs-push-btn")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .when(!git_busy, |b| {
                                        b.cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git_remote_op("push", cx);
                                            }))
                                    })
                                    .tooltip(tip("推送到远程 (Git Push)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon(IconName::ArrowUp, 13.0).text_color(if git_busy {
                                        c(TEXT_MUTED)
                                    } else {
                                        c(ACCENT_GREEN)
                                    })),
                            )
                    })
                    .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("code-top-search-everywhere")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("全局搜索 Search Everywhere (双击 Shift)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_search_everywhere(
                                    SearchEverywhereTab::All,
                                    window,
                                    cx,
                                );
                            }))
                            .child(icon(IconName::Search, 13.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .id("code-top-build-settings")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("Maven / JDK 与构建工具设置"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_build_settings_modal(window, cx);
                            }))
                            .child(icon(IconName::Settings, 13.0).text_color(c(TEXT_SECONDARY))),
                    )
            })
    }

    fn render_project_tree(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_ws = self.active_workspace();

        layout
            .panel()
            .bg(c(TREE_BG))
            .overflow_hidden()
            .child(
                // Tree header toolbar (IDEA Project tool window header)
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::Folder, 12.5).text_color(c(TREE_DIR_NORMAL)))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TREE_TEXT_MODULE))
                                    .child("项目"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                div()
                                    .id("code-tree-locate")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .tooltip(tip("定位当前打开的文件"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.locate_active_file(cx);
                                    }))
                                    .child(
                                        icon(IconName::LocateFixed, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-tree-expand-all")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .tooltip(tip("展开目录"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.expand_all_tree_dirs(cx);
                                    }))
                                    .child(
                                        icon(IconName::ChevronsUpDown, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-tree-collapse-all")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .tooltip(tip("全部折叠"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.collapse_all_tree_dirs(cx);
                                    }))
                                    .child(
                                        icon(IconName::ChevronsDownUp, 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            ),
                    ),
            )
            .child(if active_ws.is_none() {
                div()
                    .flex_1()
                    .min_h_0()
                    .px_2p5()
                    .py_4()
                    .text_xs()
                    .text_color(c(TEXT_MUTED))
                    .child("尚未打开工作空间")
                    .into_any_element()
            } else {
                uniform_list(
                    "code-project-tree-scroll",
                    self.tree_rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        let active_file = this.active_file().cloned();
                        range
                            .filter_map(|ix| this.tree_rows.get(ix).map(|row| (ix, row.clone())))
                            .map(|(ix, row)| {
                                let row_path = row.path.clone();
                                let is_dir = row.is_dir;
                                let is_selected =
                                    active_file.as_deref() == Some(row.path.as_path());
                                let is_excluded = row.dir_role == TreeDirRole::Excluded;
                                let is_module = row.dir_role == TreeDirRole::Module;
                                let depth = row.depth;
                                let indent = 6.0 + (depth as f32) * 16.0;

                                let row_bg = if is_selected {
                                    c(TREE_ROW_SELECTED_BG)
                                } else if is_excluded {
                                    c(TREE_ROW_EXCLUDED_BG)
                                } else {
                                    c(TREE_BG)
                                };
                                let row_hover_bg = if is_selected {
                                    c(TREE_ROW_SELECTED_BG)
                                } else if is_excluded {
                                    c(TREE_ROW_EXCLUDED_HOVER_BG)
                                } else {
                                    c(TREE_ROW_HOVER_BG)
                                };
                                let text_color = if is_selected {
                                    c(TEXT_PRIMARY)
                                } else if is_excluded {
                                    c(TREE_TEXT_EXCLUDED)
                                } else if row.is_dotfile {
                                    c(TREE_TEXT_DOTFILE)
                                } else if is_module {
                                    c(TREE_TEXT_MODULE)
                                } else {
                                    c(TREE_TEXT_NORMAL)
                                };

                                let node_icon = if row.is_dir {
                                    render_dir_icon(row.dir_role, row.expanded, row_bg)
                                } else {
                                    render_file_icon(&row.display_name, row.is_dotfile)
                                };

                                div()
                                    .id(SharedString::from(format!("code-tree-row-{ix}")))
                                    .relative()
                                    .w_full()
                                    .h(px(23.0))
                                    .pl(px(indent))
                                    .pr_2()
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .bg(row_bg)
                                    .hover(move |s| s.bg(row_hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(crate::theme::fs(12.5))
                                    .when(is_module, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                                    .text_color(text_color)
                                    .children((0..depth).map(|lvl| {
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(px(11.0 + (lvl as f32) * 16.0))
                                            .w(px(1.0))
                                            .bg(c(TREE_INDENT_GUIDE))
                                    }))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if is_dir {
                                            this.toggle_tree_dir(row_path.clone(), cx);
                                        } else {
                                            this.open_file(
                                                row_path.clone(),
                                                this.active_pane,
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        }
                                    }))
                                    .child(if row.is_dir {
                                        icon(
                                            if row.expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            },
                                            11.0,
                                        )
                                        .text_color(c(TEXT_MUTED))
                                        .into_any_element()
                                    } else {
                                        div().w(px(11.0)).flex_shrink_0().into_any_element()
                                    })
                                    .child(node_icon)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(row.display_name.clone()),
                                    )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .w_full()
                .px_1()
                .py_1()
                .track_scroll(&self.tree_scroll)
                .into_any_element()
            })
    }

    fn render_editor_pane(
        &self,
        pane: EditorPane,
        is_split_mode: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tabs = match pane {
            EditorPane::Primary => &self.primary_tabs,
            EditorPane::Split => &self.split_tabs,
        };
        let active_path = self.active_file_in_pane(pane).cloned();
        let pane_focused = self.active_pane == pane;

        // Disambiguate duplicate file names across subprojects (e.g. `pom.xml · workhub-backend`).
        let tab_labels = disambiguate_tab_names(tabs, self.active_workspace().map(|w| w.root()));
        let tab_count = tabs.len();

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.active_pane != pane {
                        this.active_pane = pane;
                        cx.notify();
                    }
                }),
            )
            .when(tabs.is_empty(), |d| d.child(self.render_empty_editor(cx)))
            .when(!tabs.is_empty(), |d| {
                d.child(
                    // File tab bar (32px)
                    div()
                        .h(px(32.0))
                        .w_full()
                        .flex_shrink_0()
                        .bg(c(BG_CHROME))
                        .border_b_1()
                        .border_color(if is_split_mode && pane_focused {
                            c(ACCENT_BLUE)
                        } else {
                            c(BORDER_SUBTLE)
                        })
                        .px_1p5()
                        .id(SharedString::from(format!("code-tab-bar-{pane:?}")))
                        .overflow_x_scroll()
                        .flex()
                        .items_center()
                        .gap_1()
                        .children(tabs.iter().enumerate().map(|(ix, path)| {
                            let is_active = active_path.as_ref() == Some(path);
                            let buf = self.buffers.get(path);
                            let dirty = buf.is_some_and(|b| b.dirty);
                            let readonly = buf.is_some_and(|b| b.readonly);
                            let label = buf
                                .and_then(|b| b.display_title.clone())
                                .or_else(|| tab_labels.get(path).cloned())
                                .unwrap_or_else(|| file_name_of(path));
                            let open_path = path.clone();
                            let close_path = path.clone();
                            let middle_close_path = path.clone();
                            let menu_path = path.clone();
                            let tab_view = cx.entity().downgrade();
                            let has_left = ix > 0;
                            let has_right = ix + 1 < tab_count;
                            let has_others = tab_count > 1;
                            let raw_name = file_name_of(path);

                            div()
                                .id(SharedString::from(format!("code-tab-{pane:?}-{ix}")))
                                .h(px(25.0))
                                .px_2()
                                .rounded_sm()
                                .flex_shrink_0()
                                .cursor_pointer()
                                .bg(if is_active { c(EDITOR_BG) } else { c(BG_CHROME) })
                                .border_1()
                                .border_color(if is_active {
                                    c(BORDER_STRONG)
                                } else {
                                    c(BG_CHROME)
                                })
                                .hover(|s| s.bg(if is_active { c(EDITOR_BG) } else { c(BG_HOVER) }))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .text_xs()
                                .text_color(if is_active {
                                    c(TEXT_PRIMARY)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .on_mouse_down(
                                    MouseButton::Middle,
                                    cx.listener(move |this, _, window, cx| {
                                        this.close_tab(&middle_close_path, pane, window, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_file(
                                        open_path.clone(),
                                        pane,
                                        None,
                                        true,
                                        window,
                                        cx,
                                    );
                                }))
                                .when(readonly, |d| {
                                    d.child(icon(IconName::Lock, 11.0).text_color(c(TEXT_MUTED)))
                                })
                                .when(!readonly, |d| {
                                    d.child(render_file_icon(&raw_name, raw_name.starts_with('.')))
                                })
                                .child(label)
                                .when(dirty, |d| {
                                    d.child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(c(ACCENT_AMBER)),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-tab-close-{pane:?}-{ix}"
                                        )))
                                        .w(px(16.0))
                                        .h(px(16.0))
                                        .rounded_sm()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.close_tab(&close_path, pane, window, cx);
                                        }))
                                        .child(icon(IconName::X, 10.0).text_color(c(TEXT_MUTED))),
                                )
                                .context_menu(move |menu, window, cx| {
                                    let p_close = menu_path.clone();
                                    let p_other = menu_path.clone();
                                    let p_left = menu_path.clone();
                                    let p_right = menu_path.clone();
                                    let p_copy = menu_path.clone();
                                    let p_sr = menu_path.clone();
                                    let p_smr = menu_path.clone();
                                    let p_sd = menu_path.clone();
                                    let p_smd = menu_path.clone();

                                    let v1 = tab_view.clone();
                                    let v2 = tab_view.clone();
                                    let v3 = tab_view.clone();
                                    let v4 = tab_view.clone();
                                    let v5 = tab_view.clone();
                                    let v_copy = tab_view.clone();
                                    let v6 = tab_view.clone();
                                    let v7 = tab_view.clone();
                                    let v8 = tab_view.clone();
                                    let v9 = tab_view.clone();

                                    menu.item(
                                        PopupMenuItem::element(|_, _| {
                                            div()
                                                .w_full()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_6()
                                                .child("关闭")
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::fs(11.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child("Ctrl+F4"),
                                                )
                                        })
                                        .on_click(move |_, w, cx| {
                                            let _ = v1.update(cx, |this, cx| {
                                                this.close_tab(&p_close, pane, w, cx);
                                            });
                                        }),
                                    )
                                    .item(
                                        PopupMenuItem::new("关闭其他标签")
                                            .disabled(!has_others)
                                            .on_click(move |_, w, cx| {
                                                let _ = v2.update(cx, |this, cx| {
                                                    this.close_other_tabs(&p_other, pane, w, cx);
                                                });
                                            }),
                                    )
                                    .item(PopupMenuItem::new("关闭全部标签").on_click(
                                        move |_, w, cx| {
                                            let _ = v3.update(cx, |this, cx| {
                                                this.close_all_tabs(pane, w, cx);
                                            });
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("关闭左侧标签")
                                            .disabled(!has_left)
                                            .on_click(move |_, w, cx| {
                                                let _ = v4.update(cx, |this, cx| {
                                                    this.close_tabs_to_left(&p_left, pane, w, cx);
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new("关闭右侧标签")
                                            .disabled(!has_right)
                                            .on_click(move |_, w, cx| {
                                                let _ = v5.update(cx, |this, cx| {
                                                    this.close_tabs_to_right(&p_right, pane, w, cx);
                                                });
                                            }),
                                    )
                                    .separator()
                                    .submenu("复制路径 / 引用", window, cx, move |sub, _, _| {
                                        let p_abs = p_copy.clone();
                                        let p_rel = p_copy.clone();
                                        let p_name = p_copy.clone();
                                        let p_line = p_copy.clone();
                                        let va = v_copy.clone();
                                        let vr = v_copy.clone();
                                        let vn = v_copy.clone();
                                        let vl = v_copy.clone();
                                        sub.item(PopupMenuItem::new("绝对路径").on_click(
                                            move |_, _, cx| {
                                                let _ = va.update(cx, |this, cx| {
                                                    this.copy_tab_path(
                                                        &p_abs,
                                                        CopyPathKind::Absolute,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .item(PopupMenuItem::new("相对路径").on_click(
                                            move |_, _, cx| {
                                                let _ = vr.update(cx, |this, cx| {
                                                    this.copy_tab_path(
                                                        &p_rel,
                                                        CopyPathKind::Relative,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .item(PopupMenuItem::new("文件名").on_click(
                                            move |_, _, cx| {
                                                let _ = vn.update(cx, |this, cx| {
                                                    this.copy_tab_path(
                                                        &p_name,
                                                        CopyPathKind::FileName,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .item(PopupMenuItem::new("路径与行号").on_click(
                                            move |_, _, cx| {
                                                let _ = vl.update(cx, |this, cx| {
                                                    this.copy_tab_path(
                                                        &p_line,
                                                        CopyPathKind::PathWithLine,
                                                        cx,
                                                    );
                                                });
                                            },
                                        ))
                                        .min_w(px(150.0))
                                    })
                                    .separator()
                                    .item(
                                        PopupMenuItem::new("向右分屏")
                                            .icon(IconName::Columns2)
                                            .on_click(move |_, w, cx| {
                                                let _ = v6.update(cx, |this, cx| {
                                                    this.split_open(
                                                        p_sr.clone(),
                                                        pane,
                                                        SplitDirection::Right,
                                                        false,
                                                        w,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .item(PopupMenuItem::new("向右分屏并移动").on_click(
                                        move |_, w, cx| {
                                            let _ = v7.update(cx, |this, cx| {
                                                this.split_open(
                                                    p_smr.clone(),
                                                    pane,
                                                    SplitDirection::Right,
                                                    true,
                                                    w,
                                                    cx,
                                                );
                                            });
                                        },
                                    ))
                                    .item(
                                        PopupMenuItem::new("向下分屏")
                                            .icon(IconName::Rows2)
                                            .on_click(move |_, w, cx| {
                                                let _ = v8.update(cx, |this, cx| {
                                                    this.split_open(
                                                        p_sd.clone(),
                                                        pane,
                                                        SplitDirection::Down,
                                                        false,
                                                        w,
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
                                    .item(PopupMenuItem::new("向下分屏并移动").on_click(
                                        move |_, w, cx| {
                                            let _ = v9.update(cx, |this, cx| {
                                                this.split_open(
                                                    p_smd.clone(),
                                                    pane,
                                                    SplitDirection::Down,
                                                    true,
                                                    w,
                                                    cx,
                                                );
                                            });
                                        },
                                    ))
                                    .min_w(px(195.0))
                                })
                        })),
                )
                .when_some(active_path, |d, path| {
                    let breadcrumb = self.render_breadcrumb(&path, pane, cx);
                    let content_el = self.buffers.get(&path).map(|buf| {
                        let is_md = is_markdown_path(&path);
                        let md_mode = if is_md {
                            self.markdown_mode_for(&path)
                        } else {
                            MarkdownViewMode::Source
                        };

                        let editor_path = path.clone();
                        let make_editor = || {
                            let click_path = editor_path.clone();
                            div()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .h_full()
                                .bg(c(EDITOR_BG))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |this, ev: &MouseDownEvent, window, cx| {
                                            let hit = this
                                                .buffers
                                                .get(&click_path)
                                                .and_then(|b| b.editor.read(cx).hit_test(ev.position));
                                            if let Some(hit) = hit
                                                && matches!(
                                                    hit.area,
                                                    InputHitArea::Gutter {
                                                        column: Some(GutterColumn::Icons),
                                                        ..
                                                    }
                                                )
                                                && let Some(row) = hit.row
                                                && let Some(marker) = this
                                                    .buffers
                                                    .get(&click_path)
                                                    .and_then(|b| {
                                                        b.gutter_nav_markers
                                                            .read()
                                                            .ok()
                                                            .and_then(|m| {
                                                                m.iter()
                                                                    .find(|mk| mk.line == row as u32)
                                                                    .cloned()
                                                            })
                                                    })
                                            {
                                                cx.stop_propagation();
                                                this.trigger_gutter_navigation(
                                                    click_path.clone(),
                                                    marker,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    ),
                                )
                                .child(
                                    Editor::new(&buf.editor)
                                        .h(gpui::relative(1.0))
                                        .size_full()
                                        .appearance(false)
                                        .bordered(false)
                                        .readonly(buf.readonly),
                                )
                        };

                        match md_mode {
                            MarkdownViewMode::Source => make_editor().w_full().into_any_element(),
                            MarkdownViewMode::Preview => {
                                let md_text = buf.editor.read(cx).value().to_string();
                                self.render_markdown_preview(&path, pane, md_text, cx)
                            }
                            MarkdownViewMode::Split => {
                                let md_text = buf.editor.read(cx).value().to_string();
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .w_full()
                                    .flex()
                                    .overflow_hidden()
                                    .child(make_editor())
                                    .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(c(BORDER_SUBTLE)))
                                    .child(self.render_markdown_preview(&path, pane, md_text, cx))
                                    .into_any_element()
                            }
                        }
                    });
                    d.child(breadcrumb).when_some(content_el, |d, el| d.child(el))
                })
            })
    }

    fn render_markdown_preview(
        &self,
        path: &Path,
        pane: EditorPane,
        content: String,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let base_dir = path.parent().map(Path::to_path_buf);
        let view = cx.entity().downgrade();
        let scroll_id = SharedString::from(format!("code-md-scroll-{pane:?}-{}", path.display()));
        let md_id = SharedString::from(format!("code-md-view-{pane:?}-{}", path.display()));

        div()
            .id(scroll_id)
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .bg(c(EDITOR_BG))
            .overflow_y_scroll()
            .px_6()
            .py_5()
            .child(
                div()
                    .w_full()
                    .max_w(px(880.0))
                    .child(
                        TextView::markdown(
                            md_id,
                            crate::views::markdown::normalize_cjk_markdown_emphasis(&content),
                        )
                            .selectable(true)
                            .on_link_click(move |href, _ev, window, cx| {
                                let target = href.to_string();
                                if target.starts_with("http://") || target.starts_with("https://") {
                                    cx.open_url(&target);
                                } else if let Some(dir) = &base_dir {
                                    let clean = target.split('#').next().unwrap_or(&target);
                                    if !clean.is_empty() {
                                        let candidate = dir.join(clean);
                                        if candidate.is_file() {
                                            let _ = view.update(cx, |this, cx| {
                                                this.open_file(
                                                    candidate,
                                                    pane,
                                                    None,
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }
                                    }
                                }
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_breadcrumb(
        &self,
        path: &Path,
        pane: EditorPane,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let buf = self.buffers.get(path);
        let rel = buf
            .and_then(|b| {
                b.virtual_uri.as_ref().map(|uri| match &b.description {
                    Some(desc) => format!("{desc} › {}", b.display_title.as_deref().unwrap_or(uri)),
                    None => b.display_title.clone().unwrap_or_else(|| uri.clone()),
                })
            })
            .unwrap_or_else(|| {
                self.active_workspace()
                    .and_then(|ws| path.strip_prefix(ws.root()).ok())
                    .map(|p| p.to_string_lossy().replace('\\', " › "))
                    .unwrap_or_else(|| path.to_string_lossy().into_owned())
            });
        let subproject = self.subproject_label_for(path);
        let dirty = buf.is_some_and(|b| b.dirty);
        let readonly = buf.is_some_and(|b| b.readonly);
        let is_md = is_markdown_path(path);
        let md_mode = if is_md {
            Some(self.markdown_mode_for(path))
        } else {
            None
        };
        let md_path = path.to_path_buf();

        div()
            .h(px(26.0))
            .w_full()
            .flex_shrink_0()
            .bg(c(EDITOR_BG))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::fs(11.0))
                    .text_color(c(TEXT_MUTED))
                    .child(rel),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(md_mode, |d, cur_mode| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .p(px(1.5))
                                .rounded(px(5.0))
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .children(
                                    [
                                        (MarkdownViewMode::Source, "源码"),
                                        (MarkdownViewMode::Split, "分屏"),
                                        (MarkdownViewMode::Preview, "预览"),
                                    ]
                                    .into_iter()
                                    .map(|(mode, label)| {
                                        let active = cur_mode == mode;
                                        let p = md_path.clone();
                                        div()
                                            .id(SharedString::from(format!(
                                                "code-md-mode-{pane:?}-{mode:?}"
                                            )))
                                            .h(px(18.0))
                                            .px_2()
                                            .rounded(px(3.5))
                                            .cursor_pointer()
                                            .bg(if active { c(BG_ACTIVE) } else { c(BG_CARD) })
                                            .hover(|s| {
                                                s.bg(if active { c(BG_ACTIVE) } else { c(BG_HOVER) })
                                            })
                                            .flex()
                                            .items_center()
                                            .text_size(crate::theme::fs(10.5))
                                            .text_color(if active {
                                                c(TEXT_PRIMARY)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_markdown_mode(p.clone(), mode, cx);
                                            }))
                                            .child(label)
                                    }),
                                ),
                        )
                    })
                    .when_some(subproject, |d, (lang, name)| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded_sm()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .text_size(crate::theme::fs(10.0))
                                .text_color(c(TEXT_SECONDARY))
                                .child(format!("{} · {name}", lang.label())),
                        )
                    })
                    .when(readonly, |d| {
                        d.child(
                            div()
                                .px_1p5()
                                .py(px(1.0))
                                .rounded_sm()
                                .bg(c(ACCENT_AMBER_BG))
                                .text_size(crate::theme::fs(10.0))
                                .text_color(c(ACCENT_AMBER))
                                .child("只读"),
                        )
                    })
                    .when(dirty && !readonly, |d| {
                        d.child(
                            div()
                                .id("code-breadcrumb-save")
                                .px_1p5()
                                .py(px(1.0))
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(crate::theme::fs(10.5))
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_active_file(false, cx);
                                }))
                                .child(icon(IconName::Save, 10.0).text_color(c(ACCENT_BLUE)))
                                .child("保存"),
                        )
                    }),
            )
    }

    fn render_empty_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ws = self.active_workspace();
        let (title, subtitle) = match active_ws {
            Some(ws) => (
                ws.name.clone(),
                "从左侧文件树选择文件开始阅读".to_string(),
            ),
            None => (
                "代码工作台".to_string(),
                "打开一个本地代码目录，开始多项目阅读与轻量编辑".to_string(),
            ),
        };
        let has_ws = active_ws.is_some();

        let kbd = |keys: &'static str, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(c(BG_PANEL))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(crate::theme::fs(10.0))
                        .text_color(c(TEXT_SECONDARY))
                        .child(keys),
                )
                .child(
                    div()
                        .text_size(crate::theme::fs(11.0))
                        .text_color(c(TEXT_MUTED))
                        .child(label),
                )
        };

        div()
            .flex_1()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_6()
            .pb_8()
            .gap_5()
            .child(
                // Minimal borderless header lockup directly on the canvas (matches Agent stage)
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2p5()
                    .child(
                        div()
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded_xl()
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Code, 20.0).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .mt_1()
                            .text_lg()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(c(TEXT_MUTED))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2p5()
                    .when(!has_ws, |d| {
                        d.child(
                            action_button("code-empty-open-ws")
                                .primary()
                                .icon(IconName::FolderPlus)
                                .label("打开工作空间")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_add_workspace_modal(window, cx);
                                })),
                        )
                    })
                    .when(has_ws, |d| {
                        d.child(
                            action_button("code-empty-recent")
                                .secondary()
                                .icon(IconName::FileText)
                                .label("最近文件")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_recent_files_popup(window, cx);
                                })),
                        )
                        .child(
                            action_button("code-empty-open-another")
                                .secondary()
                                .icon(IconName::FolderPlus)
                                .label("打开工作空间")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_add_workspace_modal(window, cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(kbd("Ctrl B", "跳转定义"))
                    .child(kbd("Ctrl Alt B", "跳转实现"))
                    .child(kbd("Ctrl E", "最近文件"))
                    .child(kbd("Ctrl G", "跳转行"))
                    .child(kbd("Alt 1", "文件树")),
            )
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ws = self.active_workspace();
        let active_buf = self.active_file().and_then(|p| self.buffers.get(p));
        let (ln, col, lang_label, readonly) = match active_buf {
            Some(buf) => {
                let pos = buf.editor.read(cx).cursor_position();
                let lang_name = self
                    .kernel
                    .languages()
                    .get(&buf.language)
                    .map(|c| c.name)
                    .unwrap_or_else(|| buf.language.as_str().to_owned());
                (pos.line + 1, pos.character + 1, lang_name, buf.readonly)
            }
            None => (0, 0, "—".into(), false),
        };

        let active_sub = self.active_subproject_key();
        let active_servers = active_sub
            .as_ref()
            .and_then(|k| self.subproject_servers.get(k));
        let lsp_badge: Option<(u32, String)> = if let Some((_, ref msg)) = self.lsp_installing {
            Some((ACCENT_BLUE, msg.clone()))
        } else if let Some(servers) = active_servers {
            use aio_code::ide_core::event::ServerStatus;
            if let Some(s) = servers.iter().find(|s| matches!(s.status, ServerStatus::Ready)) {
                Some((ACCENT_GREEN, format!("LSP · {}", s.name)))
            } else if let Some(s) = servers
                .iter()
                .find(|s| matches!(s.status, ServerStatus::Starting))
            {
                Some((ACCENT_AMBER, format!("正在初始化 {}...", s.name)))
            } else if servers.iter().any(|s| matches!(s.status, ServerStatus::Missing)) {
                Some((TEXT_MUTED, "语言服务未安装".into()))
            } else {
                None
            }
        } else {
            None
        };
        let retry_tool = self.failed_install_tool.clone();

        // IDEA-style bottom file path breadcrumbs when an editor file is active
        let breadcrumbs: Vec<String> = match (active_ws, self.active_file()) {
            (Some(ws), Some(path)) => {
                let mut crumbs = vec![ws.name.clone()];
                if let Ok(rel) = path.strip_prefix(ws.root()) {
                    for comp in rel.components() {
                        if let std::path::Component::Normal(seg) = comp {
                            crumbs.push(seg.to_string_lossy().into_owned());
                        }
                    }
                } else if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    crumbs.push(name.to_owned());
                }
                crumbs
            }
            (Some(ws), None) => vec![ws.name.clone()],
            _ => Vec::new(),
        };

        div()
            .h(px(STATUSBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .px_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .text_size(crate::theme::fs(11.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .overflow_hidden()
                    .when(breadcrumbs.is_empty(), |d| {
                        d.child(
                            div()
                                .text_color(c(TEXT_MUTED))
                                .child("未打开工作空间"),
                        )
                    })
                    .when(!breadcrumbs.is_empty(), |d| {
                        let total = breadcrumbs.len();
                        let display_crumbs: Vec<String> = if total > 6 {
                            let mut slim = vec![breadcrumbs[0].clone(), "…".to_owned()];
                            slim.extend(breadcrumbs[total - 4..].iter().cloned());
                            slim
                        } else {
                            breadcrumbs
                        };
                        let last_ix = display_crumbs.len().saturating_sub(1);
                        d.children(display_crumbs.into_iter().enumerate().map(|(ix, seg)| {
                            let is_last = ix == last_ix;
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_shrink_0()
                                .when(ix > 0, |s| {
                                    s.child(
                                        icon(IconName::ChevronRight, 9.5)
                                            .text_color(c(TEXT_MUTED)),
                                    )
                                })
                                .child(
                                    div()
                                        .text_color(if is_last {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .child(seg),
                                )
                        }))
                    })
                    .when_some(lsp_badge, |d, (dot_color, label)| {
                        d.child(div().text_color(c(BORDER_STRONG)).child("|"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(c(dot_color)),
                                    )
                                    .child(div().text_color(c(TEXT_SECONDARY)).child(label)),
                            )
                    })
                    .when_some(retry_tool, |d, (name, disp)| {
                        d.child(
                            div()
                                .id("code-lsp-retry-install")
                                .px_1p5()
                                .rounded_sm()
                                .bg(c(ACCENT_BLUE_BG))
                                .cursor_pointer()
                                .text_color(c(ACCENT_BLUE))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ensure_managed_server_install(
                                        name.clone(),
                                        disp.clone(),
                                        true,
                                        window,
                                        cx,
                                    );
                                }))
                                .child("重试安装"),
                        )
                    })
                    .when_some(self.notice.as_ref(), |d, (msg, is_err)| {
                        d.child(div().text_color(c(BORDER_STRONG)).child("|"))
                            .child(
                                div()
                                    .text_color(if *is_err {
                                        c(ACCENT_RED)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .truncate()
                                    .child(msg.clone()),
                            )
                            .when(*is_err && msg.contains("外部被修改"), |d| {
                                d.child(
                                    div()
                                        .id("code-status-reload")
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(c(BG_CARD))
                                        .cursor_pointer()
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.reload_active_file(window, cx);
                                        }))
                                        .child("重载"),
                                )
                            })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_color(c(TEXT_MUTED))
                    .when(ln > 0, |d| {
                        d.child(
                            div()
                                .id("code-status-pos")
                                .cursor_pointer()
                                .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_goto_line_popup(window, cx);
                                }))
                                .child(format!("Ln {ln}, Col {col}")),
                        )
                    })
                    .child("UTF-8")
                    .child("LF")
                    .child(div().text_color(c(TEXT_SECONDARY)).child(lang_label))
                    .when(active_buf.is_some(), |d| {
                        d.child(if readonly { "只读" } else { "可编辑" })
                    })
                    .when_some(self.git.active_snapshot(), |d, snap| {
                        d.child(
                            div()
                                .id("code-status-git-branch")
                                .cursor_pointer()
                                .hover(|s| s.text_color(c(TEXT_PRIMARY)))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_git_branches_modal(window, cx);
                                }))
                                .child(icon(IconName::GitBranch, 11.0).text_color(c(ACCENT_BLUE)))
                                .child(snap.branch.display_name()),
                        )
                    }),
            )
    }

    fn render_overlay(
        &self,
        overlay: CodeOverlay,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // IDEA New UI Project Switcher anchored right beneath `[F] project ⌄`
        if matches!(overlay, CodeOverlay::WorkspaceSwitcher) {
            return div()
                .id("code-ws-switcher-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_start()
                .pt(px(38.0))
                .pl(px(10.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.render_workspace_switcher_popover(cx)),
                )
                .into_any_element();
        }

        // IDEA New UI Git Branches widget opens anchored right below the top branch pill
        // with exact 1:1 width alignment (`pl = 10px padding + 240px project + 8px gap = 258px`).
        if matches!(overlay, CodeOverlay::GitBranches) {
            return div()
                .id("code-git-branches-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_start()
                .pt(px(38.0))
                .pl(px(10.0 + CODE_PROJECT_SWITCHER_WIDTH + 8.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.render_git_branches_modal(cx)),
                )
                .into_any_element();
        }

        // IDEA New UI Run Configurations dropdown anchored directly beneath the Run Widget pill
        // with exact 1:1 width alignment.
        if matches!(overlay, CodeOverlay::RunConfigurations) {
            let run_pr = if !self.git.repos.is_empty() {
                170.0
            } else {
                105.0
            };
            return div()
                .id("code-run-configs-backdrop")
                .absolute()
                .inset_0()
                .flex()
                .items_start()
                .justify_end()
                .pt(px(38.0))
                .pr(px(run_pr))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .child(
                    div()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(self.render_run_configurations_popover(cx)),
                )
                .into_any_element();
        }

        let dialog = match overlay {
            CodeOverlay::WorkspaceSwitcher
            | CodeOverlay::GitBranches
            | CodeOverlay::RunConfigurations => unreachable!(),
            CodeOverlay::AddWorkspace => self.render_add_workspace_modal(cx).into_any_element(),
            CodeOverlay::SearchEverywhere => {
                self.render_search_everywhere_modal(cx).into_any_element()
            }
            CodeOverlay::RecentFiles => self.render_recent_files_modal(cx).into_any_element(),
            CodeOverlay::GoToLine => self.render_goto_line_modal(cx).into_any_element(),
            CodeOverlay::BuildSettings => self.render_build_settings_modal(cx).into_any_element(),
            CodeOverlay::EditRunConfig => self.render_edit_run_config_modal(cx).into_any_element(),
            CodeOverlay::Locations { title, items } => self
                .render_locations_modal(title, items, cx)
                .into_any_element(),
        };

        modal_backdrop("code-overlay-backdrop")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.close_overlay(window, cx);
                }),
            )
            .child(
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(dialog),
            )
            .into_any_element()
    }

    fn render_workspace_switcher_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = self.store.disambiguated_workspace_labels();
        let active_id = self.store.active_workspace_id.clone();

        div()
            .w(px(CODE_PROJECT_SWITCHER_WIDTH))
            .max_h(px(420.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .py_1p5()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_size(fs(11.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_MUTED))
                    .child("已打开的工作空间"),
            )
            .child(
                div()
                    .id("code-ws-switcher-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_1()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(self.store.workspaces.iter().map(|ws| {
                        let ws_id = ws.id.clone();
                        let ws_id_close = ws.id.clone();
                        let label = labels
                            .get(&ws.id)
                            .cloned()
                            .unwrap_or_else(|| ws.name.clone());
                        let is_active = active_id.as_deref() == Some(ws.id.as_str());
                        let (initial, badge_bg) = project_badge_style(&label);
                        div()
                            .id(SharedString::from(format!("code-ws-item-{}", ws.id)))
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if is_active { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_overlay(window, cx);
                                this.select_workspace(ws_id.clone(), window, cx);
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
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded(px(4.0))
                                            .flex_shrink_0()
                                            .bg(c(badge_bg))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(fs(11.0))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(c(0x1E1F22))
                                            .child(initial),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(fs(12.0))
                                                    .font_weight(if is_active {
                                                        gpui::FontWeight::SEMIBOLD
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(label),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format_workspace_display_path(
                                                        &ws.root_path,
                                                    )),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(is_active, |r| {
                                        r.child(
                                            icon(IconName::Check, 12.5).text_color(c(ACCENT_BLUE)),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "code-ws-close-{}",
                                                ws.id
                                            )))
                                            .w(px(18.0))
                                            .h(px(18.0))
                                            .rounded_sm()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| {
                                                s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED))
                                            })
                                            .tooltip(tip("关闭该工作空间"))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.close_workspace(&ws_id_close, window, cx);
                                            }))
                                            .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                                    ),
                            )
                    })),
            )
            .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
            .child(
                div()
                    .id("code-add-workspace-btn")
                    .mx_1()
                    .px_2p5()
                    .h(px(30.0))
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_PRIMARY))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_add_workspace_modal(window, cx);
                    }))
                    .child(icon(IconName::Plus, 13.0).text_color(c(ACCENT_BLUE)))
                    .child("打开工作空间..."),
            )
    }

    fn render_add_workspace_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(ModalSize::Lg.width_px()))
            .rounded_lg()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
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
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("打开代码工作空间"),
                    )
                    .child(
                        div()
                            .id("code-modal-close")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            }))
                            .child(icon(IconName::X, 13.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(!self.wsl_distros.is_empty(), |d| {
                        let is_local = !self.browse_env.is_wsl();
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("执行环境"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .id("code-ws-env-local")
                                                .h(px(28.0))
                                                .px_2p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(if is_local {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CHROME)
                                                })
                                                .border_1()
                                                .border_color(if is_local {
                                                    c(TEXT_MUTED)
                                                } else {
                                                    c(BORDER_SUBTLE)
                                                })
                                                .hover(|s| s.bg(c(BG_CARD)))
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_xs()
                                                .text_color(if is_local {
                                                    c(TEXT_PRIMARY)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                })
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.browse_local_home(window, cx);
                                                }))
                                                .child("本机 (Local)")
                                                .when(is_local, |d| {
                                                    d.child(
                                                        icon(IconName::Check, 11.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    )
                                                }),
                                        )
                                        .children(self.wsl_distros.iter().map(|distro| {
                                            let active = matches!(
                                                &self.browse_env,
                                                ExecutionEnv::Wsl { distro: d } if d == distro
                                            );
                                            let distro_click = distro.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-ws-env-wsl-{distro}"
                                                )))
                                                .h(px(28.0))
                                                .px_2p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(if active {
                                                    c(BG_ACTIVE)
                                                } else {
                                                    c(BG_CHROME)
                                                })
                                                .border_1()
                                                .border_color(if active {
                                                    c(TEXT_MUTED)
                                                } else {
                                                    c(BORDER_SUBTLE)
                                                })
                                                .hover(|s| s.bg(c(BG_CARD)))
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .text_xs()
                                                .text_color(if active {
                                                    c(TEXT_PRIMARY)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.browse_wsl_distro(
                                                        distro_click.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(format!("WSL: {distro}"))
                                                .when(active, |d| {
                                                    d.child(
                                                        icon(IconName::Check, 11.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    )
                                                })
                                        })),
                                ),
                        )
                    })
                    .child(
                        div()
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
                                            .text_xs()
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("工作空间目录路径（支持单仓库或多仓库目录）"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .id("code-browse-parent")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("返回上级目录"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_parent(window, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::ArrowUp, 13.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("code-browse-home")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip("跳转到主目录"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.browse_current_home(window, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::House, 13.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id("code-browse-toggle-hidden")
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded_sm()
                                                    .bg(if self.browse_show_hidden {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_PANEL)
                                                    })
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .tooltip(tip(if self.browse_show_hidden {
                                                        "隐藏 . 开头目录"
                                                    } else {
                                                        "显示隐藏目录"
                                                    }))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_browse_hidden(cx);
                                                    }))
                                                    .child(
                                                        icon(
                                                            if self.browse_show_hidden {
                                                                IconName::Eye
                                                            } else {
                                                                IconName::EyeOff
                                                            },
                                                            13.0,
                                                        )
                                                        .text_color(if self.browse_show_hidden {
                                                            c(TEXT_PRIMARY)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        }),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(form_input(
                                &self.workspace_path_input,
                                self.overlay_error.is_some(),
                            ))
                            .when_some(self.overlay_error.as_ref(), |d, err| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(c(ACCENT_RED))
                                        .child(err.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .rounded_md()
                            .bg(c(BG_CANVAS))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(256.0))
                                    .id("code-browse-list")
                                    .overflow_y_scroll()
                                    .p_1p5()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .when(self.browse_entries.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .flex_1()
                                                .h(px(220.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_xs()
                                                .text_color(c(TEXT_MUTED))
                                                .child(if self.browse_loading {
                                                    "正在读取目录…"
                                                } else {
                                                    "当前路径下无可进入的子目录"
                                                }),
                                        )
                                    })
                                    .children(self.browse_entries.iter().enumerate().map(
                                        |(ix, item)| {
                                            let path_enter = item.path.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-browse-item-{ix}"
                                                )))
                                                .h(px(30.0))
                                                .flex_shrink_0()
                                                .px_2p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_CARD)))
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .text_xs()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.browse_into(
                                                        path_enter.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            icon(
                                                                if item.is_git_repo {
                                                                    IconName::FolderGit2
                                                                } else {
                                                                    IconName::Folder
                                                                },
                                                                13.0,
                                                            )
                                                            .text_color(if item.is_git_repo {
                                                                c(ACCENT_BLUE)
                                                            } else {
                                                                c(TEXT_MUTED)
                                                            }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(item.name.clone()),
                                                        ),
                                                )
                                                .when(item.is_git_repo, |d| {
                                                    d.child(
                                                        div()
                                                            .px_1p5()
                                                            .py(px(1.0))
                                                            .rounded_sm()
                                                            .bg(c(ACCENT_BLUE_BG))
                                                            .text_size(crate::theme::fs(10.0))
                                                            .text_color(c(ACCENT_BLUE))
                                                            .child("Git"),
                                                    )
                                                })
                                        },
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_3()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("code-ws-cancel")
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            })),
                    )
                    .child(
                        action_button("code-ws-confirm")
                            .primary()
                            .label("打开工作空间")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_add_workspace(window, cx);
                            })),
                    ),
            )
    }

    fn render_search_everywhere_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tab = self.search_tab;
        let query_empty = self.search_input.read(cx).value().trim().is_empty();
        let selected = self.search_selection.clamped(self.search_results.len());

        div()
            .w(px(ModalSize::Lg.width_px()))
            .max_h(px(520.0))
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .rounded(px(10.0))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // IDEA Search Everywhere tab strip
            .child(
                div()
                    .px_3()
                    .pt_2p5()
                    .pb_2()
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
                            .gap_1()
                            .children(SearchEverywhereTab::ALL.into_iter().map(|tab| {
                                let is_cur = active_tab == tab;
                                div()
                                    .id(SharedString::from(format!("code-se-tab-{tab:?}")))
                                    .h(px(24.0))
                                    .px_2p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if is_cur { c(BG_ACTIVE) } else { c(BG_PANEL) })
                                    .border_b_2()
                                    .border_color(if is_cur {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(BG_PANEL)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .font_weight(if is_cur {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if is_cur {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.switch_search_everywhere_tab(tab, window, cx);
                                    }))
                                    .child(tab.label())
                            })),
                    ),
            )
            // Search input bar
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(form_input(&self.search_input, false)),
            )
            // Results list
            .child(
                div()
                    .flex_1()
                    .min_h(px(220.0))
                    .max_h(px(360.0))
                    .id("code-se-results-scroll")
                    .track_scroll(self.search_selection.scroll_handle())
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .when(self.search_loading, |d| {
                        d.child(
                            div()
                                .py_6()
                                .text_center()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("搜索中..."),
                        )
                    })
                    .when(!self.search_loading && self.search_results.is_empty(), |d| {
                        d.child(
                            div()
                                .py_8()
                                .text_center()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child(if query_empty {
                                    match active_tab {
                                        SearchEverywhereTab::Symbols => {
                                            "输入类名、方法名或函数名开始检索符号"
                                        }
                                        SearchEverywhereTab::Endpoints => {
                                            "当前工作空间未扫描到 Spring / FastAPI / Flask / Go HTTP 接口"
                                        }
                                        SearchEverywhereTab::Text => {
                                            "输入关键字执行工作空间全文检索"
                                        }
                                        _ => "输入文件名、接口路径（如 /api/）或符号名开始搜索",
                                    }
                                } else {
                                    "未找到匹配项（索引仍在初始化时请稍候片刻重试）"
                                }),
                        )
                    })
                    .when(!self.search_loading, |d| {
                        d.children(self.search_results.iter().enumerate().map(|(ix, item)| {
                            let is_sel = ix == selected;
                            let path_open = item.path.clone();
                            let target_pos = item.line.map(|l| (l, item.col.unwrap_or(0)));
                            let leading_icon = match item.kind {
                                SearchResultKind::File => {
                                    render_file_icon(&item.title, item.title.starts_with('.'))
                                }
                                SearchResultKind::Symbol => {
                                    badge_glyph("S", 0x223859, TREE_FILE_JVM, true)
                                }
                                SearchResultKind::Endpoint(method) => {
                                    render_http_method_badge(method)
                                }
                                SearchResultKind::TextMatch => icon(IconName::Search, 12.5)
                                    .text_color(c(ACCENT_AMBER))
                                    .into_any_element(),
                            };

                            div()
                                .id(SharedString::from(format!("code-se-row-{ix}")))
                                .h(px(30.0))
                                .flex_shrink_0()
                                .px_2p5()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(if is_sel {
                                    c(TREE_ROW_SELECTED_BG)
                                } else {
                                    c(BG_PANEL)
                                })
                                .hover(|s| {
                                    s.bg(if is_sel {
                                        c(TREE_ROW_SELECTED_BG)
                                    } else {
                                        c(BG_HOVER)
                                    })
                                })
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .text_xs()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.overlay = None;
                                    this.open_file(
                                        path_open.clone(),
                                        this.active_pane,
                                        target_pos,
                                        true,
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
                                        .gap_2()
                                        .child(leading_icon)
                                        .child(
                                            div()
                                                .text_color(c(TEXT_PRIMARY))
                                                .truncate()
                                                .child(item.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .truncate()
                                                .child(item.subtitle.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .bg(c(BG_CARD))
                                        .text_size(crate::theme::fs(10.0))
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(item.badge.clone()),
                                )
                        }))
                    }),
            )
    }

    fn render_recent_files_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.filtered_recent_files(cx);
        let ws_root = self.active_workspace().map(|w| w.root());
        let selected_idx = self.recent_selection.clamped(items.len());

        div()
            .w(px(ModalSize::Md.width_px()))
            .rounded_lg()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .p_3()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_xs()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("最近打开的文件"),
                            ),
                    )
                    .child(form_input(&self.recent_filter_input, false)),
            )
            .child(
                div()
                    .h(px(300.0))
                    .id("code-recent-list")
                    .track_scroll(self.recent_selection.scroll_handle())
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .when(items.is_empty(), |d| {
                        d.child(
                            div()
                                .p_4()
                                .text_xs()
                                .text_color(c(TEXT_MUTED))
                                .child("暂无匹配的最近打开文件。"),
                        )
                    })
                    .children(items.into_iter().enumerate().map(|(ix, path)| {
                        let is_selected = ix == selected_idx;
                        let name = file_name_of(&path);
                        let rel = ws_root
                            .as_ref()
                            .and_then(|r| path.strip_prefix(r).ok())
                            .and_then(|p| p.parent())
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let click_path = path.clone();

                        div()
                            .id(SharedString::from(format!("code-recent-row-{ix}")))
                            .h(px(30.0))
                            .flex_shrink_0()
                            .px_2p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if is_selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.overlay = None;
                                this.open_file(
                                    click_path.clone(),
                                    this.active_pane,
                                    None,
                                    true,
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        icon(file_icon_for(&name), 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(div().text_color(c(TEXT_PRIMARY)).child(name)),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(rel),
                            )
                    })),
            )
    }

    fn render_goto_line_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(ModalSize::Sm.width_px()))
            .rounded_lg()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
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
                    .child("跳转到行:列"),
            )
            .child(form_input(
                &self.goto_line_input,
                self.overlay_error.is_some(),
            ))
            .when_some(self.overlay_error.as_ref(), |d, err| {
                d.child(div().text_xs().text_color(c(ACCENT_RED)).child(err.clone()))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        action_button("code-goto-cancel")
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            })),
                    )
                    .child(
                        action_button("code-goto-confirm")
                            .primary()
                            .label("跳转")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_goto_line(window, cx);
                            })),
                    ),
            )
    }

    fn render_locations_modal(
        &self,
        title: String,
        items: Vec<NavCandidate>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ws_root = self.active_workspace().map(|w| w.root());
        let selected_idx = self.nav_selection.clamped(items.len());

        div()
            .w(px(ModalSize::Md.width_px()))
            .rounded_lg()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    ),
            )
            .child(
                div()
                    .max_h(px(320.0))
                    .id("code-nav-locations-list")
                    .track_scroll(self.nav_selection.scroll_handle())
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(items.into_iter().enumerate().map(|(ix, cand)| {
                        let is_selected = ix == selected_idx;
                        let path_buf = PathBuf::from(cand.location.path.as_os_str());
                        let line_1 = cand.location.range.start.line + 1;
                        let name = cand
                            .location
                            .uri
                            .as_deref()
                            .and_then(|u| u.rsplit('/').next())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| file_name_of(&path_buf));
                        let rel = cand
                            .location
                            .uri
                            .clone()
                            .unwrap_or_else(|| {
                                ws_root
                                    .as_ref()
                                    .and_then(|r| path_buf.strip_prefix(r).ok())
                                    .map(|p| p.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| path_buf.to_string_lossy().into_owned())
                            });

                        div()
                            .id(SharedString::from(format!("code-nav-loc-{ix}")))
                            .h(px(30.0))
                            .flex_shrink_0()
                            .px_2p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if is_selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .text_xs()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.overlay = None;
                                this.open_location(
                                    &cand.location,
                                    cand.subproject.clone(),
                                    window,
                                    cx,
                                );
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .child(
                                        icon(file_icon_for(&name), 13.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(
                                        div()
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("{name}:{line_1}")),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::fs(11.0))
                                    .text_color(c(TEXT_MUTED))
                                    .truncate()
                                    .child(rel),
                            )
                    })),
            )
    }
}

fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "mdx"))
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn render_dir_icon(role: TreeDirRole, expanded: bool, row_bg: gpui::Hsla) -> gpui::AnyElement {
    let base_icon = if expanded {
        IconName::FolderOpen
    } else {
        IconName::Folder
    };
    let color = match role {
        TreeDirRole::Normal => c(TREE_DIR_NORMAL),
        TreeDirRole::Module => c(TREE_DIR_MODULE),
        TreeDirRole::SourceRoot => c(TREE_DIR_SOURCE_ROOT),
        TreeDirRole::TestSourceRoot => c(TREE_DIR_TEST_ROOT),
        TreeDirRole::ResourcesRoot => c(TREE_DIR_RESOURCES_ROOT),
        TreeDirRole::Excluded => c(TREE_DIR_EXCLUDED),
    };
    let badge_color = match role {
        TreeDirRole::Module => Some(c(TREE_DIR_MODULE_BADGE)),
        TreeDirRole::ResourcesRoot => Some(c(TREE_DIR_RESOURCES_BADGE)),
        _ => None,
    };

    div()
        .relative()
        .w(px(15.0))
        .h(px(15.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(icon(base_icon, 13.5).text_color(color))
        .when_some(badge_color, |d, badge| {
            d.child(
                div()
                    .absolute()
                    .bottom(px(0.5))
                    .right(px(0.5))
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(1.5))
                    .bg(row_bg)
                    .border_1()
                    .border_color(badge),
            )
        })
        .into_any_element()
}

fn render_http_method_badge(method: HttpMethod) -> gpui::AnyElement {
    let (bg, fg) = match method {
        HttpMethod::Get => (0x1B3326, ACCENT_GREEN),
        HttpMethod::Post => (ACCENT_BLUE_BG, ACCENT_BLUE),
        HttpMethod::Put => (ACCENT_AMBER_BG, ACCENT_AMBER),
        HttpMethod::Delete => (ACCENT_RED_BG, ACCENT_RED),
        HttpMethod::Patch => (0x2D2244, 0xC084FC),
        HttpMethod::Head | HttpMethod::Options | HttpMethod::Any => (BG_CARD, TEXT_SECONDARY),
    };
    div()
        .min_w(px(38.0))
        .h(px(17.0))
        .px_1()
        .flex_shrink_0()
        .rounded(px(3.0))
        .bg(c(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::theme::fs(9.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c(fg))
        .child(method.as_str())
        .into_any_element()
}

fn badge_glyph(text: &'static str, bg: u32, fg: u32, round: bool) -> gpui::AnyElement {
    div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .when(round, |d| d.rounded_full())
        .when(!round, |d| d.rounded(px(3.0)))
        .bg(c(bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(crate::theme::fs(8.5))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(c(fg))
        .child(text)
        .into_any_element()
}

fn render_file_icon(name: &str, is_dotfile: bool) -> gpui::AnyElement {
    let lower = name.to_ascii_lowercase();
    if lower == "pom.xml" {
        return div()
            .w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_size(crate::theme::fs(12.0))
            .font_weight(gpui::FontWeight::BOLD)
            .italic()
            .text_color(c(TREE_FILE_MAVEN))
            .child("m")
            .into_any_element();
    }
    if (lower.starts_with("application") || lower.starts_with("bootstrap"))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".properties"))
    {
        return badge_glyph("S", 0x1F3A26, TREE_FILE_SPRING_CONFIG, true);
    }
    if lower == "dockerfile" || lower.starts_with("dockerfile.") {
        return badge_glyph("D", 0x1B314E, TREE_FILE_GO, false);
    }
    if lower == ".gitignore" || lower == ".dockerignore" {
        return badge_glyph("/", 0x2A2D33, TEXT_MUTED, true);
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "java" => badge_glyph("C", 0x223859, TREE_FILE_JVM, true),
        "kt" | "kts" => badge_glyph("K", 0x352548, TREE_FILE_DATA, true),
        "go" => badge_glyph("Go", 0x1B3540, TREE_FILE_GO, false),
        "rs" => badge_glyph("Rs", 0x3F271E, TREE_FILE_RUST, false),
        "ts" | "tsx" => badge_glyph("TS", 0x1E3354, TREE_FILE_JS_TS, false),
        "js" | "jsx" => badge_glyph("JS", 0x3D351E, ACCENT_AMBER, false),
        "py" => badge_glyph("Py", 0x1E344D, TREE_FILE_PYTHON, false),
        "sh" | "bash" | "zsh" => icon(IconName::Terminal, 13.0)
            .text_color(c(TREE_FILE_SPRING_CONFIG))
            .into_any_element(),
        "xml" | "html" | "htm" => icon(IconName::Code, 13.0)
            .text_color(c(TREE_FILE_MARKUP))
            .into_any_element(),
        "json" => icon(IconName::Braces, 13.0)
            .text_color(c(ACCENT_AMBER))
            .into_any_element(),
        "yml" | "yaml" | "toml" | "properties" => icon(IconName::FileCode, 13.0)
            .text_color(c(TREE_FILE_DATA))
            .into_any_element(),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => icon(IconName::Image, 13.0)
            .text_color(c(TREE_FILE_IMAGE))
            .into_any_element(),
        "md" => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_FILE_PYTHON))
            .into_any_element(),
        _ if is_dotfile => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_TEXT_DOTFILE))
            .into_any_element(),
        _ => icon(IconName::FileText, 13.0)
            .text_color(c(TREE_FILE_TEXT))
            .into_any_element(),
    }
}

fn file_icon_and_color(name: &str, is_dotfile: bool) -> (IconName, u32) {
    let lower = name.to_ascii_lowercase();
    if lower == "pom.xml" {
        return (IconName::FileCode, TREE_FILE_MAVEN);
    }
    if (lower.starts_with("application") || lower.starts_with("bootstrap"))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".properties"))
    {
        return (IconName::FileCode, TREE_FILE_SPRING_CONFIG);
    }
    let ext = Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    match ext {
        "java" | "kt" | "kts" => (IconName::FileCode, TREE_FILE_JVM),
        "xml" | "html" | "htm" => (IconName::Code, TREE_FILE_MARKUP),
        "go" => (IconName::FileCode, TREE_FILE_GO),
        "rs" => (IconName::FileCode, TREE_FILE_RUST),
        "ts" | "tsx" | "js" | "jsx" | "vue" => (IconName::FileCode, TREE_FILE_JS_TS),
        "py" => (IconName::FileCode, TREE_FILE_PYTHON),
        "yml" | "yaml" | "json" | "toml" | "properties" => (IconName::FileCode, TREE_FILE_DATA),
        "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => (IconName::Image, TREE_FILE_IMAGE),
        "md" | "txt" | "sql" | "sh" => (IconName::FileText, TREE_FILE_TEXT),
        _ if is_dotfile => (IconName::FileText, TEXT_MUTED),
        _ => (IconName::FileText, TREE_FILE_TEXT),
    }
}

fn file_icon_for(name: &str) -> IconName {
    file_icon_and_color(name, name.starts_with('.')).0
}

fn disambiguate_tab_names(tabs: &[PathBuf], ws_root: Option<PathBuf>) -> HashMap<PathBuf, String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for p in tabs {
        *counts.entry(file_name_of(p)).or_default() += 1;
    }
    let mut out = HashMap::with_capacity(tabs.len());
    for p in tabs {
        let base = file_name_of(p);
        let label = if counts.get(&base).copied().unwrap_or(0) > 1 {
            let ctx = ws_root
                .as_ref()
                .and_then(|root| p.strip_prefix(root).ok())
                .and_then(|rel| rel.components().next())
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .or_else(|| {
                    p.parent()
                        .and_then(|d| d.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                });
            match ctx {
                Some(prefix) if prefix != base => format!("{base} · {prefix}"),
                _ => base,
            }
        } else {
            base
        };
        out.insert(p.clone(), label);
    }
    out
}

/// IDEA New UI project monogram badge: uppercase first letter + deterministic muted color.
fn project_badge_style(name: &str) -> (String, u32) {
    const PALETTE: &[u32] = &[
        0xD4A847, // IDEA warm amber
        0x5B93E8, // blue
        0x6AB078, // sage green
        0x9B7AE0, // lavender
        0x4EB0B8, // teal
        0xD9786C, // coral
    ];
    let first = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "P".to_owned());
    let hash = name
        .bytes()
        .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
    (first, PALETTE[hash % PALETTE.len()])
}

/// Formats a stored workspace root path cleanly for display, turning Windows WSL UNC paths
/// (`\\?\UNC\wsl.localhost\Ubuntu-24.04\home\...`) into readable `Ubuntu-24.04 · /home/...`.
fn format_workspace_display_path(raw: &str) -> String {
    match aio_platform::env::detect_wsl_env_from_host_path(Path::new(raw)) {
        ExecutionEnv::Wsl { distro } => {
            let posix = aio_platform::env::map_host_to_wsl_path(&distro, raw);
            format!("{distro} · {posix}")
        }
        ExecutionEnv::Local => raw.strip_prefix(r"\\?\").unwrap_or(raw).to_owned(),
    }
}
