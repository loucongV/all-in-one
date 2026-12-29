//! GPUI rendering for `CodeWorkbenchView` following `docs/UI-SYSTEM.md`.

use std::path::Path;

use aio_code::TreeDirRole;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled,
    Window, div, point, px, uniform_list,
};
use gpui_base::input::{GutterColumn, InputHitArea};
use gpui_component::button::ButtonVariants as _;
use gpui_component::input::Editor;

use super::editor_chrome::{
    CodeContextMenuTarget, DraggedCodePath, byte_offset_to_utf16_line_col,
    external_drag_payload_for_path, normalize_host_fs_path, selection_chip_label_fast,
    selection_toolbar_position,
};
use super::git::{CodeSideTool, GitLogDockSide};
use super::icons::{
    disambiguate_tab_names, file_name_of, is_previewable_markup_path, is_svg_path,
    project_badge_style, render_dir_icon,
    render_file_icon,
};
use super::{
    CodeAgentSplitProps, CodeOverlay, CodePanelResize, CodePanelResizeTarget, CodeWorkbenchEvent,
    CodeWorkbenchView, EditorPane, MarkdownViewMode, SplitDirection,
};
use crate::views::agent_stage::QuoteSessionLoader;
use crate::views::workspace_sidebar::SidebarLayout;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, BG_ACTIVE, BG_CARD,
    BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, CTA_FG, EDITOR_BG, IconName, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG,
    TREE_INDENT_GUIDE, TREE_ROW_EXCLUDED_BG, TREE_ROW_EXCLUDED_HOVER_BG, TREE_ROW_HOVER_BG,
    TREE_ROW_SELECTED_BG, TREE_TEXT_DOTFILE, TREE_TEXT_EXCLUDED, TREE_TEXT_MODULE,
    TREE_TEXT_NORMAL, action_button, c, icon, tip,
};

pub(super) const CODE_PROJECT_SWITCHER_WIDTH: f32 = 320.0;

