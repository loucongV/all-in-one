//! GPUI rendering for `CodeWorkbenchView` following `docs/UI-SYSTEM.md`.

use std::path::Path;

use aio_code::TreeDirRole;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, hsla, point, px, uniform_list,
};
use gpui_base::input::{GutterColumn, InputHitArea};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Editor, EditorState};
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::popover::Popover;
use gpui_component::text::TextView;

use super::build::CODE_RIGHT_RAIL_WIDTH;
use super::git::{CodeSideTool, GitRemoteOp};
use super::icons::{
    disambiguate_tab_names, file_name_of, is_markdown_path, project_badge_style, render_dir_icon,
    render_file_icon,
};
use super::git::branches_modal::CODE_BRANCH_TRIGGER_WIDTH;
use super::{
    CodeAgentSessionOption, CodeAgentSplitProps, CodeOverlay, CodePanelResize,
    CodePanelResizeTarget, CodeWorkbenchEvent, CodeWorkbenchView, CopyPathKind, EditorPane,
    MarkdownViewMode, SearchEverywhereTab, SplitDirection,
};
use crate::views::workspace_sidebar::SidebarLayout;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    CODE_TOOL_RAIL_WIDTH, EDITOR_BG, IconName, STATUSBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, TREE_BG, TREE_DIR_NORMAL, TREE_INDENT_GUIDE, TREE_ROW_EXCLUDED_BG,
    TREE_ROW_EXCLUDED_HOVER_BG, TREE_ROW_HOVER_BG, TREE_ROW_SELECTED_BG, TREE_TEXT_DOTFILE,
    TREE_TEXT_EXCLUDED, TREE_TEXT_MODULE, TREE_TEXT_NORMAL, action_button, c, fs, icon,
    status_color, tip,
};

pub(super) const CODE_PROJECT_SWITCHER_WIDTH: f32 = 320.0;

