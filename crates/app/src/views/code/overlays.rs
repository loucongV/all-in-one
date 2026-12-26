//! Modal overlays and popovers for `CodeWorkbenchView`:
//! - Project switcher popover (`[F] finance ⌄`)
//! - Add / Open Workspace dialog (Local & WSL directory browser)
//! - Search Everywhere (`Double Shift` / `Ctrl+Shift+F`)
//! - Recent Files (`Ctrl+E`), Go to Line (`Ctrl+G`), and multi-target navigation picker.

use std::path::PathBuf;

use aio_code::format_workspace_display_path;
use aio_platform::ExecutionEnv;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;

use super::icons::{
    badge_glyph, file_icon_for, file_name_of, project_badge_style, render_file_icon,
    render_http_method_badge,
};
use super::render::CODE_PROJECT_SWITCHER_WIDTH;
use super::{
    CodeOverlay, CodeWorkbenchView, NavCandidate, SearchEverywhereTab, SearchResultKind,
};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE, BG_CANVAS,
    BG_CARD, BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, CTA_FG, IconName,
    ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_FILE_JVM, TREE_ROW_HOVER_BG,
    TREE_ROW_SELECTED_BG, action_button, c, icon, tip,
};
use crate::views::modals::{form_input, modal_backdrop, modal_shadow};

impl CodeWorkbenchView {
    pub(super) fn render_overlay(
        &self,
        overlay: CodeOverlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Project Switcher anchored right beneath the titlebar project pill
        if matches!(overlay, CodeOverlay::WorkspaceSwitcher) {
            let measured = self.topbar_origin_x.get() - self.workbench_origin_x.get();
            let switcher_left = if measured > 4.0 { measured } else { 280.0 };
            return div()
                .id("code-ws-switcher-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .flex()
                .items_start()
                .justify_start()
                .pt(px(4.0))
                .pl(px(switcher_left))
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

        // Git Branches 3-column cascading widget anchored right beneath the titlebar branch pill
        if matches!(overlay, CodeOverlay::GitBranches) {
            let measured = self.branch_pill_origin_x.get() - self.workbench_origin_x.get();
            let raw_left = if measured > 4.0 { measured } else { 360.0 };
            let viewport_w = f32::from(window.viewport_size().width);
            let cascade_w = self.git_branches_cascade_width();
            let max_left = (viewport_w - cascade_w - 16.0).max(12.0);
            let branch_left = raw_left.min(max_left);
            return div()
                .id("code-git-branches-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .flex()
                .items_start()
                .justify_start()
                .pt(px(4.0))
                .pl(px(branch_left))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.close_overlay(window, cx);
                    }),
                )
                .child(self.render_git_branches_modal(cx))
                .into_any_element();
        }

        let is_build_settings = matches!(overlay, CodeOverlay::BuildSettings);
        let dialog = match overlay {
            CodeOverlay::WorkspaceSwitcher | CodeOverlay::GitBranches => unreachable!(),
            CodeOverlay::AddWorkspace => self.render_add_workspace_modal(cx).into_any_element(),
            CodeOverlay::SearchEverywhere => {
                self.render_search_everywhere_modal(cx).into_any_element()
            }
            CodeOverlay::RecentFiles => self.render_recent_files_modal(cx).into_any_element(),
            CodeOverlay::GoToLine => self.render_goto_line_modal(cx).into_any_element(),
            CodeOverlay::CreateBranch => self.render_create_branch_modal(cx).into_any_element(),
            CodeOverlay::CreateStash => self.render_create_stash_modal(cx).into_any_element(),
            CodeOverlay::BuildSettings => self.render_build_settings_modal(cx).into_any_element(),
            CodeOverlay::RunMavenGoal => self.render_run_maven_goal_modal(cx).into_any_element(),
            CodeOverlay::Locations { title, items } => self
                .render_locations_modal(title, items, cx)
                .into_any_element(),
        };

        let build_path_picker_modal = if is_build_settings {
            self.build
                .path_picker
                .as_ref()
                .map(|picker| self.render_build_path_picker_modal(picker, cx).into_any_element())
        } else {
            None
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
            .when_some(build_path_picker_modal, |backdrop, picker_dialog| {
                backdrop.child(
                    modal_backdrop("code-build-picker-backdrop")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_build_path_picker(cx);
                            }),
                        )
                        .child(picker_dialog),
                )
            })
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
                    .text_size(crate::theme::text_caption())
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
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(c(CTA_FG))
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
                                                    .text_size(crate::theme::text_caption())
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
                                                    .text_size(crate::theme::text_micro())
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
                    .text_size(crate::theme::text_caption())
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
                            .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child("打开工作区"),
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                            .text_size(crate::theme::text_micro())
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
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("搜索中..."),
                        )
                    })
                    .when(!self.search_loading && self.search_results.is_empty(), |d| {
                        d.child(
                            div()
                                .py_8()
                                .text_center()
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                    badge_glyph("S", crate::theme::ACCENT_BLUE_BG, TREE_FILE_JVM, true)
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
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                .text_size(crate::theme::text_caption())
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
                                        .text_size(crate::theme::text_micro())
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("暂无匹配的最近打开文件。"),
                        )
                    })
                    .children(items.into_iter().enumerate().map(|(ix, path)| {
                        let is_selected = ix == selected_idx;
                        let name = file_name_of(&path);
                        let rel = ws_root
                            .as_ref()
                            .and_then(|r| super::strip_workspace_prefix(&path, r))
                            .and_then(|rel| rel.rsplit_once('/').map(|(parent, _)| parent.to_owned()))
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
                            .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                    .text_size(crate::theme::text_caption())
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
                    .text_size(crate::theme::text_ui()).line_height(crate::theme::lh_ui())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child("跳转到行:列"),
            )
            .child(form_input(
                &self.goto_line_input,
                self.overlay_error.is_some(),
            ))
            .when_some(self.overlay_error.as_ref(), |d, err| {
                d.child(div().text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption()).text_color(c(ACCENT_RED)).child(err.clone()))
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
                    .px_3()
                    .py_2p5()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("↑↓ 选择 · Enter 跳转 · Esc 关闭"),
                    ),
            )
            .child(
                div()
                    .max_h(px(400.0))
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
                        let rel = if cand
                            .location
                            .uri
                            .as_deref()
                            .is_some_and(aio_code::ide_core::is_virtual_uri)
                        {
                            cand.location.uri.clone().unwrap_or_default()
                        } else {
                            ws_root
                                .as_ref()
                                .and_then(|r| super::strip_workspace_prefix(&path_buf, r))
                                .unwrap_or_else(|| super::format_clean_host_path(&path_buf))
                        };
                        let preview = cand.preview.clone();
                        let row_h = if preview.is_some() { 44.0 } else { 30.0 };

                        div()
                            .id(SharedString::from(format!("code-nav-loc-{ix}")))
                            .h(px(row_h))
                            .flex_shrink_0()
                            .px_2p5()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if is_selected { c(BG_ACTIVE) } else { c(BG_PANEL) })
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap_0p5()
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
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(format!("{name}:{line_1}")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .truncate()
                                            .child(rel),
                                    ),
                            )
                            .when_some(preview, |row, code_line| {
                                row.child(
                                    div()
                                        .w_full()
                                        .min_w_0()
                                        .pl(px(21.0))
                                        .truncate()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .child(code_line),
                                )
                            })
                    })),
            )
    }
}
