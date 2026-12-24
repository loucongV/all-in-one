//! IDEA-style 3-column collapsible bottom `Git` Log tool window:
//! - Left column: Branch filter tree (`HEAD (Current Branch)`, `Local` with `/` folders, `Remote`)
//! - Center column: Commit graph rail + commit messages + ref badges + author + time
//! - Right column: Vertically split Changed Files list (top, click for Side-by-Side Diff)
//!   + Commit details card (bottom: subject, hash, author, date, refs).

use aio_code::GitBranchItem;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, uniform_list,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;

use super::branches_modal::{BranchTreeNode, build_branch_tree};
use super::{git_kind_color, ref_badge_color};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    TREE_ROW_HOVER_BG, TREE_ROW_SELECTED_BG, c, icon, tip,
};
use crate::views::code::{CodePanelResizeTarget, CodeWorkbenchView};

impl CodeWorkbenchView {
    pub(crate) fn render_git_log_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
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

        let branch_tab_label = if let Some(ref br) = self.git.log_branch_filter {
            format!("Log: {br}")
        } else if self.git.log_all_branches {
            "Log: All Branches".to_owned()
        } else {
            format!("Log: {active_branch_name}")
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

        div()
            .h(px(self.git.log_height))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top window strip: `Git` | `Log: <branch>` | compact Repo dropdown (when multi-repo) | right controls
            .child(
                div()
                    .h(px(30.0))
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
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_shrink_0()
                                    .child(icon(IconName::GitGraph, 12.5).text_color(c(ACCENT_BLUE)))
                                    .child(
                                        div()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child("Git"),
                                    ),
                            )
                            .when(self.git.repos.len() > 1, |d| {
                                let items = repo_items.clone();
                                let view = weak_view.clone();
                                d.child(
                                    Popover::new("code-log-repo-popover")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("code-log-repo-dropdown-trigger")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .w(px(260.0))
                                                .h(px(22.0))
                                                .px_2()
                                                .rounded_sm()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .tooltip("切换当前查看的 Git 仓库")
                                                .child(
                                                    div()
                                                        .w_full()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1()
                                                                .child(
                                                                    icon(IconName::Folder, 11.0)
                                                                        .text_color(c(ACCENT_BLUE)),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .text_size(crate::theme::text_caption())
                                                                        .text_color(c(TEXT_PRIMARY))
                                                                        .child(active_repo_name),
                                                                ),
                                                        )
                                                        .child(
                                                            icon(IconName::ChevronDown, 10.5)
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let pop = cx.entity();
                                            let items_c = items.clone();
                                            let view_c = view.clone();
                                            crate::ui::menu_panel()
                                                .w(px(268.0))
                                                .max_h(px(260.0))
                                                .children(items_c.into_iter().enumerate().map(
                                                    move |(ix, (name, root, is_active))| {
                                                        let pop_item = pop.clone();
                                                        let view_item = view_c.clone();
                                                        crate::ui::menu_item_row(
                                                            SharedString::from(format!(
                                                                "code-log-repo-opt-{ix}"
                                                            )),
                                                            is_active,
                                                        )
                                                        .w_full()
                                                        .on_click(move |_, window, cx| {
                                                                pop_item.update(cx, |st, cx| {
                                                                    st.dismiss(window, cx);
                                                                });
                                                                let r = root.clone();
                                                                let _ = view_item.update(
                                                                    cx,
                                                                    |this, cx| {
                                                                        this.git.log_branch_filter =
                                                                            None;
                                                                        this.select_active_git_repo(
                                                                            r, cx,
                                                                        );
                                                                    },
                                                                );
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
                                                ))
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded_md()
                                    .bg(c(BG_ACTIVE))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(branch_tab_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("code-git-log-branches-toggle")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if self.git.log_show_branches_pane {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_CHROME)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("显示 / 隐藏左侧分支筛选树"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.log_show_branches_pane =
                                            !this.git.log_show_branches_pane;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::GitBranch, 12.0).text_color(
                                        if self.git.log_show_branches_pane {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        },
                                    )),
                            )
                            .child(
                                div()
                                    .id("code-git-log-height-toggle")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("切换面板高度"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.log_height = if this.git.log_height < 340.0 {
                                            420.0
                                        } else {
                                            290.0
                                        };
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::ChevronsUpDown, 12.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-git-log-refresh")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("刷新提交日志与分支"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git_branches(cx);
                                        this.refresh_git_log(cx);
                                    }))
                                    .child(
                                        icon(IconName::RefreshCw, 12.0)
                                            .text_color(if self.git.log_loading {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-git-log-close")
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("收起 Git 日志"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.log_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Minus, 12.0).text_color(c(TEXT_SECONDARY))),
                            ),
                    ),
            )
            // IDEA 3-Column Body with draggable splitters on BOTH left and right panes
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    // Column 1: Left Branch Filter Tree (resizable!)
                    .when(self.git.log_show_branches_pane, |d| {
                        d.child(self.render_git_log_branches_column(cx)).child(
                            self.render_panel_resize_handle(
                                "code-resize-git-log-left",
                                CodePanelResizeTarget::GitLogLeftPane,
                                self.git.log_branches_width,
                                true,
                                cx,
                            ),
                        )
                    })
                    // Column 2: Middle Commit Graph & List (`flex_1`)
                    .child(self.render_git_log_commits_column(&active_branch_name, cx))
                    // Draggable splitter between Commit List and Right Details pane
                    .child(self.render_panel_resize_handle(
                        "code-resize-git-log-right",
                        CodePanelResizeTarget::GitLogRightPane,
                        self.git.log_details_width,
                        true,
                        cx,
                    ))
                    // Column 3: Right Changed Files (top) + Commit Metadata Card (bottom), resizable!
                    .child(self.render_git_log_details_column(
                        active_repo.as_ref(),
                        selected_commit.as_ref(),
                        cx,
                    )),
            )
    }

    fn render_git_log_branches_column(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self
            .git
            .log_branch_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let local_branches: Vec<&GitBranchItem> = self
            .git
            .branches
            .iter()
            .filter(|b| !b.is_remote)
            .filter(|b| query.is_empty() || b.name.to_lowercase().contains(&query))
            .collect();
        let remote_branches: Vec<&GitBranchItem> = self
            .git
            .branches
            .iter()
            .filter(|b| b.is_remote)
            .filter(|b| query.is_empty() || b.name.to_lowercase().contains(&query))
            .collect();
        let local_tree = build_branch_tree("log-local", &local_branches);
        let remote_tree = build_branch_tree("log-remote", &remote_branches);

        let is_head_selected = self.git.log_branch_filter.is_none() && !self.git.log_all_branches;
        let is_all_selected = self.git.log_branch_filter.is_none() && self.git.log_all_branches;
        let local_collapsed =
            query.is_empty() && self.git.collapsed_branch_sections.contains("log-local");
        let remote_collapsed =
            query.is_empty() && self.git.collapsed_branch_sections.contains("log-remote");

        div()
            .w(px(self.git.log_branches_width))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_CHROME))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top search bar (`Branch or tag`)
            .child(
                div()
                    .h(px(30.0))
                    .px_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .h(px(22.0))
                            .rounded_sm()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .px_1p5()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon(IconName::Search, 11.0).text_color(c(TEXT_MUTED)))
                            .child(
                                Input::new(&self.git.log_branch_filter_input)
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    ),
            )
            // Scrollable branch filter tree
            .child(
                div()
                    .id("code-git-log-branch-tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py_1()
                    .child(
                        div()
                            .id("code-log-br-head")
                            .h(px(24.0))
                            .px_2p5()
                            .mx_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if is_head_selected {
                                c(TREE_ROW_SELECTED_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if is_head_selected {
                                    c(TREE_ROW_SELECTED_BG)
                                } else {
                                    c(TREE_ROW_HOVER_BG)
                                })
                            })
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git.log_branch_filter = None;
                                this.git.log_all_branches = false;
                                this.refresh_git_log(cx);
                            }))
                            .child(icon(IconName::GitBranch, 11.5).text_color(c(ACCENT_AMBER)))
                            .child("HEAD (Current Branch)"),
                    )
                    .child(
                        div()
                            .id("code-log-br-all")
                            .h(px(24.0))
                            .px_2p5()
                            .mx_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if is_all_selected {
                                c(TREE_ROW_SELECTED_BG)
                            } else {
                                c(BG_CHROME)
                            })
                            .hover(|s| {
                                s.bg(if is_all_selected {
                                    c(TREE_ROW_SELECTED_BG)
                                } else {
                                    c(TREE_ROW_HOVER_BG)
                                })
                            })
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git.log_branch_filter = None;
                                this.git.log_all_branches = true;
                                this.refresh_git_log(cx);
                            }))
                            .child(icon(IconName::GitGraph, 11.5).text_color(c(ACCENT_BLUE)))
                            .child("All Branches"),
                    )
                    .when(!local_tree.is_empty(), |d| {
                        d.child(self.render_log_branch_section(
                            "log-local",
                            "Local",
                            local_collapsed,
                            cx,
                        ))
                        .when(!local_collapsed, |col| {
                            col.children(local_tree.iter().map(|node| {
                                self.render_log_branch_node(node, 0, !query.is_empty(), cx)
                            }))
                        })
                    })
                    .when(!remote_tree.is_empty(), |d| {
                        d.child(self.render_log_branch_section(
                            "log-remote",
                            "Remote",
                            remote_collapsed,
                            cx,
                        ))
                        .when(!remote_collapsed, |col| {
                            col.children(remote_tree.iter().map(|node| {
                                self.render_log_branch_node(node, 0, !query.is_empty(), cx)
                            }))
                        })
                    }),
            )
    }

    fn render_log_branch_section(
        &self,
        key: &'static str,
        title: &'static str,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id(SharedString::from(format!("code-log-bsec-{key}")))
            .h(px(23.0))
            .px_2()
            .mt_1()
            .cursor_pointer()
            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
            .flex()
            .items_center()
            .gap_1()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.git.collapsed_branch_sections.remove(key) {
                    this.git.collapsed_branch_sections.insert(key);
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
                    10.0,
                )
                .text_color(c(TEXT_MUTED)),
            )
            .child(
                div()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_SECONDARY))
                    .child(title),
            )
    }

    fn render_log_branch_node(
        &self,
        node: &BranchTreeNode,
        depth: usize,
        force_expand: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let indent = 14.0 + (depth as f32) * 14.0;
        match node {
            BranchTreeNode::Folder {
                key,
                name,
                contains_current,
                children,
            } => {
                let collapsed = !force_expand
                    && !*contains_current
                    && self.git.collapsed_branch_dirs.contains(key);
                let toggle_key = key.clone();
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("code-log-bdir-{key}")))
                            .h(px(23.0))
                            .pl(px(indent))
                            .pr_2()
                            .mx_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.git.collapsed_branch_dirs.remove(&toggle_key) {
                                    this.git.collapsed_branch_dirs.insert(toggle_key.clone());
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
                                    10.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            )
                            .child(icon(IconName::Folder, 12.0).text_color(c(TEXT_SECONDARY)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(name.clone()),
                            ),
                    )
                    .when(!collapsed, |col| {
                        col.children(children.iter().map(|child| {
                            self.render_log_branch_node(child, depth + 1, force_expand, cx)
                        }))
                    })
                    .into_any_element()
            }
            BranchTreeNode::Leaf { leaf_name, branch } => {
                let selected =
                    self.git.log_branch_filter.as_deref() == Some(branch.name.as_str());
                let filter_name = branch.name.clone();
                div()
                    .id(SharedString::from(format!("code-log-bleaf-{}", branch.full_ref)))
                    .h(px(23.0))
                    .pl(px(indent + 8.0))
                    .pr_2()
                    .mx_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(if selected {
                        c(TREE_ROW_SELECTED_BG)
                    } else {
                        c(BG_CHROME)
                    })
                    .hover(|s| {
                        s.bg(if selected {
                            c(TREE_ROW_SELECTED_BG)
                        } else {
                            c(TREE_ROW_HOVER_BG)
                        })
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.log_branch_filter = Some(filter_name.clone());
                        this.git.log_all_branches = false;
                        this.refresh_git_log(cx);
                    }))
                    .child(icon(IconName::GitBranch, 11.0).text_color(if branch.is_current {
                        c(ACCENT_AMBER)
                    } else {
                        c(TEXT_MUTED)
                    }))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::theme::text_caption())
                            .font_weight(if branch.is_current || selected {
                                gpui::FontWeight::MEDIUM
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if selected || branch.is_current {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_SECONDARY)
                            })
                            .child(leaf_name.clone()),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_git_log_commits_column(
        &self,
        active_branch_name: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_filter_label = if let Some(ref br) = self.git.log_branch_filter {
            format!("Branch: {br}")
        } else if self.git.log_all_branches {
            "Branch: All".to_owned()
        } else {
            format!("Branch: {active_branch_name}")
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_PANEL))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Middle column filter bar (`Text or hash` + `Branch: ...`)
            .child(
                div()
                    .h(px(30.0))
                    .px_2p5()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(220.0))
                            .h(px(22.0))
                            .rounded_sm()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .px_1p5()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(icon(IconName::Search, 11.0).text_color(c(TEXT_MUTED)))
                            .child(
                                Input::new(&self.git.log_search_input)
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        div()
                            .id("code-git-log-branch-chip")
                            .h(px(21.0))
                            .px_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("点击切换全部分支 / 当前分支"))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.git.log_branch_filter.is_some() {
                                    this.git.log_branch_filter = None;
                                    this.git.log_all_branches = false;
                                } else {
                                    this.git.log_all_branches = !this.git.log_all_branches;
                                }
                                this.refresh_git_log(cx);
                            }))
                            .child(
                                div()
                                    .max_w(px(210.0))
                                    .truncate()
                                    .child(active_filter_label),
                            ),
                    ),
            )
            // Scrollable Commit Graph + Rows (virtualized via uniform_list)
            .child(if self.git.log_commits.is_empty() {
                div()
                    .flex_1()
                    .min_h_0()
                    .p_6()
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
                    cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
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
                                let hash = commit.hash.clone();
                                Some(
                                    div()
                                        .id(SharedString::from(format!("code-git-commit-{ix}")))
                                        .h(px(26.0))
                                        .px_2()
                                        .cursor_pointer()
                                        .bg(if is_selected {
                                            c(TREE_ROW_SELECTED_BG)
                                        } else {
                                            c(BG_PANEL)
                                        })
                                        .hover(|s| {
                                            s.bg(if is_selected {
                                                c(TREE_ROW_SELECTED_BG)
                                            } else {
                                                c(TREE_ROW_HOVER_BG)
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_git_log_commit(hash.clone(), cx);
                                        }))
                                        // Minimal IDEA graph rail lane
                                        .child(
                                            div()
                                                .relative()
                                                .w(px(16.0))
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
                                                        .bg(c(BORDER_STRONG)),
                                                )
                                                .child(
                                                    div()
                                                        .relative()
                                                        .w(px(7.0))
                                                        .h(px(7.0))
                                                        .rounded_full()
                                                        .bg(c(node_color)),
                                                ),
                                        )
                                        // Commit message + ref pills (right-aligned ref tags like IDEA)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(crate::theme::text_caption())
                                                        .text_color(if is_merge {
                                                            c(TEXT_MUTED)
                                                        } else {
                                                            c(TEXT_PRIMARY)
                                                        })
                                                        .child(commit.subject.clone()),
                                                )
                                                .when(!commit.refs.is_empty(), |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .children(commit.refs.iter().take(2).map(|r| {
                                                                let rc = ref_badge_color(r);
                                                                div()
                                                                    .px_1p5()
                                                                    .py(px(0.5))
                                                                    .rounded_sm()
                                                                    .bg(c(BG_CARD))
                                                                    .border_1()
                                                                    .border_color(c(rc))
                                                                    .text_size(crate::theme::text_micro())
                                                                    .text_color(c(rc))
                                                                    .child(r.clone())
                                                            })),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .w(px(86.0))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(commit.author.clone()),
                                        )
                                        .child(
                                            div()
                                                .w(px(86.0))
                                                .flex_shrink_0()
                                                .text_right()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_MUTED))
                                                .child(commit.relative_time.clone()),
                                        ),
                                )
                            })
                            .collect()
                    }),
                )
                .flex_1()
                .min_h_0()
                .py_0p5()
                .track_scroll(&self.git.log_scroll)
                .into_any_element()
            })
    }

    fn render_git_log_details_column(
        &self,
        active_repo: Option<&aio_code::GitRepoInfo>,
        selected_commit: Option<&aio_code::GitCommitEntry>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let repo_root = active_repo
            .map(|r| r.host_root.clone())
            .unwrap_or_default();
        let repo_name = active_repo
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "repo".to_owned());

        div()
            .w(px(self.git.log_details_width))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_CHROME))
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
                        .child("选择提交以查看变更文件与详情"),
                )
            })
            .when_some(selected_commit.cloned(), |d, commit| {
                let file_count = self.git.selected_commit_files.len();
                d
                    // Top half: Changed files list (click to open Side-by-Side Diff)
                    .child(
                        div()
                            .h(px(30.0))
                            .px_2p5()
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
                                    .min_w_0()
                                    .child(icon(IconName::Folder, 12.0).text_color(c(TEXT_SECONDARY)))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(repo_name),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(crate::theme::text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("{file_count} files")),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .id("code-git-log-files")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .py_1()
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
                                    let hash = commit.hash.clone();
                                    let short = commit.short_hash.clone();
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-git-commit-file-{ix}"
                                        )))
                                        .h(px(24.0))
                                        .px_2p5()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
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
                                                .text_size(crate::theme::text_micro())
                                                .font_weight(gpui::FontWeight::BOLD)
                                                .text_color(c(kind_color))
                                                .child(f.status.short_code()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(kind_color))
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
                                },
                            )),
                    )
                    // Draggable horizontal splitter between Changed Files and Commit Metadata card
                    .child(self.render_panel_resize_handle(
                        "code-resize-git-log-meta",
                        CodePanelResizeTarget::GitLogMetaPane,
                        self.git.log_meta_height,
                        false,
                        cx,
                    ))
                    // Bottom card: Commit metadata (subject, hash, author, date, refs)
                    .child(
                        div()
                            .h(px(self.git.log_meta_height))
                            .flex_shrink_0()
                            .px_3()
                            .py_2()
                            .bg(c(BG_PANEL))
                            .flex()
                            .flex_col()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .truncate()
                                    .child(commit.subject.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(
                                        div()
                                            .font_family("JetBrains Mono")
                                            .text_color(c(ACCENT_BLUE))
                                            .child(commit.short_hash.clone()),
                                    )
                                    .child(commit.author.clone())
                                    .child("·")
                                    .child(commit.relative_time.clone()),
                            )
                            .when(!commit.refs.is_empty(), |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .overflow_hidden()
                                        .children(commit.refs.iter().take(4).map(|r| {
                                            let rc = ref_badge_color(r);
                                            div()
                                                .px_1p5()
                                                .py(px(0.5))
                                                .rounded_sm()
                                                .flex_shrink_0()
                                                .bg(c(BG_CARD))
                                                .border_1()
                                                .border_color(c(rc))
                                                .text_size(crate::theme::text_micro())
                                                .text_color(c(rc))
                                                .child(r.clone())
                                        })),
                                )
                            }),
                    )
            })
    }
}
