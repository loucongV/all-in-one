//! Focused `Git` Log island supporting Bottom & Right docking aligned with Vibrancy Obsidian / Light Mist:
//! - Single header in Bottom mode (`38px`); 2-row compact header in Right mode (`40px` SUBBAR_HEIGHT + filter row).
//! - Searchable upward/downward Branch Popover (replacing the old left branch sidebar).
//! - Clean 2-part layout: Commits (`BG_CANVAS`, 32px rows with left accent focus bar) +
//!   Commit Summary & Changed Files (`BG_SIDEBAR`), side-by-side in Bottom dock and stacked in Right dock.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px, uniform_list,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;

use super::{GitLogDockSide, git_kind_color};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, BG_CARD,
    BG_HOVER, BG_INPUT, BG_SIDEBAR, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_LG, RADIUS_MD,
    RADIUS_SM, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, tip,
};
use crate::views::code::{CodePanelResizeTarget, CodeWorkbenchView, EditorPane};

impl CodeWorkbenchView {
    pub(crate) fn render_git_log_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dock_side = self.git.log_dock_side;
        let is_right = dock_side == GitLogDockSide::Right;
        let popover_anchor = if is_right {
            Anchor::TopLeft
        } else {
            Anchor::BottomLeft
        };

        let active_repo = self.git.active_repo().cloned();
        let active_branch_name = self
            .git
            .active_snapshot()
            .map(|s| s.branch.display_name())
            .unwrap_or_else(|| "HEAD".to_owned());
        let selected_commit = self
            .git
            .selected_commit_hash
            .as_deref()
            .and_then(|h| self.git.log_commits.iter().find(|c| c.hash == h))
            .cloned();

        let branch_scope_label = if let Some(ref br) = self.git.log_branch_filter {
            br.clone()
        } else if self.git.log_all_branches {
            "全部分支".to_owned()
        } else {
            active_branch_name
        };