impl CodeWorkbenchView {
    pub fn render_workbench(
        &mut self,
        sidebar: Option<SidebarLayout>,
        agent_split: CodeAgentSplitProps,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let CodeAgentSplitProps {
            is_open: agent_split_open,
            is_running: agent_running,
            split_width: agent_split_width,
            session_loader: agent_sessions,
            split_pane: agent_split_pane,
        } = agent_split;
        // Single right auxiliary slot: if Agent Split is open, keep Build panel closed.
        let show_build_panel = self.build.panel_open && agent_split_pane.is_none();
        let show_git_log_right =
            self.git.log_open && self.git.log_dock_side == GitLogDockSide::Right;
        let show_git_log_bottom =
            self.git.log_open && self.git.log_dock_side == GitLogDockSide::Bottom;
        let sidebar_w = sidebar.map_or(0.0, |s| s.width);
        let aux_right_w = if agent_split_pane.is_some() {
            agent_split_width
        } else if show_build_panel {
            self.build.panel_width
        } else {
            0.0
        };
        let right_pane_w = aux_right_w
            + if show_git_log_right {
                self.git.log_right_width + 8.0
            } else {
                0.0
            };
        let stage_w = (f32::from(window.viewport_size().width) - sidebar_w - right_pane_w).max(0.0);
        let next_diff_mode =
            crate::views::code::git::effective_diff_mode(stage_w, self.git.diff_mode_override);
        if self.git.diff_mode != next_diff_mode {
            self.git.diff_mode = next_diff_mode;
            if let Some(ref mut active) = self.git.active_diff {
                active.reset_mode_interaction_state();
            }
        }
        let has_split = !self.split_pane.tabs.is_empty();
        let workbench_origin_slot = self.workbench_origin_x.clone();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                gpui::canvas(
                    move |bounds, _, _| {
                        workbench_origin_slot.set(f32::from(bounds.origin.x));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(self.is_diff_selection_dragging(), |d| {
                d.on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _, cx| {
                        this.diff_end_selection(cx);
                    }),
                )
            })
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .when_some(sidebar, |d, layout| {
                        d.child(match self.git.side_tool {
                            CodeSideTool::Project => self
                                .render_project_tree(
                                    layout,
                                    agent_split_open,
                                    agent_running,
                                    cx,
                                )
                                .into_any_element(),
                            CodeSideTool::Commit => self
                                .render_commit_tool_window(
                                    layout,
                                    agent_split_open,
                                    agent_running,
                                    cx,
                                )
                                .into_any_element(),
                        })
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .mr_3()
                            .mb_3()
                            .when(sidebar.is_some(), |d| d.ml_2())
                            .when(sidebar.is_none(), |d| d.ml_3())
                            .flex()
                            .flex_col()
                            .child(
                                // Top Bento row: independent Code Editor/Diff island(s) + 8px dark trough
                                // + independent Build or AI Split island.
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .w_full()
                                    .flex()
                                    .flex_row()
                                    .child(if let Some(ref diff) = self.git.active_diff {
                                        crate::ui::island_frame(EDITOR_BG)
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .child(self.render_git_diff_view(diff, cx))
                                            .into_any_element()
                                    } else if !has_split {
                                        crate::ui::island_frame(EDITOR_BG)
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .child(self.render_editor_pane(
                                                EditorPane::Primary,
                                                false,
                                                &agent_sessions,
                                                cx,
                                            ))
                                            .into_any_element()
                                    } else {
                                        let vertical =
                                            self.split_direction == SplitDirection::Down;
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .h_full()
                                            .flex()
                                            .when(vertical, |d| d.flex_col())
                                            .when(!vertical, |d| d.flex_row())
                                            .gap_2()
                                            .child(
                                                crate::ui::island_frame(EDITOR_BG)
                                                    .flex_1()
                                                    .min_w_0()
                                                    .min_h_0()
                                                    .when(
                                                        self.active_pane == EditorPane::Primary,
                                                        |d| d.border_color(c(BORDER_STRONG)),
                                                    )
                                                    .child(self.render_editor_pane(
                                                        EditorPane::Primary,
                                                        true,
                                                        &agent_sessions,
                                                        cx,
                                                    )),
                                            )
                                            .child(
                                                crate::ui::island_frame(EDITOR_BG)
                                                    .flex_1()
                                                    .min_w_0()
                                                    .min_h_0()
                                                    .when(
                                                        self.active_pane == EditorPane::Split,
                                                        |d| d.border_color(c(BORDER_STRONG)),
                                                    )
                                                    .child(self.render_editor_pane(
                                                        EditorPane::Split,
                                                        true,
                                                        &agent_sessions,
                                                        cx,
                                                    )),
                                            )
                                            .into_any_element()
                                    })
                                    // Independent right auxiliary islands: Git Log (Right dock) / Build / Agent Split
                                    .when(show_git_log_right, |d| {
                                        d.child(self.render_vertical_trough_resize_handle(
                                            "code-resize-git-log-right-dock",
                                            "code-git-log-right-seam",
                                            CodePanelResizeTarget::GitRightLog,
                                            self.git.log_right_width,
                                            cx,
                                        ))
                                        .child(
                                            crate::ui::island_frame(crate::theme::BG_CANVAS)
                                                .flex_shrink_0()
                                                .child(self.render_git_log_panel(cx)),
                                        )
                                    })
                                    .when(show_build_panel, |d| {
                                        d.child(self.render_vertical_trough_resize_handle(
                                            "code-resize-build-right",
                                            "code-build-right-seam",
                                            CodePanelResizeTarget::BuildRightPanel,
                                            self.build.panel_width,
                                            cx,
                                        ))
                                        .child(
                                            crate::ui::island_frame(crate::theme::BG_SIDEBAR)
                                                .flex_shrink_0()
                                                .child(self.render_build_tool_window(cx)),
                                        )
                                    })
                                    .when_some(agent_split_pane, |d, split_el| d.child(split_el)),
                            )
                            .when(show_git_log_bottom, |d| {
                                d.child(self.render_trough_resize_handle(
                                    "code-resize-git-log",
                                    "code-git-log-seam",
                                    CodePanelResizeTarget::GitBottomLog,
                                    self.git.log_height,
                                    cx,
                                ))
                                .child(
                                    crate::ui::island_frame(crate::theme::BG_CANVAS)
                                        .w_full()
                                        .flex_shrink_0()
                                        .child(self.render_git_log_panel(cx)),
                                )
                            })
                            .when(self.build.output_open, |d| {
                                d.child(self.render_trough_resize_handle(
                                    "code-resize-build-output",
                                    "code-build-output-seam",
                                    CodePanelResizeTarget::BuildBottomOutput,
                                    self.build.output_height,
                                    cx,
                                ))
                                .child(
                                    crate::ui::island_frame(BG_PANEL)
                                        .w_full()
                                        .flex_shrink_0()
                                        .child(self.render_build_output_panel(cx)),
                                )
                            }),
                    ),
            )
            .when_some(self.overlay.clone(), |d, overlay| {
                d.child(self.render_overlay(overlay, window, cx))
            })
            .when_some(self.context_menu.clone(), |d, menu| {
                d.child(self.render_code_context_menu(menu, window, cx))
            })
    }