impl CodeWorkbenchView {
    pub fn render_workbench(
        &mut self,
        sidebar: Option<SidebarLayout>,
        agent_split: CodeAgentSplitProps<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let CodeAgentSplitProps {
            is_open: agent_split_open,
            is_running: agent_running,
            sessions: agent_sessions,
            split_pane: agent_split_pane,
        } = agent_split;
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
                                        agent_sessions,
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
                                        .child(self.render_editor_pane(
                                            EditorPane::Split,
                                            true,
                                            agent_sessions,
                                            cx,
                                        ))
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
                    .when_some(agent_split_pane, |d, split_el| d.child(split_el))
                    .child(self.render_code_right_tool_rail(agent_split_open, agent_running, cx)),
            )
            .child(self.render_status_bar(cx))
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
    }

    pub(super) fn render_panel_resize_handle(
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

    fn render_code_right_tool_rail(
        &self,
        agent_split_open: bool,
        agent_running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
                            .id("code-right-rail-agent")
                            .relative()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded_lg()
                            .cursor_pointer()
                            .bg(if agent_split_open {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if agent_split_open {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_HOVER)
                                })
                            })
                            .tooltip(tip("AI Agent 对话分屏 (Alt+7 / Ctrl+L 引用代码)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(CodeWorkbenchEvent::ToggleAgentSplit);
                            }))
                            .child(icon(IconName::Sparkles, 16.5).text_color(
                                if agent_split_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .when(agent_running, |d| {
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
                    )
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
            .overflow_hidden()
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
                // Both pills shrink fluidly on narrow/split layouts so the right-side Agent pane is never pushed off-screen.
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("code-project-switcher-pill")
                            .flex_1()
                            .min_w(px(76.0))
                            .max_w(px(CODE_PROJECT_SWITCHER_WIDTH))
                            .h(px(26.0))
                            .px_2()
                            .rounded_md()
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
                                .flex_1()
                                .min_w(px(72.0))
                                .max_w(px(CODE_BRANCH_TRIGGER_WIDTH))
                                .h(px(26.0))
                                .px_2()
                                .rounded_md()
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
            // Right: Quick VCS (Pull / Push) + Search Everywhere + Build Tools Settings
            .child({
                let git_busy = self.git.in_flight_op.is_some();
                let has_git = !self.git.repos.is_empty();

                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_shrink_0()
                    .when(has_git, |bar| {
                        bar.child(
                            div()
                                .id("code-vcs-pull-btn")
                                .w(px(24.0))
                                .h(px(24.0))
                                .rounded_md()
                                .when(!git_busy, |b| {
                                    b.cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git_remote_op(GitRemoteOp::Pull, cx);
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
                                            this.git_remote_op(GitRemoteOp::Push, cx);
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
                        .child(div().w(px(1.0)).h(px(14.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                    })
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
        agent_sessions: &[CodeAgentSessionOption],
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
        let tab_scroll = self.tab_scroll_handle(pane).clone();
        let tab_scroll_wheel = tab_scroll.clone();
        let overflow_popover = self.render_tab_overflow_popover(pane, tabs, &tab_labels, cx);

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
                    // File tab bar (32px): horizontally scrollable strip (supports normal mouse wheel)
                    // + permanently pinned right-edge `⌄` popover listing all open tabs.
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
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(
                            div()
                                .id(SharedString::from(format!("code-tab-bar-{pane:?}")))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .px_1p5()
                                .overflow_x_scroll()
                                .track_scroll(&tab_scroll)
                                .on_scroll(move |ev: &gpui::ScrollEvent, _, cx| {
                                    let delta = ev.delta.pixel_delta(px(28.0));
                                    let step = if delta.x != px(0.0) { delta.x } else { delta.y };
                                    if step == px(0.0) {
                                        return;
                                    }
                                    let max_x = tab_scroll_wheel.max_offset().x;
                                    if max_x <= px(0.0) {
                                        return;
                                    }
                                    let cur = tab_scroll_wheel.offset();
                                    let next_x = (cur.x + step).clamp(-max_x, px(0.0));
                                    if next_x != cur.x {
                                        tab_scroll_wheel.set_offset(point(next_x, cur.y));
                                        cx.stop_propagation();
                                    }
                                })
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
                                .child(
                                    div()
                                        .max_w(px(190.0))
                                        .truncate()
                                        .child(label),
                                )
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
                                    let p_quote = menu_path.clone();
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
                                    let v_quote = tab_view.clone();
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
                                    .item(
                                        PopupMenuItem::new("引用到 Agent 对话 (Ctrl+L)")
                                            .icon(IconName::Sparkles)
                                            .on_click(move |_, _, cx| {
                                                let _ = v_quote.update(cx, |this, cx| {
                                                    this.quote_file_to_agent(
                                                        Some(p_quote.clone()),
                                                        cx,
                                                    );
                                                });
                                            }),
                                    )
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
                        .child(
                            div()
                                .flex_shrink_0()
                                .h_full()
                                .px_1()
                                .border_l_1()
                                .border_color(c(BORDER_SUBTLE))
                                .bg(c(BG_CHROME))
                                .flex()
                                .items_center()
                                .child(overflow_popover),
                        ),
                )
                .when_some(active_path, |d, path| {
                    let breadcrumb = self.render_breadcrumb(&path, pane, agent_sessions, cx);
                    let content_el = self.buffers.get(&path).map(|buf| {
                        let is_md = is_markdown_path(&path);
                        let md_mode = if is_md {
                            self.markdown_mode_for(&path)
                        } else {
                            MarkdownViewMode::Source
                        };

                        let editor_path = path.clone();
                        let hovering_gutter_icon = self
                            .hovered_gutter_nav
                            .as_ref()
                            .is_some_and(|(p, _)| p == &path);
                        let selection_pill_pos = if !self.editor_dragging_selection {
                            selection_toolbar_position(buf.editor.read(cx))
                        } else {
                            None
                        };
                        let sel_chip_label = selection_pill_pos.and_then(|_| {
                            self.extract_code_snippet_for_path(&path, cx)
                                .map(|s| s.chip_label())
                        });
                        let make_editor = |cx: &mut Context<Self>| {
                            let click_path = editor_path.clone();
                            let ctrl_click_path = editor_path.clone();
                            let move_path = editor_path.clone();
                            let menu_path = editor_path.clone();
                            let menu_editor = buf.editor.clone();
                            let menu_readonly = buf.readonly;
                            let menu_view = cx.entity().downgrade();
                            div()
                                .id(SharedString::from(format!("code-editor-area-{pane:?}")))
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .h_full()
                                .bg(c(EDITOR_BG))
                                // Capture Ctrl+Left Click before `Editor` handles it so multi-target
                                // declarations/implementations/callers open the full IDEA popup.
                                .capture_any_mouse_down(cx.listener(
                                    move |this, ev: &MouseDownEvent, window, cx| {
                                        if ev.button == MouseButton::Left
                                            && (ev.modifiers.control || ev.modifiers.platform)
                                            && !ev.modifiers.alt
                                            && !ev.modifiers.shift
                                            && let Some(buf) = this.buffers.get(&ctrl_click_path)
                                            && let Some(hit) =
                                                buf.editor.read(cx).hit_test(ev.position)
                                            && let InputHitArea::Text { offset, .. } = hit.area
                                        {
                                            let text = buf.editor.read(cx).value();
                                            let (line, col) =
                                                byte_offset_to_utf16_line_col(text.as_ref(), offset);
                                            cx.stop_propagation();
                                            window.prevent_default();
                                            this.trigger_code_navigation_at(
                                                ctrl_click_path.clone(),
                                                line,
                                                col,
                                                super::lsp::CodeNavMode::DeclarationOrUsages,
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                ))
                                .on_mouse_move(cx.listener(
                                    move |this, ev: &gpui::MouseMoveEvent, _window, cx| {
                                        let dragging =
                                            ev.pressed_button == Some(MouseButton::Left);
                                        if this.editor_dragging_selection != dragging {
                                            this.editor_dragging_selection = dragging;
                                            cx.notify();
                                        }
                                        let hit = this
                                            .buffers
                                            .get(&move_path)
                                            .and_then(|b| b.editor.read(cx).hit_test(ev.position));
                                        let next = if let Some(hit) = hit
                                            && matches!(
                                                hit.area,
                                                InputHitArea::Gutter {
                                                    column: Some(GutterColumn::Icons),
                                                    ..
                                                }
                                            )
                                            && let Some(row) = hit.row
                                            && this
                                                .buffers
                                                .get(&move_path)
                                                .and_then(|b| {
                                                    b.gutter_nav_markers.read().ok().map(|m| {
                                                        m.iter().any(|mk| mk.line == row as u32)
                                                    })
                                                })
                                                .unwrap_or(false)
                                        {
                                            Some((move_path.clone(), row as u32))
                                        } else {
                                            None
                                        };
                                        if this.hovered_gutter_nav != next {
                                            this.hovered_gutter_nav = next;
                                            cx.notify();
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                                        if this.editor_dragging_selection {
                                            this.editor_dragging_selection = false;
                                            cx.notify();
                                        }
                                    }),
                                )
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
                                // Paint a non-blocking pointing-hand cursor over clickable gutter nav icons
                                // (`I↓` / `I↑`) after `Editor` so it overrides the default gutter arrow.
                                .when(hovering_gutter_icon, |d| {
                                    d.child(
                                        gpui::canvas(
                                            |bounds, window, _cx| {
                                                window.insert_hitbox(
                                                    bounds,
                                                    gpui::HitboxBehavior::Normal,
                                                )
                                            },
                                            |_bounds, hitbox, window, _cx| {
                                                window.set_cursor_style(
                                                    gpui::CursorStyle::PointingHand,
                                                    &hitbox,
                                                );
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                })
                                // Floating selection action bar anchored directly above selected code.
                                .when_some(selection_pill_pos, |d, (pill_x, pill_y)| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .left(px(pill_x))
                                            .top(px(pill_y))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .child(self.render_quote_session_popover(
                                                SharedString::from(format!(
                                                    "code-sel-quote-popover-{pane:?}"
                                                )),
                                                SharedString::from(format!(
                                                    "code-sel-quote-trigger-{pane:?}"
                                                )),
                                                editor_path.clone(),
                                                sel_chip_label.clone(),
                                                agent_sessions,
                                                false,
                                                cx,
                                            )),
                                    )
                                })
                                .context_menu(move |menu, window, cx| {
                                    build_code_area_context_menu(
                                        menu,
                                        menu_path.clone(),
                                        Some(menu_editor.clone()),
                                        menu_readonly,
                                        menu_view.clone(),
                                        window,
                                        cx,
                                    )
                                })
                        };

                        match md_mode {
                            MarkdownViewMode::Source => make_editor(cx).w_full().into_any_element(),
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
                                    .child(make_editor(cx))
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

    fn render_tab_overflow_popover(
        &self,
        pane: EditorPane,
        tabs: &[std::path::PathBuf],
        tab_labels: &std::collections::HashMap<std::path::PathBuf, String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active_path = self.active_file_in_pane(pane).cloned();
        let ws_root = self.active_workspace().map(|w| w.root());
        let weak_view = cx.entity().downgrade();
        let tab_count = tabs.len();
        let entries: Vec<(std::path::PathBuf, String, String, String, bool, bool)> = tabs
            .iter()
            .map(|p| {
                let buf = self.buffers.get(p);
                let label = buf
                    .and_then(|b| b.display_title.clone())
                    .or_else(|| tab_labels.get(p).cloned())
                    .unwrap_or_else(|| file_name_of(p));
                let raw_name = file_name_of(p);
                let rel = ws_root
                    .as_ref()
                    .and_then(|r| super::strip_workspace_prefix(p, r))
                    .unwrap_or_else(|| super::format_clean_host_path(p));
                let dirty = buf.is_some_and(|b| b.dirty);
                let is_active = active_path.as_ref() == Some(p);
                (p.clone(), label, raw_name, rel, dirty, is_active)
            })
            .collect();

        Popover::new(SharedString::from(format!("code-tab-overflow-{pane:?}")))
            .anchor(Anchor::TopRight)
            .appearance(false)
            .trigger(
                Button::new(SharedString::from(format!("code-tab-overflow-btn-{pane:?}")))
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(22.0))
                    .px_1p5()
                    .rounded_sm()
                    .tooltip("查看全部打开的标签页（也可在标签栏滚动鼠标滚轮）")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(format!("{tab_count}"))
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                div()
                    .w(px(290.0))
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.52),
                        offset: point(px(0.0), px(8.0)),
                        blur_radius: px(24.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_MUTED))
                            .child(format!("已打开标签页 ({tab_count})"))
                            .child("滚轮可横向滚动"),
                    )
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id(SharedString::from(format!("code-tab-overflow-list-{pane:?}")))
                            .max_h(px(340.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(entries.iter().enumerate().map(
                                |(ix, (path, label, raw_name, rel, dirty, is_active))| {
                                    let open_p = path.clone();
                                    let close_p = path.clone();
                                    let pop_open = pop.clone();
                                    let pop_close = pop.clone();
                                    let v_open = weak_view.clone();
                                    let v_close = weak_view.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-tab-overflow-item-{pane:?}-{ix}"
                                        )))
                                        .w_full()
                                        .px_2()
                                        .py_1p5()
                                        .rounded_lg()
                                        .cursor_pointer()
                                        .bg(if *is_active {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(BG_CARD)
                                        })
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .on_click(move |_, window, cx| {
                                            pop_open.update(cx, |st, cx| st.dismiss(window, cx));
                                            let _ = v_open.update(cx, |this, cx| {
                                                this.open_file(
                                                    open_p.clone(),
                                                    pane,
                                                    None,
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(render_file_icon(
                                                    raw_name,
                                                    raw_name.starts_with('.'),
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_xs()
                                                                        .font_weight(if *is_active {
                                                                            gpui::FontWeight::SEMIBOLD
                                                                        } else {
                                                                            gpui::FontWeight::NORMAL
                                                                        })
                                                                        .text_color(c(TEXT_PRIMARY))
                                                                        .child(label.clone()),
                                                                )
                                                                .when(*dirty, |d| {
                                                                    d.child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .w(px(5.0))
                                                                            .h(px(5.0))
                                                                            .rounded_full()
                                                                            .bg(c(ACCENT_AMBER)),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(fs(10.0))
                                                                .text_color(c(TEXT_MUTED))
                                                                .child(rel.clone()),
                                                        ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "code-tab-overflow-close-{pane:?}-{ix}"
                                                )))
                                                .flex_shrink_0()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_PANEL)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(move |_, window, cx| {
                                                    pop_close
                                                        .update(cx, |st, cx| st.dismiss(window, cx));
                                                    let _ = v_close.update(cx, |this, cx| {
                                                        this.close_tab(&close_p, pane, window, cx);
                                                    });
                                                })
                                                .child(
                                                    icon(IconName::X, 11.0)
                                                        .text_color(c(TEXT_MUTED)),
                                                ),
                                        )
                                },
                            )),
                    )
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
        let menu_view = view.clone();
        let menu_path = path.to_path_buf();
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
            .context_menu(move |menu, window, cx| {
                build_code_area_context_menu(
                    menu,
                    menu_path.clone(),
                    None,
                    true,
                    menu_view.clone(),
                    window,
                    cx,
                )
            })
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
        agent_sessions: &[CodeAgentSessionOption],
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
                    .and_then(|ws| super::strip_workspace_prefix(path, &ws.root()))
                    .map(|rel| rel.replace('/', " › "))
                    .unwrap_or_else(|| {
                        let clean = super::format_clean_host_path(path);
                        clean.replace(['\\', '/'], " › ")
                    })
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
        let quote_path = path.to_path_buf();
        let quote_popover = self.render_quote_session_popover(
            SharedString::from(format!("code-breadcrumb-quote-popover-{pane:?}")),
            SharedString::from(format!("code-breadcrumb-quote-{pane:?}")),
            quote_path,
            Some(file_name_of(path)),
            agent_sessions,
            true,
            cx,
        );

        div()
            .h(px(26.0))
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .bg(c(EDITOR_BG))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .px_2p5()
            .flex()
            .items_center()
            .justify_between()
            .gap_1p5()
            .child(
                div()
                    .flex_1()
                    .min_w(px(48.0))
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
                    .gap_1p5()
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
                    .child(quote_popover)
                    .when_some(subproject, |d, (lang, name)| {
                        d.child(
                            div()
                                .max_w(px(120.0))
                                .truncate()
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

    #[allow(clippy::too_many_arguments)]
    fn render_quote_session_popover(
        &self,
        popover_id: SharedString,
        trigger_id: SharedString,
        path: std::path::PathBuf,
        snippet_label: Option<String>,
        sessions: &[CodeAgentSessionOption],
        compact_breadcrumb: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak_view = cx.entity().downgrade();
        let (matching, others): (Vec<_>, Vec<_>) = sessions
            .iter()
            .cloned()
            .partition(|s| s.matches_workspace);
        let header_badge = snippet_label.unwrap_or_else(|| file_name_of(&path));
        let trigger_h = if compact_breadcrumb { 20.0 } else { 28.0 };

        Popover::new(popover_id)
            .anchor(Anchor::TopLeft)
            .appearance(false)
            .trigger(
                Button::new(trigger_id)
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(trigger_h))
                    .px(px(if compact_breadcrumb { 6.0 } else { 10.0 }))
                    .rounded(px(if compact_breadcrumb { 4.0 } else { 8.0 }))
                    .bg(if compact_breadcrumb {
                        c(BG_CARD)
                    } else {
                        c(BG_PANEL)
                    })
                    .border_1()
                    .border_color(if compact_breadcrumb {
                        c(BORDER_SUBTLE)
                    } else {
                        c(ACCENT_BLUE)
                    })
                    .when(!compact_breadcrumb, |b| {
                        b.shadow(vec![BoxShadow {
                            color: hsla(0.0, 0.0, 0.0, 0.55),
                            offset: point(px(0.0), px(6.0)),
                            blur_radius: px(16.0),
                            spread_radius: px(0.0),
                            inset: false,
                        }])
                    })
                    .tooltip("选择目标会话并引用当前代码片段 (Ctrl+L)")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(fs(if compact_breadcrumb { 10.5 } else { 11.5 }))
                            .font_weight(if compact_breadcrumb {
                                gpui::FontWeight::NORMAL
                            } else {
                                gpui::FontWeight::MEDIUM
                            })
                            .text_color(if compact_breadcrumb {
                                c(TEXT_SECONDARY)
                            } else {
                                c(TEXT_PRIMARY)
                            })
                            .child(
                                icon(
                                    IconName::Sparkles,
                                    if compact_breadcrumb { 11.0 } else { 12.5 },
                                )
                                .text_color(c(ACCENT_BLUE)),
                            )
                            .child("引用到会话")
                            .child(icon(IconName::ChevronDown, 11.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            .content(move |_, _, cx| {
                let pop = cx.entity();
                let render_group =
                    |group_label: &'static str, items: &[CodeAgentSessionOption]| {
                        let rows: Vec<_> = items
                            .iter()
                            .map(|sess| {
                                let pop_item = pop.clone();
                                let view_item = weak_view.clone();
                                let path_item = path.clone();
                                let sid = sess.id.clone();
                                let title = sess.title.clone();
                                let subtitle = if sess.project_name.is_empty() {
                                    sess.agent_name.to_string()
                                } else {
                                    format!("{} · {}", sess.project_name, sess.agent_name)
                                };
                                let is_active = sess.is_active;
                                let status = sess.status;
                                div()
                                    .id(SharedString::from(format!(
                                        "code-quote-pick-sess-{}",
                                        sess.id
                                    )))
                                    .w_full()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_lg()
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .on_click(move |_, window, cx| {
                                        pop_item.update(cx, |st, cx| {
                                            st.dismiss(window, cx);
                                        });
                                        let _ = view_item.update(cx, |view, cx| {
                                            view.quote_file_to_session(
                                                path_item.clone(),
                                                sid.clone(),
                                                cx,
                                            );
                                        });
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .w(px(7.0))
                                                    .h(px(7.0))
                                                    .rounded_full()
                                                    .bg(status_color(status)),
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
                                                            .text_xs()
                                                            .font_weight(if is_active {
                                                                gpui::FontWeight::SEMIBOLD
                                                            } else {
                                                                gpui::FontWeight::NORMAL
                                                            })
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(title),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .text_size(fs(10.0))
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(subtitle),
                                                    ),
                                            ),
                                    )
                                    .when(is_active, |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded_sm()
                                                .bg(c(ACCENT_BLUE_BG))
                                                .text_size(fs(9.5))
                                                .text_color(c(ACCENT_BLUE))
                                                .child("当前"),
                                        )
                                    })
                            })
                            .collect();

                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .px_2()
                                    .pt_1()
                                    .pb_0p5()
                                    .text_size(fs(10.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_MUTED))
                                    .child(group_label),
                            )
                            .children(rows)
                    };

                let pop_new = pop.clone();
                let view_new = weak_view.clone();
                let path_new = path.clone();
                let empty = matching.is_empty() && others.is_empty();

                div()
                    .w(px(304.0))
                    .rounded_xl()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_STRONG))
                    .shadow(vec![BoxShadow {
                        color: hsla(0.0, 0.0, 0.0, 0.52),
                        offset: point(px(0.0), px(8.0)),
                        blur_radius: px(24.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        icon(IconName::FileCode, 12.0).text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(fs(11.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(header_badge.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(fs(10.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("选择目标会话"),
                            ),
                    )
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("code-quote-session-list")
                            .max_h(px(280.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(!matching.is_empty(), |d| {
                                d.child(render_group("当前代码工作区会话", &matching))
                            })
                            .when(!others.is_empty(), |d| {
                                d.child(render_group(
                                    if matching.is_empty() {
                                        "全部会话"
                                    } else {
                                        "其他工作区会话"
                                    },
                                    &others,
                                ))
                            })
                            .when(empty, |d| {
                                d.child(
                                    div()
                                        .px_2p5()
                                        .py_3()
                                        .text_xs()
                                        .text_color(c(TEXT_MUTED))
                                        .child("暂无可选会话，请点击下方新建"),
                                )
                            }),
                    )
                    .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("code-quote-new-session")
                            .w_full()
                            .px_2p5()
                            .py_1p5()
                            .rounded_lg()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(ACCENT_BLUE))
                            .on_click(move |_, window, cx| {
                                pop_new.update(cx, |st, cx| {
                                    st.dismiss(window, cx);
                                });
                                let _ = view_new.update(cx, |view, cx| {
                                    view.quote_file_to_new_session(path_new.clone(), cx);
                                });
                            })
                            .child(icon(IconName::Plus, 13.0).text_color(c(ACCENT_BLUE)))
                            .child("新建会话并引用"),
                    )
            })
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
                if let Some(rel) = super::strip_workspace_prefix(path, &ws.root()) {
                    for seg in rel.split('/').filter(|s| !s.is_empty()) {
                        crumbs.push(seg.to_owned());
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
}

/// Builds the unified GPUI Carbon context menu for both source editors and Markdown previews.
/// Uses `PopupMenu` (via `ContextMenuExt`) instead of Win32 `NativeMenu` so right-clicking works
/// consistently across source, split, and preview modes regardless of editor focus.
fn build_code_area_context_menu(
    menu: gpui_component::menu::PopupMenu,
    path: std::path::PathBuf,
    editor: Option<gpui::Entity<EditorState>>,
    readonly: bool,
    view: gpui::WeakEntity<CodeWorkbenchView>,
    window: &mut Window,
    cx: &mut gpui::Context<gpui_component::menu::PopupMenu>,
) -> gpui_component::menu::PopupMenu {
    let p_quote = path.clone();
    let p_copy = path.clone();
    let p_reload = path.clone();
    let v_quote = view.clone();
    let v_copy = view.clone();
    let v_reload = view.clone();

    let mut menu = menu
        .item(
            PopupMenuItem::new("引用到 Agent 对话 (Ctrl+L)")
                .icon(IconName::Sparkles)
                .on_click(move |_, _, cx| {
                    let _ = v_quote.update(cx, |this, cx| {
                        this.quote_file_to_agent(Some(p_quote.clone()), cx);
                    });
                }),
        )
        .item(
            PopupMenuItem::new("从磁盘重新加载")
                .icon(IconName::RefreshCw)
                .on_click(move |_, window, cx| {
                    let _ = v_reload.update(cx, |this, cx| {
                        this.force_reload_buffer_from_disk(p_reload.clone(), window, cx);
                    });
                }),
        )
        .submenu("复制路径 / 引用", window, cx, move |sub, _, _| {
            let p_abs = p_copy.clone();
            let p_rel = p_copy.clone();
            let p_name = p_copy.clone();
            let p_line = p_copy.clone();
            let va = v_copy.clone();
            let vr = v_copy.clone();
            let vn = v_copy.clone();
            let vl = v_copy.clone();
            sub.item(PopupMenuItem::new("绝对路径").on_click(move |_, _, cx| {
                let _ = va.update(cx, |this, cx| {
                    this.copy_tab_path(&p_abs, CopyPathKind::Absolute, cx);
                });
            }))
            .item(PopupMenuItem::new("相对路径").on_click(move |_, _, cx| {
                let _ = vr.update(cx, |this, cx| {
                    this.copy_tab_path(&p_rel, CopyPathKind::Relative, cx);
                });
            }))
            .item(PopupMenuItem::new("文件名").on_click(move |_, _, cx| {
                let _ = vn.update(cx, |this, cx| {
                    this.copy_tab_path(&p_name, CopyPathKind::FileName, cx);
                });
            }))
            .item(PopupMenuItem::new("路径与行号").on_click(move |_, _, cx| {
                let _ = vl.update(cx, |this, cx| {
                    this.copy_tab_path(&p_line, CopyPathKind::PathWithLine, cx);
                });
            }))
            .min_w(px(150.0))
        });

    if let Some(ed) = editor {
        let v_def = view.clone();
        let v_impl = view.clone();
        let v_usages = view;
        let ed_copy = ed.clone();
        let ed_cut = ed.clone();
        let ed_paste = ed.clone();
        let ed_all = ed.clone();
        let has_selection = !ed.read(cx).selected_range().is_empty();

        menu = menu
            .separator()
            .item(PopupMenuItem::new("跳转到定义 / 调用处 (Ctrl+B)").on_click(
                move |_, w, cx| {
                    let _ = v_def.update(cx, |this, cx| {
                        this.trigger_code_navigation(false, w, cx);
                    });
                },
            ))
            .item(PopupMenuItem::new("跳转到实现 (Ctrl+Alt+B)").on_click(move |_, w, cx| {
                let _ = v_impl.update(cx, |this, cx| {
                    this.trigger_code_navigation(true, w, cx);
                });
            }))
            .item(PopupMenuItem::new("查找用法 / 调用处 (Alt+F7)").on_click(
                move |_, w, cx| {
                    let _ = v_usages.update(cx, |this, cx| {
                        this.trigger_find_usages(w, cx);
                    });
                },
            ))
            .separator()
            .item(
                PopupMenuItem::new("复制")
                    .icon(IconName::Copy)
                    .disabled(!has_selection)
                    .on_click(move |_, w, cx| {
                        ed_copy.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Copy), cx);
                    }),
            )
            .item(
                PopupMenuItem::new("剪切")
                    .disabled(readonly || !has_selection)
                    .on_click(move |_, w, cx| {
                        ed_cut.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Cut), cx);
                    }),
            )
            .item(
                PopupMenuItem::new("粘贴")
                    .icon(IconName::ClipboardPaste)
                    .disabled(readonly)
                    .on_click(move |_, w, cx| {
                        ed_paste.update(cx, |st, cx| st.focus(w, cx));
                        w.dispatch_action(Box::new(gpui_base::input::Paste), cx);
                    }),
            )
            .item(PopupMenuItem::new("全选").on_click(move |_, w, cx| {
                ed_all.update(cx, |st, cx| st.focus(w, cx));
                w.dispatch_action(Box::new(gpui_base::input::SelectAll), cx);
            }));
    }

    menu.min_w(px(210.0))
}

/// Converts a UTF-8 byte offset in `text` to a 0-based `(line, utf16_col)` pair.
fn byte_offset_to_utf16_line_col(text: &str, offset: usize) -> (u32, u32) {
    let mut clamped = offset.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |idx| idx + 1);
    let col = prefix[line_start..].encode_utf16().count() as u32;
    (line, col)
}

/// Computes `(left_px, top_px)` relative to the editor wrapper for the floating selection
/// quote button, placing it right above the selected code (or below when line 1 is selected).
fn selection_toolbar_position(editor: &EditorState) -> Option<(f32, f32)> {
    let sel = editor.selected_range();
    if sel.is_empty() {
        return None;
    }
    let text = editor.value();
    let start = sel.start.min(text.len());
    let end = sel.end.min(text.len());
    if start >= end || !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return None;
    }
    if text[start..end].trim().is_empty() {
        return None;
    }

    let input_bounds = editor.input_bounds();
    let input_w = f32::from(input_bounds.size.width);
    let input_h = f32::from(input_bounds.size.height);
    if input_w <= 40.0 || input_h <= 40.0 {
        return None;
    }

    let sel_bounds = editor.range_to_bounds(&sel).or_else(|| {
        let pos = editor.cursor_position();
        editor.row_bounds(pos.line as usize)
    })?;

    let rel_x = f32::from(sel_bounds.origin.x - input_bounds.origin.x);
    let rel_top = f32::from(sel_bounds.origin.y - input_bounds.origin.y);
    let rel_bottom = rel_top + f32::from(sel_bounds.size.height);
    if rel_bottom < 0.0 || rel_top > input_h {
        return None;
    }

    const PILL_W: f32 = 132.0;
    const PILL_H: f32 = 28.0;
    const GAP: f32 = 6.0;

    let y = if rel_top >= PILL_H + GAP + 2.0 {
        rel_top - PILL_H - GAP
    } else {
        (rel_bottom + GAP).clamp(4.0, (input_h - PILL_H - 6.0).max(4.0))
    };
    let gutter_w = f32::from(editor.line_number_width());
    let min_x = gutter_w + 10.0;
    let max_x = (input_w - PILL_W - 10.0).max(min_x);
    let x = rel_x.clamp(min_x, max_x);
    Some((x, y))
}