        let active_repo_name = active_repo
            .as_ref()
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "选择仓库".to_owned());
        let repo_items: Vec<(String, std::path::PathBuf, bool)> = self
            .git
            .repos
            .iter()
            .map(|repo| {
                let is_active = active_repo
                    .as_ref()
                    .is_some_and(|r| r.host_root == repo.host_root);
                (repo.name.clone(), repo.host_root.clone(), is_active)
            })
            .collect();
        let weak_view = cx.entity().downgrade();

        let repo_picker = (self.git.repos.len() > 1).then(|| {
            let items = repo_items.clone();
            let view = weak_view.clone();
            Popover::new("code-log-repo-popover")
                .anchor(popover_anchor)
                .appearance(false)
                .trigger(
                    Button::new("code-log-repo-dropdown-trigger")
                        .ghost()
                        .xsmall()
                        .compact()
                        .h(px(26.0))
                        .px_2()
                        .rounded(px(RADIUS_SM))
                        .tooltip("切换 Git 仓库")
                        .child(
                            div()
                                .max_w(px(if is_right { 125.0 } else { 190.0 }))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    icon(IconName::Folder, 12.0)
                                        .flex_shrink_0()
                                        .text_color(c(TEXT_SECONDARY)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(active_repo_name.clone()),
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
                    let items_c = items.clone();
                    let view_c = view.clone();
                    crate::ui::menu_panel()
                        .w(px(240.0))
                        .when(is_right, |p| p.mt_1())
                        .when(!is_right, |p| p.mb_1())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("code-log-repo-list")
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
                                    move |(ix, (name, root, is_active))| {
                                        let pop_item = pop.clone();
                                        let view_item = view_c.clone();
                                        crate::ui::menu_item_row(
                                            SharedString::from(format!("code-log-repo-opt-{ix}")),
                                            is_active,
                                        )
                                        .w_full()
                                        .on_click(move |_, window, cx| {
                                            pop_item.update(cx, |st, cx| {
                                                st.dismiss(window, cx);
                                            });
                                            let r = root.clone();
                                            let _ = view_item.update(cx, |this, cx| {
                                                this.git.log_branch_filter = None;
                                                this.select_active_git_repo(r, cx);
                                            });
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(if is_active {
                                                    c(ACCENT_BLUE)
                                                } else {
                                                    c(TEXT_PRIMARY)
                                                })
                                                .child(name),
                                        )
                                        .when(is_active, |row| {
                                            row.child(
                                                icon(IconName::Check, 11.5)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                        })
                                    },
                                )),
                                ),
                        )
                })
                .into_any_element()
        });

        let branch_picker = self.render_log_branch_popover(
            popover_anchor,
            is_right,
            branch_scope_label,
            weak_view,
        );

        let search_box = div()
            .when(is_right, |d| d.flex_1().min_w_0())
            .when(!is_right, |d| d.w(px(230.0)))
            .h(px(26.0))
            .rounded(px(RADIUS_MD))
            .bg(c(BG_INPUT))
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .shadow(crate::ui::control_inset_shadow())
            .px_2()
            .flex()
            .items_center()
            .gap_1p5()
            .child(icon(IconName::Search, 12.0).text_color(c(TEXT_MUTED)))
            .child(
                Input::new(&self.git.log_search_input)
                    .xsmall()
                    .w_full()
                    .appearance(false)
                    .bordered(false),
            );

        let (dock_icon, dock_tip) = match dock_side {
            GitLogDockSide::Bottom => (IconName::PanelRight, "停靠到右侧栏"),
            GitLogDockSide::Right => (IconName::PanelBottom, "停靠到底部栏"),
        };

        let window_controls = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                crate::ui::icon_action_trigger("code-git-log-dock-side-toggle", false)
                    .tooltip(tip(dock_tip))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git.log_dock_side = match this.git.log_dock_side {
                            GitLogDockSide::Bottom => GitLogDockSide::Right,
                            GitLogDockSide::Right => GitLogDockSide::Bottom,
                        };
                        cx.notify();
                    }))
                    .child(icon(dock_icon, 13.5)),
            )
            .child(
                crate::ui::icon_action_trigger("code-git-log-close", false)
                    .tooltip(tip("收起 Git 日志 (Alt+9)"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.git.log_open = false;
                        cx.notify();
                    }))
                    .child(icon(IconName::Minus, 13.5)),
            );

        let header = if !is_right {
            div()
                .h(px(38.0))
                .w_full()
                .flex_shrink_0()
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .px_3()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .flex_shrink_0()
                                .mr_1()
                                .child(icon(IconName::GitGraph, 13.5).text_color(c(ACCENT_BLUE)))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(c(TEXT_PRIMARY))
                                        .child("Git 日志"),
                                ),
                        )
                        .when_some(repo_picker, |row, picker| {
                            row.child(picker).child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(BORDER_STRONG))
                                    .child("/"),
                            )
                        })
                        .child(branch_picker),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .flex_shrink_0()
                        .child(search_box)
                        .child(window_controls),
                )
        } else {
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .child(
                    // Pixel-aligned with Code island's 40px SUBBAR_HEIGHT
                    div()
                        .h(px(SUBBAR_HEIGHT))
                        .w_full()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .px_3()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .flex_shrink_0()
                                        .child(
                                            icon(IconName::GitGraph, 13.5)
                                                .text_color(c(ACCENT_BLUE)),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child("Git 日志"),
                                        ),
                                )
                                .when_some(repo_picker, |row, picker| {
                                    row.child(picker).child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(BORDER_STRONG))
                                            .child("/"),
                                    )
                                })
                                .child(branch_picker),
                        )
                        .child(window_controls),
                )
                .child(
                    div()
                        .h(px(38.0))
                        .w_full()
                        .flex_shrink_0()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .px_3()
                        .flex()
                        .items_center()
                        .child(search_box),
                )
        };

        div()
            .when(is_right, |d| d.w(px(self.git.log_right_width)).h_full())
            .when(!is_right, |d| d.h(px(self.git.log_height)).w_full())
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            // Body: Side-by-side in Bottom dock; stacked top/bottom in Right dock
            .child(if !is_right {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(self.render_git_log_commits_column(false, cx))
                    .child(self.render_panel_resize_handle(
                        "code-resize-git-log-right",
                        CodePanelResizeTarget::GitLogRightPane,
                        self.git.log_details_width,
                        true,
                        cx,
                    ))
                    .child(self.render_git_log_details_column(
                        active_repo.as_ref(),
                        selected_commit.as_ref(),
                        false,
                        cx,
                    ))
            } else {
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(self.render_git_log_commits_column(true, cx))
                    .child(self.render_panel_resize_handle(
                        "code-resize-git-log-right-details",
                        CodePanelResizeTarget::GitLogRightDetailsPane,
                        self.git.log_right_details_height,
                        false,
                        cx,
                    ))
                    .child(self.render_git_log_details_column(
                        active_repo.as_ref(),
                        selected_commit.as_ref(),
                        true,
                        cx,
                    ))
            })
    }

    fn render_log_branch_popover(
        &self,
        anchor: Anchor,
        is_right: bool,
        branch_scope_label: String,
        weak_view: gpui::WeakEntity<Self>,
    ) -> AnyElement {
        let branch_input = self.git.log_branch_filter_input.clone();
        let active_filter = self.git.log_branch_filter.clone();
        let all_branches = self.git.log_all_branches;
        let branches_snapshot = self.git.branches.clone();

        Popover::new("code-git-log-branch-popover")
            .anchor(anchor)
            .appearance(false)
            .trigger(
                Button::new("code-git-log-branch-chip")
                    .ghost()
                    .xsmall()
                    .compact()
                    .h(px(26.0))
                    .px_2()
                    .rounded(px(RADIUS_SM))
                    .tooltip("切换筛选分支")
                    .child(
                        div()
                            .max_w(px(if is_right { 130.0 } else { 220.0 }))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                icon(IconName::GitBranch, 12.0)
                                    .flex_shrink_0()
                                    .text_color(if active_filter.is_some() || all_branches {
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
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(branch_scope_label),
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
                let query = branch_input.read(cx).value().trim().to_lowercase();
                let is_head_selected = active_filter.is_none() && !all_branches;
                let is_all_selected = active_filter.is_none() && all_branches;
                let local: Vec<_> = branches_snapshot
                    .iter()
                    .filter(|b| !b.is_remote)
                    .filter(|b| query.is_empty() || b.name.to_lowercase().contains(&query))
                    .cloned()
                    .collect();
                let remote: Vec<_> = branches_snapshot
                    .iter()
                    .filter(|b| b.is_remote)
                    .filter(|b| query.is_empty() || b.name.to_lowercase().contains(&query))
                    .cloned()
                    .collect();

                let view_head = weak_view.clone();
                let pop_head = pop.clone();
                let view_all = weak_view.clone();
                let pop_all = pop.clone();

                crate::ui::menu_panel()
                    .w(px(280.0))
                    .when(is_right, |p| p.mt_1())
                    .when(!is_right, |p| p.mb_1())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .child(
                        div().px_1().pb_1().child(
                            div()
                                .h(px(26.0))
                                .rounded(px(RADIUS_MD))
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .shadow(crate::ui::control_inset_shadow())
                                .px_2()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(icon(IconName::Search, 11.5).text_color(c(TEXT_MUTED)))
                                .child(
                                    Input::new(&branch_input)
                                        .xsmall()
                                        .w_full()
                                        .appearance(false)
                                        .bordered(false),
                                ),
                        ),
                    )
                    .child(
                        div()
                            .id("code-git-log-branch-dropdown-list")
                            .w_full()
                            .max_h(px(260.0))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                crate::ui::menu_item_row("code-log-br-opt-head", is_head_selected)
                                    .w_full()
                                    .on_click(move |_, window, cx| {
                                        pop_head.update(cx, |st, cx| {
                                            st.dismiss(window, cx);
                                        });
                                        let _ = view_head.update(cx, |this, cx| {
                                            this.git.log_branch_filter = None;
                                            this.git.log_all_branches = false;
                                            this.refresh_git_log(cx);
                                        });
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                icon(IconName::GitBranch, 12.0)
                                                    .text_color(c(ACCENT_AMBER)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("当前分支 (HEAD)"),
                                            ),
                                    )
                                    .when(is_head_selected, |r| {
                                        r.child(
                                            icon(IconName::Check, 11.5)
                                                .text_color(c(ACCENT_BLUE)),
                                        )
                                    }),
                            )
                            .child(
                                crate::ui::menu_item_row("code-log-br-opt-all", is_all_selected)
                                    .w_full()
                                    .on_click(move |_, window, cx| {
                                        pop_all.update(cx, |st, cx| {
                                            st.dismiss(window, cx);
                                        });
                                        let _ = view_all.update(cx, |this, cx| {
                                            this.git.log_branch_filter = None;
                                            this.git.log_all_branches = true;
                                            this.refresh_git_log(cx);
                                        });
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                icon(IconName::GitGraph, 12.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("全部分支"),
                                            ),
                                    )
                                    .when(is_all_selected, |r| {
                                        r.child(
                                            icon(IconName::Check, 11.5)
                                                .text_color(c(ACCENT_BLUE)),
                                        )
                                    }),
                            )
                            .when(!local.is_empty(), |col| {
                                col.child(crate::ui::menu_divider())
                                    .child(crate::ui::menu_section_header("本地分支", None))
                                    .children(local.into_iter().enumerate().map(|(ix, br)| {
                                        let selected =
                                            active_filter.as_deref() == Some(br.name.as_str());
                                        let bname = br.name.clone();
                                        let pop_i = pop.clone();
                                        let view_i = weak_view.clone();
                                        crate::ui::menu_item_row(
                                            SharedString::from(format!("code-log-br-local-{ix}")),
                                            selected,
                                        )
                                        .w_full()
                                        .on_click(move |_, window, cx| {
                                            pop_i.update(cx, |st, cx| {
                                                st.dismiss(window, cx);
                                            });
                                            let target = bname.clone();
                                            let _ = view_i.update(cx, |this, cx| {
                                                this.git.log_branch_filter = Some(target);
                                                this.git.log_all_branches = false;
                                                this.refresh_git_log(cx);
                                            });
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    icon(IconName::GitBranch, 11.5)
                                                        .flex_shrink_0()
                                                        .text_color(if br.is_current {
                                                            c(ACCENT_AMBER)
                                                        } else {
                                                            c(TEXT_MUTED)
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .font_family("JetBrains Mono")
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(if selected {
                                                            c(ACCENT_BLUE)
                                                        } else {
                                                            c(TEXT_PRIMARY)
                                                        })
                                                        .child(br.name),
                                                ),
                                        )
                                        .when(selected, |r| {
                                            r.child(
                                                icon(IconName::Check, 11.5)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                        })
                                    }))
                            })
                            .when(!remote.is_empty(), |col| {
                                col.child(crate::ui::menu_divider())
                                    .child(crate::ui::menu_section_header("远程分支", None))
                                    .children(remote.into_iter().enumerate().map(|(ix, br)| {
                                        let selected =
                                            active_filter.as_deref() == Some(br.name.as_str());
                                        let bname = br.name.clone();
                                        let pop_i = pop.clone();
                                        let view_i = weak_view.clone();
                                        crate::ui::menu_item_row(
                                            SharedString::from(format!("code-log-br-remote-{ix}")),
                                            selected,
                                        )
                                        .w_full()
                                        .on_click(move |_, window, cx| {
                                            pop_i.update(cx, |st, cx| {
                                                st.dismiss(window, cx);
                                            });
                                            let target = bname.clone();
                                            let _ = view_i.update(cx, |this, cx| {
                                                this.git.log_branch_filter = Some(target);
                                                this.git.log_all_branches = false;
                                                this.refresh_git_log(cx);
                                            });
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    icon(IconName::GitBranch, 11.5)
                                                        .flex_shrink_0()
                                                        .text_color(c(TEXT_MUTED)),
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .font_family("JetBrains Mono")
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(if selected {
                                                            c(ACCENT_BLUE)
                                                        } else {
                                                            c(TEXT_SECONDARY)
                                                        })
                                                        .child(br.name),
                                                ),
                                        )
                                        .when(selected, |r| {
                                            r.child(
                                                icon(IconName::Check, 11.5)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                        })
                                    }))
                            }),
                            ),
                    )
            })
            .into_any_element()
    }

    fn render_git_log_commits_column(
        &self,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!compact, |d| d.h_full())
            .when(compact, |d| d.w_full())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(if self.git.log_commits.is_empty() {
                div()
                    .flex_1()
                    .min_h_0()
                    .p_6()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::theme::text_caption())
                    .text_color(c(TEXT_MUTED))
                    .child(if self.git.log_loading {
                        "正在加载提交历史..."
                    } else {
                        "暂无匹配的提交记录"
                    })
                    .into_any_element()
            } else {
                uniform_list(
                    "code-git-log-list",
                    self.git.log_commits.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .filter_map(|ix| {
                                let commit = this.git.log_commits.get(ix)?;
                                let is_selected = this.git.selected_commit_hash.as_deref()
                                    == Some(commit.hash.as_str());
                                let is_merge = commit.parents.len() > 1;
                                let is_head = commit.refs.iter().any(|r| r.contains("HEAD"));
                                let node_color = if is_head {
                                    ACCENT_GREEN
                                } else if is_merge {
                                    ACCENT_AMBER
                                } else {
                                    ACCENT_BLUE
                                };
                                let lead_ref = (!compact).then(|| commit.refs.first().cloned()).flatten();
                                let hash = commit.hash.clone();
                                Some(
                                    div()
                                        .w_full()
                                        .px_2()
                                        .py(px(1.5))
                                        .child(
                                            crate::ui::sidebar_selectable_row(
                                                SharedString::from(format!("code-git-commit-{ix}")),
                                                is_selected,
                                            )
                                            .h(px(30.0))
                                            .pl_2p5()
                                            .pr_2p5()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_git_log_commit(hash.clone(), cx);
                                            }))
                                            // Refined subtle commit rail node
                                            .child(
                                                div()
                                                    .relative()
                                                    .w(px(12.0))
                                                    .h_full()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .w(px(1.5))
                                                            .bg(c(BORDER_SUBTLE)),
                                                    )
                                                    .child(
                                                        div()
                                                            .relative()
                                                            .w(px(6.5))
                                                            .h(px(6.5))
                                                            .rounded_full()
                                                            .bg(c(node_color)),
                                                    ),
                                            )
                                            // Primary focus: Commit subject + optional soft badge in Bottom mode
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(if compact {
                                                                crate::theme::text_caption()
                                                            } else {
                                                                crate::theme::text_ui()
                                                            })
                                                            .font_weight(if is_selected {
                                                                gpui::FontWeight::MEDIUM
                                                            } else {
                                                                gpui::FontWeight::NORMAL
                                                            })
                                                            .text_color(if is_selected {
                                                                c(TEXT_PRIMARY)
                                                            } else if is_merge {
                                                                c(TEXT_MUTED)
                                                            } else {
                                                                c(TEXT_PRIMARY)
                                                            })
                                                            .child(commit.subject.clone()),
                                                    )
                                                    .when_some(lead_ref, |row, ref_label| {
                                                        row.child(render_soft_ref_pill(
                                                            &ref_label,
                                                            true,
                                                        ))
                                                    }),
                                            )
                                            // Quiet secondary metadata: author + relative time
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .when(!compact, |row| {
                                                        row.child(
                                                            div()
                                                                .max_w(px(76.0))
                                                                .truncate()
                                                                .child(commit.author.clone()),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .w(px(if compact { 62.0 } else { 74.0 }))
                                                            .text_right()
                                                            .truncate()
                                                            .font_family("JetBrains Mono")
                                                            .child(commit.relative_time.clone()),
                                                    ),
                                            ),
                                        ),
                                )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .py_1()
                .track_scroll(&self.git.log_scroll)
                .into_any_element()
            })
    }

    fn render_git_log_details_column(
        &self,
        active_repo: Option<&aio_code::GitRepoInfo>,
        selected_commit: Option<&aio_code::GitCommitEntry>,
        stacked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let repo_root = active_repo
            .map(|r| r.host_root.clone())
            .unwrap_or_default();

        div()
            .when(!stacked, |d| {
                d.w(px(self.git.log_details_width))
                    .h_full()
                    .rounded_br(px(RADIUS_LG - 1.0))
            })
            .when(stacked, |d| {
                d.h(px(self.git.log_right_details_height))
                    .w_full()
                    .rounded_bl(px(RADIUS_LG - 1.0))
                    .rounded_br(px(RADIUS_LG - 1.0))
            })
            .flex_shrink_0()
            .bg(c(BG_SIDEBAR))
            .flex()
            .flex_col()
            .overflow_hidden()
            .when_none(&selected_commit, |d| {
                d.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child("选择提交查看变更文件"),
                )
            })
            .when_some(selected_commit.cloned(), |d, commit| {
                let file_count = self.git.selected_commit_files.len();
                d
                    // Top: Clean Commit Summary Card (natural top-down reading flow, wrapped refs never clip)
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_3()
                            .py_2p5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui())
                                    .line_height(crate::theme::lh_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(commit.subject.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(
                                        div()
                                            .font_family("JetBrains Mono")
                                            .text_color(c(ACCENT_BLUE))
                                            .child(commit.short_hash.clone()),
                                    )
                                    .child("·")
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(c(TEXT_SECONDARY))
                                            .child(commit.author.clone()),
                                    )
                                    .child("·")
                                    .child(commit.relative_time.clone()),
                            )
                            .when(!commit.refs.is_empty(), |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .children(
                                            commit
                                                .refs
                                                .iter()
                                                .take(4)
                                                .map(|r| render_soft_ref_pill(r, false)),
                                        ),
                                )
                            }),
                    )
                    // Changed files sub-heading
                    .child(
                        div()
                            .flex_shrink_0()
                            .px_3()
                            .pt_2()
                            .pb_1()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_micro())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_MUTED))
                                    .child("变更文件"),
                            )
                            .child(
                                div()
                                    .font_family("JetBrains Mono")
                                    .text_size(crate::theme::text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(file_count.to_string()),
                            ),
                    )
                    // Scrollable changed files list (click to open Side-by-Side Diff)
                    .child(
                        div()
                            .id("code-git-log-files")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px_1p5()
                            .pb_2()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .when(self.git.selected_commit_files_loading, |f| {
                                f.child(
                                    div()
                                        .p_3()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("加载变更文件..."),
                                )
                            })
                            .children(self.git.selected_commit_files.iter().enumerate().map(
                                |(ix, f)| {
                                    let kind_color = git_kind_color(f.status);
                                    let (fname, dir) = match f.rel_path.rsplit_once('/') {
                                        Some((d, n)) => (n.to_owned(), Some(d.to_owned())),
                                        None => (f.rel_path.clone(), None),
                                    };
                                    let root = repo_root.clone();
                                    let rel = f.rel_path.clone();
                                    let rel_tip = f.rel_path.clone();
                                    let hash = commit.hash.clone();
                                    let short = commit.short_hash.clone();
                                    let open_path = self
                                        .git
                                        .repo_by_root(&repo_root)
                                        .map(|r| r.host_file_path(&f.rel_path))
                                        .unwrap_or_else(|| repo_root.join(&f.rel_path));
                                    let can_open_source =
                                        f.status != aio_code::GitFileKind::Deleted;
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-git-commit-file-{ix}"
                                        )))
                                        .group("git-log-file-row")
                                        .h(px(28.0))
                                        .px_2()
                                        .rounded(px(RADIUS_SM))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .tooltip(move |window, cx| {
                                            gpui_component::tooltip::Tooltip::new(rel_tip.clone())
                                                .build(window, cx)
                                        })
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_commit_diff(
                                                root.clone(),
                                                hash.clone(),
                                                short.clone(),
                                                rel.clone(),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .w(px(14.0))
                                                .flex_shrink_0()
                                                .font_family("JetBrains Mono")
                                                .text_size(crate::theme::text_micro())
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(c(kind_color))
                                                .child(f.status.short_code()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(fname),
                                        )
                                        .when_some(dir, |row, d| {
                                            row.child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(crate::theme::text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(d),
                                            )
                                        })
                                        .when(can_open_source, |row| {
                                            row.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-git-commit-file-open-{ix}"
                                                    )))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .flex_shrink_0()
                                                    .rounded_sm()
                                                    .invisible()
                                                    .group_hover("git-log-file-row", |s| {
                                                        s.visible()
                                                    })
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .tooltip(tip("打开源文件"))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.open_file(
                                                                open_path.clone(),
                                                                EditorPane::Primary,
                                                                None,
                                                                true,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        icon(IconName::FileCode, 11.5)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                        })
                                },
                            )),
                    )
            })
    }
}

/// Restrained soft-tinted Git ref badge (zero loud neon border boxes).
fn render_soft_ref_pill(ref_label: &str, compact: bool) -> impl IntoElement {
    let is_head = ref_label.contains("HEAD");
    let is_remote = ref_label.starts_with("origin/") || ref_label.contains('/');
    let (bg, fg) = if is_head {
        (ACCENT_GREEN_BG, ACCENT_GREEN)
    } else if is_remote {
        (ACCENT_BLUE_BG, ACCENT_BLUE)
    } else {
        (BG_CARD, TEXT_SECONDARY)
    };
    let clean_text = if compact {
        ref_label
            .strip_prefix("HEAD -> ")
            .unwrap_or(ref_label)
            .to_owned()
    } else {
        ref_label.to_owned()
    };

    div()
        .px_1p5()
        .py(px(1.0))
        .rounded(px(4.0))
        .flex_shrink_0()
        .max_w(px(if compact { 130.0 } else { 220.0 }))
        .truncate()
        .bg(c(bg))
        .font_family("JetBrains Mono")
        .text_size(crate::theme::text_micro())
        .text_color(c(fg))
        .child(clean_text)
}