    pub(super) fn render_trough_resize_handle(
        &self,
        id: &'static str,
        group_name: &'static str,
        target: CodePanelResizeTarget,
        current_size: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.panel_resize.is_some_and(|r| r.target == target);
        crate::ui::horizontal_trough_seam(id, group_name, active).on_mouse_down(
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

    pub(super) fn render_vertical_trough_resize_handle(
        &self,
        id: &'static str,
        group_name: &'static str,
        target: CodePanelResizeTarget,
        current_size: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.panel_resize.is_some_and(|r| r.target == target);
        crate::ui::vertical_trough_seam(id, group_name, active).on_mouse_down(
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
            .when(active, |d| d.bg(c(ACCENT_BLUE)))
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

    /// Lightweight single-layer tab switcher (`项目  提交•`) inside the 40px Code sidebar header,
    /// matching the top titlebar's borderless-at-rest active-pill aesthetic.
    pub(crate) fn render_left_side_tool_tabs(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_project = self.git.side_tool == CodeSideTool::Project;
        let is_commit = self.git.side_tool == CodeSideTool::Commit;
        let change_count = self.git.total_changes();
        let light = crate::theme::is_light_theme();

        let style_tab = |id: &'static str, active: bool| {
            div()
                .id(id)
                .h(px(26.0))
                .px_2()
                .rounded(px(crate::theme::RADIUS_SM))
                .border_1()
                .border_color(gpui::transparent_black())
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(crate::theme::text_caption())
                .font_weight(if active {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                })
                .text_color(c(if active {
                    TEXT_PRIMARY
                } else {
                    TEXT_SECONDARY
                }))
                .when(active && light, |d| {
                    d.bg(c(BG_CARD))
                        .border_color(c(BORDER_SUBTLE))
                        .shadow(crate::ui::tactile_shadow())
                })
                .when(active && !light, |d| {
                    d.bg(c(BG_ACTIVE))
                        .border_color(c(BORDER_SUBTLE))
                        .shadow(crate::ui::control_inset_shadow())
                })
                .when(!active, |d| {
                    d.hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                })
        };

        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                style_tab("code-left-tab-project", is_project)
                    .tooltip(tip("项目文件树 (Alt+1)"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.switch_side_tool(CodeSideTool::Project, cx);
                    }))
                    .child(icon(IconName::Folder, 12.5).text_color(if is_project {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_MUTED)
                    }))
                    .child("项目"),
            )
            .child(
                style_tab("code-left-tab-commit", is_commit)
                    .tooltip(tip("Git 提交与 Stash (Alt+0)"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.switch_side_tool(CodeSideTool::Commit, cx);
                    }))
                    .child(
                        icon(IconName::GitCommitHorizontal, 12.5).text_color(if is_commit {
                            c(ACCENT_BLUE)
                        } else {
                            c(TEXT_MUTED)
                        }),
                    )
                    .child("提交")
                    .when(change_count > 0, |d| {
                        d.child(
                            div()
                                .w(px(5.0))
                                .h(px(5.0))
                                .rounded_full()
                                .bg(c(ACCENT_BLUE)),
                        )
                    }),
            )
    }

    /// Contextual Project + Git breadcrumb rendered directly inside the top window titlebar
    /// when the Code domain is active (IntelliJ New UI / Zed unified toolbar pattern).
    pub fn render_titlebar_context(
        &self,
        code_entity: gpui::Entity<Self>,
    ) -> impl IntoElement {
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
        let active_git_snap = self.git.active_snapshot().cloned();
        let topbar_origin_slot = self.topbar_origin_x.clone();
        let branch_origin_slot = self.branch_pill_origin_x.clone();

        let ws_entity = code_entity.clone();
        let branch_entity = code_entity;

        div()
            .id("code-titlebar-context")
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Subtle hairline separating global domain tabs from contextual workspace controls
            .child(
                div()
                    .w_px()
                    .h(px(14.0))
                    .mr_1p5()
                    .flex_shrink_0()
                    .bg(c(BORDER_SUBTLE)),
            )
            // Project switcher ghost pill
            .child(
                crate::ui::ghost_pill_trigger("code-project-switcher-pill", switcher_open)
                    .relative()
                    .min_w(px(64.0))
                    .max_w(px(210.0))
                    .h(px(28.0))
                    .px_2()
                    .overflow_hidden()
                    .tooltip(tip("切换或打开工作区"))
                    .on_click(move |_, window, cx| {
                        ws_entity.update(cx, |this, cx| {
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
                        });
                    })
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                topbar_origin_slot.set(f32::from(bounds.origin.x));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.0))
                            .flex_shrink_0()
                            .bg(c(ws_badge_bg))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(crate::theme::text_micro())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(c(CTA_FG))
                            .child(ws_initial),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(crate::theme::text_caption())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(active_label),
                    )
                    .child(
                        icon(IconName::ChevronDown, 11.0)
                            .flex_shrink_0()
                            .text_color(c(TEXT_MUTED)),
                    ),
            )
            // Git Branch switcher + quiet monochrome Pull / Push / Git Log
            .when_some(active_git_snap, |row, snap| {
                let branches_open = matches!(self.overlay, Some(CodeOverlay::GitBranches));
                let branch_label = snap.branch.display_name();
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(BORDER_STRONG))
                        .child("/"),
                )
                .child(
                    crate::ui::ghost_pill_trigger("code-vcs-branch-pill", branches_open)
                        .relative()
                        .min_w(px(56.0))
                        .max_w(px(185.0))
                        .h(px(28.0))
                        .px_2()
                        .overflow_hidden()
                        .tooltip(tip("Git 分支与多仓库管理"))
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_PRIMARY))
                        .on_click(move |_, window, cx| {
                            branch_entity.update(cx, |this, cx| {
                                if matches!(this.overlay, Some(CodeOverlay::GitBranches)) {
                                    this.close_overlay(window, cx);
                                } else {
                                    this.open_git_branches_modal(window, cx);
                                }
                            });
                        })
                        .child(
                            gpui::canvas(
                                move |bounds, _, _| {
                                    branch_origin_slot.set(f32::from(bounds.origin.x));
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(
                            icon(IconName::GitBranch, 12.0)
                                .flex_shrink_0()
                                .text_color(if branches_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family("JetBrains Mono")
                                .child(branch_label),
                        )
                        .when(snap.branch.ahead > 0, |b| {
                            b.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(ACCENT_GREEN))
                                    .child(format!("↑{}", snap.branch.ahead)),
                            )
                        })
                        .when(snap.branch.behind > 0, |b| {
                            b.child(
                                div()
                                    .flex_shrink_0()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(ACCENT_BLUE))
                                    .child(format!("↓{}", snap.branch.behind)),
                            )
                        })
                        .child(
                            icon(IconName::ChevronDown, 11.0)
                                .flex_shrink_0()
                                .text_color(c(TEXT_MUTED)),
                        ),
                )
            })
    }

    /// Slim footer tool dock inside the bottom of the Code left sidebar island (shared by
    /// Project & Commit views): Git Log, Build Tool Window, AI Split + subtle LSP dot.
    pub(crate) fn render_sidebar_tool_footer(
        &self,
        agent_split_open: bool,
        agent_running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let has_git = !self.git.repos.is_empty() || self.git.log_open;
        let log_active = self.git.log_open;
        let build_open = self.build.panel_open;
        let build_running = self.build.is_running();
        let has_maven = self.build.has_maven();
        let show_build_btn = !self.build.projects.is_empty() || build_open || build_running;
        let build_tooltip = if has_maven {
            "Maven / 构建工具窗 (Alt+8)".to_owned()
        } else {
            let mut kinds: Vec<&'static str> = self
                .build
                .projects
                .iter()
                .map(|p| p.kind.label())
                .collect();
            kinds.sort_unstable();
            kinds.dedup();
            if kinds.is_empty() {
                "构建工具窗 (Alt+8)".to_owned()
            } else {
                format!("构建工具窗 · {} (Alt+8)", kinds.join(" / "))
            }
        };

        let active_sub = self.active_subproject_key();
        let active_servers = active_sub
            .as_ref()
            .and_then(|k| self.subproject_servers.get(k));
        let lsp_indicator: Option<(u32, String)> = if let Some((_, ref msg)) = self.lsp_installing {
            Some((ACCENT_BLUE, msg.clone()))
        } else if let Some(servers) = active_servers {
            use aio_code::ide_core::event::ServerStatus;
            if let Some(s) = servers.iter().find(|s| matches!(s.status, ServerStatus::Ready)) {
                Some((ACCENT_GREEN, format!("LSP 就绪 · {}", s.name)))
            } else {
                servers
                    .iter()
                    .find(|s| matches!(s.status, ServerStatus::Starting))
                    .map(|s| (ACCENT_AMBER, format!("正在初始化 {}…", s.name)))
            }
        } else {
            None
        };
        let retry_tool = self.failed_install_tool.clone();

        div()
            .h(px(36.0))
            .w_full()
            .flex_shrink_0()
            .px_2()
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .when(has_git, |row| {
                        row.child(
                            crate::ui::ghost_pill_trigger(
                                "code-sidebar-tool-git-log",
                                log_active,
                            )
                            .h(px(24.0))
                            .px_2()
                            .tooltip(tip("Git 提交日志 (Alt+9)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_git_log_panel(cx);
                            }))
                            .child(icon(IconName::GitGraph, 12.5).text_color(if log_active {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_SECONDARY)
                            }))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(if log_active {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child("Git"),
                            ),
                        )
                    })
                    .when(show_build_btn, |row| {
                        row.child(
                            crate::ui::ghost_pill_trigger("code-sidebar-tool-build", build_open)
                                .relative()
                                .h(px(24.0))
                                .px_2()
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(build_tooltip.clone())
                                        .build(window, cx)
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_build_panel(cx);
                                }))
                                .child(icon(IconName::Hammer, 12.5).text_color(if build_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                }))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(if build_open {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .child("构建"),
                                )
                                .when(build_running, |d| {
                                    d.child(
                                        div()
                                            .size(px(5.0))
                                            .rounded_full()
                                            .bg(c(ACCENT_GREEN)),
                                    )
                                }),
                        )
                    })
                    .child(
                        crate::ui::ghost_pill_trigger("code-sidebar-tool-ai", agent_split_open)
                            .relative()
                            .h(px(24.0))
                            .px_2()
                            .tooltip(tip("AI Agent 对话分屏 (Alt+7 / Ctrl+L 引用代码)"))
                            .on_click(cx.listener(|_, _, _, cx| {
                                cx.emit(CodeWorkbenchEvent::ToggleAgentSplit);
                            }))
                            .child(icon(IconName::Sparkles, 12.5).text_color(
                                if agent_split_open {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            ))
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(if agent_split_open {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child("AI"),
                            )
                            .when(agent_running, |d| {
                                d.child(
                                    div()
                                        .size(px(5.0))
                                        .rounded_full()
                                        .bg(c(ACCENT_GREEN)),
                                )
                            }),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .when_some(retry_tool, |d, (name, disp)| {
                        d.child(
                            crate::ui::ghost_pill_trigger("code-lsp-retry-install", false)
                                .h(px(20.0))
                                .px_1p5()
                                .bg(c(ACCENT_BLUE_BG))
                                .text_size(crate::theme::text_micro())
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
                                .child("重试 LSP"),
                        )
                    })
                    .when_some(lsp_indicator, |d, (dot_color, label)| {
                        d.child(
                            div()
                                .id("code-sidebar-lsp-dot")
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(label.clone())
                                        .build(window, cx)
                                })
                                .child(div().size(px(6.0)).rounded_full().bg(c(dot_color))),
                        )
                    }),
            )
    }

    fn render_project_tree(
        &self,
        layout: SidebarLayout,
        agent_split_open: bool,
        agent_running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_ws = self.active_workspace();
        let any_expanded = self.tree_rows.iter().any(|r| r.is_dir && r.expanded);

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Single 40px sidebar header pixel-aligned with right Code island's 40px file tab bar
                div()
                    .h(px(crate::theme::SUBBAR_HEIGHT))
                    .px_2p5()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(self.render_left_side_tool_tabs(cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_0p5()
                            .child(
                                crate::ui::ghost_pill_trigger("code-tree-locate", false)
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .justify_center()
                                    .tooltip(tip("定位当前打开的文件"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.locate_active_file(cx);
                                    }))
                                    .child(
                                        icon(IconName::Focus, 14.0).text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                crate::ui::ghost_pill_trigger("code-tree-toggle-expand", false)
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .justify_center()
                                    .tooltip(tip(if any_expanded {
                                        "全部折叠"
                                    } else {
                                        "展开目录"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if any_expanded {
                                            this.collapse_all_tree_dirs(cx);
                                        } else {
                                            this.expand_all_tree_dirs(cx);
                                        }
                                    }))
                                    .child(
                                        icon(
                                            if any_expanded {
                                                IconName::ChevronsDownUp
                                            } else {
                                                IconName::ChevronsUpDown
                                            },
                                            14.0,
                                        )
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
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                let drag_path = row.path.clone();
                                let drag_label = row.display_name.clone();
                                let can_drag_host = normalize_host_fs_path(&drag_path).is_some();
                                let menu_path = row.path.clone();
                                let is_dir = row.is_dir;
                                let is_expanded = row.expanded;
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
                                    .h(px(26.0))
                                    .pl(px(indent))
                                    .pr_2()
                                    .rounded(px(crate::theme::RADIUS_SM))
                                    .cursor_pointer()
                                    .when(is_selected || is_excluded, |d| d.bg(row_bg))
                                    .hover(move |s| s.bg(row_hover_bg))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(crate::theme::text_ui())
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
                                    .when(can_drag_host, |d| {
                                        d.on_drag(
                                            DraggedCodePath::new(drag_path, is_dir, drag_label),
                                            |drag, _, _, cx| cx.new(|_| drag.clone()),
                                        )
                                        .external_drag_payload(
                                            |drag: &DraggedCodePath, _, _| {
                                                external_drag_payload_for_path(
                                                    &drag.path,
                                                    drag.is_dir,
                                                )
                                            },
                                        )
                                    })
                                    .child(if row.is_dir {
                                        icon(
                                            if row.expanded {
                                                IconName::ChevronDown
                                            } else {
                                                IconName::ChevronRight
                                            },
                                            12.0,
                                        )
                                        .text_color(c(TEXT_MUTED))
                                        .into_any_element()
                                    } else {
                                        div().w(px(12.0)).flex_shrink_0().into_any_element()
                                    })
                                    .child(node_icon)
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(row.display_name.clone()),
                                    )
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.open_context_menu(
                                                ev.position,
                                                CodeContextMenuTarget::TreeRow {
                                                    path: menu_path.clone(),
                                                    is_dir,
                                                    expanded: is_expanded,
                                                },
                                                cx,
                                            );
                                        }),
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
            .child(self.render_sidebar_tool_footer(agent_split_open, agent_running, cx))
    }

    fn render_editor_pane(
        &self,
        pane: EditorPane,
        is_split_mode: bool,
        agent_sessions: &QuoteSessionLoader,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tabs = &self.pane(pane).tabs;
        let active_path = self.active_file_in_pane(pane).cloned();
        let pane_focused = self.active_pane == pane;

        // Disambiguate duplicate file names across subprojects (e.g. `pom.xml · workhub-backend`).
        let tab_labels = disambiguate_tab_names(tabs, self.active_workspace().map(|w| w.root()));
        let tab_count = tabs.len();
        let tab_scroll = self.tab_scroll_handle(pane).clone();
        let tab_scroll_wheel = tab_scroll.clone();
        let overflow_popover = self.render_tab_overflow_popover(pane, tabs, &tab_labels, cx);

        let root = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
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
            );

        if tabs.is_empty() {
            return root.child(self.render_empty_editor(cx));
        }

        let show_notice = pane == EditorPane::Primary;
        root.child(
            // Pure 40px top file tab bar for this Code island (concentric top corners).
            div()
                .h(px(crate::theme::SUBBAR_HEIGHT))
                .w_full()
                .flex_shrink_0()
                .rounded_tl(px(crate::theme::RADIUS_LG - 1.0))
                .rounded_tr(px(crate::theme::RADIUS_LG - 1.0))
                .bg(c(crate::theme::BG_CODE_HEADER))
                .border_b_1()
                .border_color(if is_split_mode && pane_focused {
                    c(BORDER_STRONG)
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
                        .px_2()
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
                            let drag_path = path.clone();
                            let close_path = path.clone();
                            let middle_close_path = path.clone();
                            let menu_path = path.clone();
                            let is_virtual = buf.is_some_and(|b| b.virtual_uri.is_some());
                            let can_drag_host =
                                !is_virtual && normalize_host_fs_path(&drag_path).is_some();
                            let has_left = ix > 0;
                            let has_right = ix + 1 < tab_count;
                            let has_others = tab_count > 1;
                            let raw_name = file_name_of(path);
                            let tab_tooltip = self
                                .buffers
                                .get(path)
                                .and_then(|b| {
                                    b.description.as_ref().map(|desc| {
                                        format!("{desc} › {}", b.display_title.as_deref().unwrap_or(&label))
                                    })
                                })
                                .unwrap_or_else(|| {
                                    self.active_workspace()
                                        .and_then(|ws| super::strip_workspace_prefix(path, &ws.root()))
                                        .unwrap_or_else(|| super::format_clean_host_path(path))
                                });

                            div()
                                .id(SharedString::from(format!("code-tab-{pane:?}-{ix}")))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tab_tooltip.clone())
                                        .build(window, cx)
                                })
                                .h(px(26.0))
                                .px_2()
                                .rounded(px(crate::theme::RADIUS_SM))
                                .flex_shrink_0()
                                .cursor_pointer()
                                .when(is_active, |d| {
                                    d.bg(c(BG_ACTIVE))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .shadow(crate::ui::control_inset_shadow())
                                })
                                .when(!is_active, |d| {
                                    d.border_1()
                                        .border_color(c(crate::theme::BG_CODE_HEADER))
                                        .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                                })
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .font_family("JetBrains Mono")
                                .text_size(crate::theme::text_caption())
                                .line_height(crate::theme::lh_caption())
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
                                .when(can_drag_host, |d| {
                                    d.on_drag(
                                        DraggedCodePath::new(drag_path, false, raw_name.clone()),
                                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                                    )
                                    .external_drag_payload(|drag: &DraggedCodePath, _, _| {
                                        external_drag_payload_for_path(&drag.path, drag.is_dir)
                                    })
                                })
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
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.open_context_menu(
                                            ev.position,
                                            CodeContextMenuTarget::Tab {
                                                path: menu_path.clone(),
                                                pane,
                                                has_others,
                                                has_left,
                                                has_right,
                                            },
                                            cx,
                                        );
                                    }),
                                )
                        })),
                )
                .when_some(
                    active_path
                        .as_ref()
                        .filter(|p| is_previewable_markup_path(p))
                        .cloned(),
                    |d, md_path| {
                        let cur_mode = self.markdown_mode_for(&md_path);
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .flex()
                                .items_center()
                                .child(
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
                                                    .h(px(19.0))
                                                    .px_2()
                                                    .rounded(px(3.5))
                                                    .cursor_pointer()
                                                    .bg(if active {
                                                        c(BG_ACTIVE)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .hover(|s| {
                                                        s.bg(if active {
                                                            c(BG_ACTIVE)
                                                        } else {
                                                            c(BG_HOVER)
                                                        })
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(if active {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.set_markdown_mode(
                                                                p.clone(),
                                                                mode,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(label)
                                            }),
                                        ),
                                ),
                        )
                    },
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .h_full()
                        .px_2()
                        .flex()
                        .items_center()
                        .child(overflow_popover),
                ),
        )
        .when(show_notice, |d| {
            d.when_some(self.notice.as_ref(), |d, (msg, is_err)| {
                let err = *is_err;
                let needs_reload = err && msg.contains("外部被修改");
                d.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px_3()
                        .py_1()
                        .bg(c(if err {
                            crate::theme::ACCENT_RED_BG
                        } else {
                            BG_CARD
                        }))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child({
                            let full_notice = SharedString::from(msg.clone());
                            div()
                                .id("code-notice-text")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::text_caption())
                                .text_color(if err {
                                    c(ACCENT_RED)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(full_notice.clone())
                                        .build(window, cx)
                                })
                                .child(msg.clone())
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .when(needs_reload, |r| {
                                    r.child(
                                        crate::ui::ghost_pill_trigger("code-notice-reload", false)
                                            .h(px(20.0))
                                            .px_2()
                                            .bg(c(BG_CARD))
                                            .border_1()
                                            .border_color(c(BORDER_SUBTLE))
                                            .text_size(crate::theme::text_micro())
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.reload_active_file(window, cx);
                                            }))
                                            .child("重载"),
                                    )
                                })
                                .child(
                                    div()
                                        .id("code-notice-dismiss")
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.notice = None;
                                            cx.notify();
                                        }))
                                        .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                                ),
                        ),
                )
            })
        })
        .when_some(active_path, |d, path| {
            if let Some(viewer) = self.ppt_viewers.get(&path) {
                return d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .w_full()
                        .overflow_hidden()
                        .child(viewer.clone()),
                );
            }
            let content_el = self.buffers.get(&path).map(|buf| {
                let is_svg = is_svg_path(&path);
                let is_previewable = is_previewable_markup_path(&path);
                let md_mode = if is_previewable {
                    self.markdown_mode_for(&path)
                } else {
                    MarkdownViewMode::Source
                };

                        let editor_path = path.clone();
                        let hovering_gutter_icon = self
                            .hovered_gutter_nav
                            .as_ref()
                            .is_some_and(|(p, _)| p == &path);
                        let editor_state = buf.editor.read(cx);
                        let selection_pill_pos =
                            if !self.editor_dragging_selection && !editor_state.search_session().open
                            {
                                selection_toolbar_position(editor_state)
                            } else {
                                None
                            };
                        let sel_chip_label = selection_pill_pos
                            .and_then(|_| selection_chip_label_fast(editor_state, &path));
                        let make_editor = |cx: &mut Context<Self>| {
                            let click_path = editor_path.clone();
                            let ctrl_click_path = editor_path.clone();
                            let move_path = editor_path.clone();
                            let menu_path = editor_path.clone();
                            let menu_editor = buf.editor.clone();
                            let menu_readonly = buf.readonly;
                            div()
                                .id(SharedString::from(format!("code-editor-area-{pane:?}")))
                                .relative()
                                .flex_1()
                                .min_h_0()
                                .min_w_0()
                                .pb(px(10.0))
                                .overflow_hidden()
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
                                        crate::views::agent_stage::floating_quote_bubble_overlay(
                                            SharedString::from(format!(
                                                "code-sel-quote-overlay-{pane:?}"
                                            )),
                                            pill_x,
                                            pill_y,
                                            self.render_quote_session_popover(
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
                                            ),
                                        ),
                                    )
                                })
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.open_context_menu(
                                            ev.position,
                                            CodeContextMenuTarget::CodeArea {
                                                path: menu_path.clone(),
                                                editor: Some(menu_editor.clone()),
                                                readonly: menu_readonly,
                                            },
                                            cx,
                                        );
                                    }),
                                )
                        };

                        match md_mode {
                            MarkdownViewMode::Source => make_editor(cx).w_full().into_any_element(),
                            MarkdownViewMode::Preview => {
                                let text = buf.editor.read(cx).value();
                                if is_svg {
                                    crate::views::mermaid::render_svg_preview_pane(
                                        format!("code-svg-preview-{pane:?}-{}", path.display()),
                                        text.as_ref(),
                                        cx,
                                    )
                                } else {
                                    self.render_markdown_preview(
                                        &path,
                                        pane,
                                        text.as_ref(),
                                        agent_sessions,
                                        cx,
                                    )
                                }
                            }
                            MarkdownViewMode::Split => {
                                let text = buf.editor.read(cx).value();
                                let preview_el = if is_svg {
                                    crate::views::mermaid::render_svg_preview_pane(
                                        format!("code-svg-split-{pane:?}-{}", path.display()),
                                        text.as_ref(),
                                        cx,
                                    )
                                } else {
                                    self.render_markdown_preview(
                                        &path,
                                        pane,
                                        text.as_ref(),
                                        agent_sessions,
                                        cx,
                                    )
                                };
                                div()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .w_full()
                                    .flex()
                                    .overflow_hidden()
                                    .child(make_editor(cx))
                                    .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(c(BORDER_SUBTLE)))
                                    .child(preview_el)
                                    .into_any_element()
                            }
                        }
                    });
                    d.when_some(content_el, |d, el| d.child(el))
                })
    }

    fn render_markdown_preview(
        &self,
        path: &Path,
        pane: EditorPane,
        content: &str,
        agent_sessions: &QuoteSessionLoader,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let base_dir = path.parent().map(Path::to_path_buf);
        let view = cx.entity().downgrade();
        let menu_path = path.to_path_buf();
        let sel_path = path.to_path_buf();
        let scroll_id = SharedString::from(format!("code-md-scroll-{pane:?}-{}", path.display()));
        let md_id = SharedString::from(format!("code-md-view-{pane:?}-{}", path.display()));
        let container_bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
        let measure_bounds = std::rc::Rc::clone(&container_bounds);
        let active_preview_sel = self
            .preview_selection
            .as_ref()
            .filter(|sel| sel.pane == pane && sel.path == path);
        let preview_chip_label = active_preview_sel.map(|sel| {
            let line_count = sel.text.lines().count().max(1);
            format!("{} · {} 行", file_name_of(path), line_count)
        });
        let preview_pill_pos = active_preview_sel.map(|sel| sel.anchor);

        div()
            .id(SharedString::from(format!("code-md-host-{pane:?}")))
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    this.preview_drag_start = Some(ev.position);
                    if this.preview_selection.is_some() {
                        this.preview_selection = None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseUpEvent, window, cx| {
                    let up_pos = ev.position;
                    let start_pos = this.preview_drag_start.take().unwrap_or(up_pos);
                    let bounds = container_bounds.get();
                    let target_path = sel_path.clone();
                    cx.on_next_frame(window, move |this, window, cx| {
                        let selected = gpui_base::TextSelection::selected_text(window, cx)
                            .trim()
                            .to_string();
                        if !selected.is_empty()
                            && let Some(anchor) =
                                crate::views::agent_stage::compute_quote_bubble_anchor(
                                    crate::views::agent_stage::QuoteBubbleBounds {
                                        sel_left: f32::from(
                                            start_pos.x.min(up_pos.x) - bounds.origin.x,
                                        ),
                                        sel_top: f32::from(
                                            start_pos.y.min(up_pos.y) - bounds.origin.y,
                                        ),
                                        sel_bottom: f32::from(
                                            start_pos.y.max(up_pos.y) - bounds.origin.y,
                                        ),
                                        container_w: f32::from(bounds.size.width),
                                        container_h: f32::from(bounds.size.height),
                                        min_x: 10.0,
                                    },
                                )
                        {
                            this.preview_selection = Some(super::PreviewSelectionState {
                                pane,
                                path: target_path,
                                text: selected,
                                anchor,
                            });
                        } else {
                            this.preview_selection = None;
                        }
                        cx.notify();
                    });
                }),
            )
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.preview_selection.is_some() {
                    this.preview_selection = None;
                    cx.notify();
                }
            }))
            .child(
                gpui::canvas(move |bounds, _, _| measure_bounds.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .child(
                div()
                    .id(scroll_id)
                    .size_full()
                    .overflow_y_scroll()
                    .px_6()
                    .py_5()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.open_context_menu(
                                ev.position,
                                CodeContextMenuTarget::CodeArea {
                                    path: menu_path.clone(),
                                    editor: None,
                                    readonly: true,
                                },
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(gpui::rems(crate::theme::PROSE_MAX_WIDTH_REMS))
                            .text_size(crate::theme::text_body())
                            .line_height(crate::theme::lh_body())
                            .text_color(c(TEXT_PRIMARY))
                            .child(crate::views::markdown::render_markdown_with_mermaid_links(
                                &self.markdown_cache,
                                md_id.as_ref(),
                                content,
                                move |target, window, cx| {
                                    if target.starts_with("http://")
                                        || target.starts_with("https://")
                                    {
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
                                },
                                cx,
                            )),
                    ),
            )
            // Reuse the exact same floating "✨ 引用到会话 ▾" bubble as Code Editor & Terminal.
            .when_some(preview_pill_pos, |d, (pill_x, pill_y)| {
                d.child(
                    crate::views::agent_stage::floating_quote_bubble_overlay(
                        SharedString::from(format!("code-md-sel-quote-overlay-{pane:?}")),
                        pill_x,
                        pill_y,
                        self.render_quote_session_popover(
                            SharedString::from(format!("code-md-sel-quote-popover-{pane:?}")),
                            SharedString::from(format!("code-md-sel-quote-trigger-{pane:?}")),
                            path.to_path_buf(),
                            preview_chip_label.clone(),
                            agent_sessions,
                            false,
                            cx,
                        ),
                    ),
                )
            })
            .into_any_element()
    }

    fn render_empty_editor(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_ws = self.active_workspace();
        let (title, subtitle) = match active_ws {
            Some(ws) => (
                ws.name.clone(),
                "从左侧文件树选择文件开始阅读".to_string(),
            ),
            None => (
                "工作区".to_string(),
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
                        .text_size(crate::theme::text_micro())
                        .text_color(c(TEXT_SECONDARY))
                        .child(keys),
                )
                .child(
                    div()
                        .text_size(crate::theme::text_caption())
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
                            .text_size(crate::theme::text_title()).line_height(crate::theme::lh_title())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
}
