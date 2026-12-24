//! IDEA New UI Git Branches & Multi-Repository anchored popover widget:
//! - Unified search across branches, quick VCS actions, and repositories
//! - Quick VCS actions (Update Project, Commit, Push, New Branch, Checkout Tag/Revision, Fetch)
//! - Color-swatched multi-repository list with current branch display
//! - `/` prefix-grouped collapsible branch folders (`change/`, `feat/`), favorites (`★`),
//!   upstream tracking labels, and inline branch action submenu (`Checkout`, `New Branch from`,
//!   `Merge`, `Delete`).

use std::collections::BTreeMap;

use aio_code::GitBranchItem;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::Input;

use super::{CodeSideTool, GitRemoteOp};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED, ACCENT_RED_BG, BG_ACTIVE,
    BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_ROW_HOVER_BG, c, icon, tip,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::modal_shadow;

/// IDEA muted pastel swatch palette for multi-repository rows.
const REPO_SWATCH_PALETTE: &[u32] = &[
    0x9E6B8A, // mauve
    0x5A8F69, // sage green
    0x7A68C8, // muted purple
    0x9E7558, // warm brown
    0x4C9BA3, // teal
    0xB88A44, // amber
    0x5B82C4, // slate blue
];

pub(super) fn repo_swatch_color(index: usize) -> u32 {
    REPO_SWATCH_PALETTE[index % REPO_SWATCH_PALETTE.len()]
}

pub(crate) const CODE_BRANCH_POPOVER_WIDTH: f32 = 490.0;

#[derive(Debug, Clone)]
pub(super) enum BranchTreeNode {
    Folder {
        key: String,
        name: String,
        contains_current: bool,
        children: Vec<BranchTreeNode>,
    },
    Leaf {
        leaf_name: String,
        branch: GitBranchItem,
    },
}

/// Groups flat branch items by `/` path segments into a collapsible IDEA-style folder tree.
pub(super) fn build_branch_tree(prefix_scope: &str, branches: &[&GitBranchItem]) -> Vec<BranchTreeNode> {
    #[derive(Default)]
    struct RawFolder {
        subfolders: BTreeMap<String, RawFolder>,
        leaves: Vec<(String, GitBranchItem)>,
    }

    impl RawFolder {
        fn insert(&mut self, segments: &[&str], branch: &GitBranchItem) {
            if segments.len() <= 1 {
                let leaf = segments.first().copied().unwrap_or(branch.name.as_str());
                self.leaves.push((leaf.to_owned(), branch.clone()));
                return;
            }
            let head = segments[0];
            self.subfolders
                .entry(head.to_owned())
                .or_default()
                .insert(&segments[1..], branch);
        }

        fn into_nodes(self, scope: &str, path_prefix: &str) -> Vec<BranchTreeNode> {
            let mut nodes = Vec::new();
            for (name, sub) in self.subfolders {
                let next_prefix = if path_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{path_prefix}/{name}")
                };
                let children = sub.into_nodes(scope, &next_prefix);
                let contains_current = children.iter().any(node_contains_current);
                nodes.push(BranchTreeNode::Folder {
                    key: format!("{scope}:{next_prefix}"),
                    name,
                    contains_current,
                    children,
                });
            }
            for (leaf_name, branch) in self.leaves {
                nodes.push(BranchTreeNode::Leaf { leaf_name, branch });
            }
            nodes
        }
    }

    fn node_contains_current(node: &BranchTreeNode) -> bool {
        match node {
            BranchTreeNode::Leaf { branch, .. } => branch.is_current,
            BranchTreeNode::Folder {
                contains_current, ..
            } => *contains_current,
        }
    }

    let mut root = RawFolder::default();
    for b in branches {
        let segs: Vec<&str> = b.name.split('/').collect();
        root.insert(&segs, b);
    }
    root.into_nodes(prefix_scope, "")
}

impl CodeWorkbenchView {
    pub(crate) fn render_git_branches_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self
            .git
            .branch_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let active_repo = self.git.active_repo().cloned();
        let active_repo_name = active_repo
            .as_ref()
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "当前仓库".to_owned());
        let busy = self.git.in_flight_op.is_some();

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

        // Recent branches: top 8 local branches (already sorted by -committerdate) when not searching.
        let recent_branches: Vec<&GitBranchItem> = if query.is_empty() {
            local_branches.iter().copied().take(8).collect()
        } else {
            local_branches.clone()
        };
        let recent_tree = build_branch_tree("recent", &recent_branches);
        let local_tree = build_branch_tree("local", &local_branches);
        let remote_tree = build_branch_tree("remote", &remote_branches);

        let matching_repos: Vec<(usize, &aio_code::GitRepoSnapshot)> = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                query.is_empty()
                    || s.repo.name.to_lowercase().contains(&query)
                    || s.branch.display_name().to_lowercase().contains(&query)
            })
            .collect();
        let no_matching_repos = matching_repos.is_empty();

        let show_update = query.is_empty()
            || "update project pull 更新 拉取".contains(&query);
        let show_commit = query.is_empty() || "commit 提交".contains(&query);
        let show_push = query.is_empty() || "push 推送".contains(&query);
        let show_new_branch = query.is_empty() || "new branch 新建分支".contains(&query);
        let show_checkout_rev = query.is_empty()
            || "checkout tag revision 检出 标签 提交".contains(&query);
        let show_fetch = query.is_empty() || "fetch 获取 远程".contains(&query);
        let has_top_actions = show_update || show_commit || show_push;
        let has_mid_actions = show_new_branch || show_checkout_rev || show_fetch;

        let recent_collapsed = query.is_empty() && self.git.collapsed_branch_sections.contains("recent");
        let local_collapsed = query.is_empty() && self.git.collapsed_branch_sections.contains("local");
        let remote_collapsed = query.is_empty() && self.git.collapsed_branch_sections.contains("remote");
        let show_all_local = query.is_empty() && local_branches.len() > recent_branches.len();

        div()
            .w(px(CODE_BRANCH_POPOVER_WIDTH))
            .max_h(px(580.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top unified search bar (matching IDEA New UI Branches Widget)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .bg(c(BG_CHROME))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .flex_1()
                            .h(px(28.0))
                            .rounded_md()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(icon(IconName::Search, 12.5).text_color(c(TEXT_MUTED)))
                            .child(
                                Input::new(&self.git.branch_filter_input)
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        div()
                            .id("code-git-branches-refresh-btn")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("刷新分支与仓库状态"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.refresh_git(cx);
                                this.refresh_git_branches(cx);
                            }))
                            .child(icon(IconName::RefreshCw, 12.0).text_color(
                                if self.git.branches_loading {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("code-git-branches-expand-toggle")
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("全部展开 / 折叠分支目录"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.git.collapsed_branch_dirs.is_empty() {
                                    // Collapse all non-current prefixes
                                    let keys: Vec<String> = this
                                        .git
                                        .branches
                                        .iter()
                                        .filter_map(|b| {
                                            b.name.split_once('/').map(|(dir, _)| {
                                                let scope = if b.is_remote { "remote" } else { "recent" };
                                                format!("{scope}:{dir}")
                                            })
                                        })
                                        .collect();
                                    for k in keys {
                                        this.git.collapsed_branch_dirs.insert(k);
                                    }
                                } else {
                                    this.git.collapsed_branch_dirs.clear();
                                }
                                cx.notify();
                            }))
                            .child(icon(IconName::ChevronsUpDown, 12.5).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            // Error banner
            .when_some(self.overlay_error.clone(), |d, err| {
                d.child(
                    div()
                        .px_3()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(crate::theme::text_caption())
                        .text_color(c(ACCENT_RED))
                        .child(err),
                )
            })
            // Inline New Branch creation form
            .when(self.git.show_new_branch_form, |d| {
                let from_label = self.git.new_branch_from.clone();
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .bg(c(BG_CHROME))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_1p5()
                        .when_some(from_label, |col, base| {
                            col.child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("基于分支 {base} 新建并切换")),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(28.0))
                                        .rounded_md()
                                        .bg(c(BG_INPUT))
                                        .border_1()
                                        .border_color(c(ACCENT_BLUE))
                                        .px_2()
                                        .flex()
                                        .items_center()
                                        .child(
                                            Input::new(&self.git.new_branch_input)
                                                .w_full()
                                                .appearance(false)
                                                .bordered(false),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("code-git-create-branch-confirm")
                                        .h(px(28.0))
                                        .px_2p5()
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
                                            this.git_create_branch(window, cx);
                                        }))
                                        .child("创建"),
                                ),
                        ),
                )
            })
            // Inline Checkout Tag / Revision form
            .when(self.git.show_checkout_rev_form, |d| {
                d.child(
                    div()
                        .px_3()
                        .py_2()
                        .bg(c(BG_CHROME))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .h(px(28.0))
                                .rounded_md()
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(ACCENT_BLUE))
                                .px_2()
                                .flex()
                                .items_center()
                                .child(
                                    Input::new(&self.git.checkout_rev_input)
                                        .w_full()
                                        .appearance(false)
                                        .bordered(false),
                                ),
                        )
                        .child(
                            div()
                                .id("code-git-checkout-rev-confirm")
                                .h(px(28.0))
                                .px_2p5()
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
                                    this.git_checkout_revision(window, cx);
                                }))
                                .child("检出"),
                        ),
                )
            })
            // Scrollable unified body: Actions -> Multi-Repo Swatches -> Grouped Branch Trees
            .child(
                div()
                    .id("code-git-branches-scroll")
                    .flex_1()
                    .min_h(px(160.0))
                    .overflow_y_scroll()
                    .py_1p5()
                    // 1. Quick VCS actions (Update Project, Commit, Push)
                    .when(has_top_actions, |d| {
                        d.when(show_update, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-update",
                                IconName::ArrowDown,
                                ACCENT_BLUE,
                                "更新项目 (Update Project / Pull)",
                                None,
                                busy,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlay(window, cx);
                                    this.git_remote_op(GitRemoteOp::Pull, cx);
                                }),
                            ))
                        })
                        .when(show_commit, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-commit",
                                IconName::GitCommitHorizontal,
                                TEXT_SECONDARY,
                                "提交变更 (Commit...)",
                                Some("Alt+0"),
                                false,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlay(window, cx);
                                    this.select_side_tool(CodeSideTool::Commit, false, cx);
                                }),
                            ))
                        })
                        .when(show_push, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-push",
                                IconName::ArrowUp,
                                ACCENT_GREEN,
                                "推送 (Push...)",
                                None,
                                busy,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlay(window, cx);
                                    this.git_remote_op(GitRemoteOp::Push, cx);
                                }),
                            ))
                        })
                    })
                    .when(has_top_actions && has_mid_actions, |d| {
                        d.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                    })
                    // 2. Branch creation / Tag checkout / Fetch
                    .when(has_mid_actions, |d| {
                        d.when(show_new_branch, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-new-branch",
                                IconName::Plus,
                                TEXT_PRIMARY,
                                "新建分支 (New Branch...)",
                                None,
                                false,
                                cx.listener(|this, _, window, cx| {
                                    this.git.new_branch_from = None;
                                    this.git.show_checkout_rev_form = false;
                                    this.git.show_new_branch_form = !this.git.show_new_branch_form;
                                    if this.git.show_new_branch_form {
                                        this.git.new_branch_input.update(cx, |st, cx| {
                                            st.focus(window, cx);
                                        });
                                    }
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(show_checkout_rev, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-checkout-rev",
                                IconName::GitCommitHorizontal,
                                TEXT_SECONDARY,
                                "检出标签或提交 (Checkout Tag or Revision...)",
                                None,
                                false,
                                cx.listener(|this, _, window, cx| {
                                    this.git.show_new_branch_form = false;
                                    this.git.show_checkout_rev_form =
                                        !this.git.show_checkout_rev_form;
                                    if this.git.show_checkout_rev_form {
                                        this.git.checkout_rev_input.update(cx, |st, cx| {
                                            st.focus(window, cx);
                                        });
                                    }
                                    cx.notify();
                                }),
                            ))
                        })
                        .when(show_fetch, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-fetch",
                                IconName::RefreshCw,
                                TEXT_SECONDARY,
                                "拉取远程更新 (Fetch All)",
                                None,
                                busy,
                                cx.listener(|this, _, window, cx| {
                                    this.close_overlay(window, cx);
                                    this.git_remote_op(GitRemoteOp::Fetch, cx);
                                }),
                            ))
                        })
                    })
                    // 3. Multi-repository colored list (matching IDEA New UI!)
                    .when(self.git.snapshots.len() > 1 && !matching_repos.is_empty(), |d| {
                        d.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                            .children(matching_repos.into_iter().map(|(ix, snap)| {
                                let is_active = active_repo
                                    .as_ref()
                                    .is_some_and(|r| r.host_root == snap.repo.host_root);
                                let root = snap.repo.host_root.clone();
                                let swatch = repo_swatch_color(ix);
                                let branch_name = snap.branch.display_name();
                                let ahead = snap.branch.ahead;
                                let behind = snap.branch.behind;
                                div()
                                    .id(SharedString::from(format!("code-branch-repo-row-{ix}")))
                                    .h(px(28.0))
                                    .px_3()
                                    .mx_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if is_active {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_PANEL)
                                    })
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git.expanded_branch_menu = None;
                                        this.select_active_git_repo(root.clone(), cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .max_w(px(245.0))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .w(px(10.0))
                                                    .h(px(10.0))
                                                    .flex_shrink_0()
                                                    .rounded(px(2.5))
                                                    .bg(c(swatch)),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(crate::theme::text_caption())
                                                    .font_weight(if is_active {
                                                        gpui::FontWeight::MEDIUM
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(snap.repo.name.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(if is_active {
                                                        c(TEXT_SECONDARY)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    })
                                                    .child(branch_name),
                                            )
                                            .when(ahead > 0, |b| {
                                                b.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(ACCENT_GREEN))
                                                        .child(format!("↑{ahead}")),
                                                )
                                            })
                                            .when(behind > 0, |b| {
                                                b.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(ACCENT_BLUE))
                                                        .child(format!("↓{behind}")),
                                                )
                                            })
                                            .child(
                                                icon(IconName::ChevronRight, 11.5)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    )
                            }))
                    })
                    // Divider before branch trees
                    .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                    .when(self.git.branches_loading && self.git.branches.is_empty(), |d| {
                        d.child(
                            div()
                                .p_5()
                                .text_center()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child("正在加载分支列表..."),
                        )
                    })
                    // 4. Recent Branches in <repo>
                    .when(!recent_tree.is_empty(), |d| {
                        let title = if query.is_empty() {
                            format!("Recent Branches in {active_repo_name}")
                        } else {
                            format!("本地分支 · {active_repo_name} ({})", local_branches.len())
                        };
                        d.child(self.render_branch_section_header(
                            "recent",
                            title,
                            recent_collapsed,
                            cx,
                        ))
                        .when(!recent_collapsed, |col| {
                            col.children(
                                recent_tree
                                    .iter()
                                    .map(|node| self.render_branch_tree_node(node, 0, !query.is_empty(), cx)),
                            )
                        })
                    })
                    // 5. All Local Branches (when more than 8)
                    .when(show_all_local, |d| {
                        d.child(self.render_branch_section_header(
                            "local",
                            format!("Local ({})", local_branches.len()),
                            local_collapsed,
                            cx,
                        ))
                        .when(!local_collapsed, |col| {
                            col.children(
                                local_tree
                                    .iter()
                                    .map(|node| self.render_branch_tree_node(node, 0, false, cx)),
                            )
                        })
                    })
                    // 6. Remote Branches (collapsed by default unless searching)
                    .when(!remote_tree.is_empty(), |d| {
                        d.child(self.render_branch_section_header(
                            "remote",
                            format!("Remote ({})", remote_branches.len()),
                            remote_collapsed,
                            cx,
                        ))
                        .when(!remote_collapsed, |col| {
                            col.children(
                                remote_tree
                                    .iter()
                                    .map(|node| self.render_branch_tree_node(node, 0, !query.is_empty(), cx)),
                            )
                        })
                    })
                    .when(
                        !self.git.branches_loading
                            && local_branches.is_empty()
                            && remote_branches.is_empty()
                            && no_matching_repos,
                        |d| {
                            d.child(
                                div()
                                    .p_5()
                                    .text_center()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("没有匹配的分支、操作或仓库"),
                            )
                        },
                    ),
            )
    }

    fn render_branch_section_header(
        &self,
        section_key: &'static str,
        title: String,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        div()
            .id(SharedString::from(format!("code-branch-sec-{section_key}")))
            .h(px(26.0))
            .px_2p5()
            .cursor_pointer()
            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.git.collapsed_branch_sections.remove(section_key) {
                    this.git.collapsed_branch_sections.insert(section_key);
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
                    11.0,
                )
                .text_color(c(TEXT_MUTED)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_SECONDARY))
                    .child(title),
            )
    }

    fn render_branch_tree_node(
        &self,
        node: &BranchTreeNode,
        depth: usize,
        force_expand: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let indent = 18.0 + (depth as f32) * 16.0;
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
                            .id(SharedString::from(format!("code-bdir-{key}")))
                            .h(px(26.0))
                            .pl(px(indent))
                            .pr_3()
                            .mx_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                            .flex()
                            .items_center()
                            .gap_1p5()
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
                                    10.5,
                                )
                                .text_color(c(TEXT_MUTED)),
                            )
                            .child(icon(IconName::Folder, 13.0).text_color(c(TEXT_SECONDARY)))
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
                            self.render_branch_tree_node(child, depth + 1, force_expand, cx)
                        }))
                    })
                    .into_any_element()
            }
            BranchTreeNode::Leaf { leaf_name, branch } => {
                self.render_branch_leaf_row(leaf_name, branch, indent, cx)
                    .into_any_element()
            }
        }
    }

    fn render_branch_leaf_row(
        &self,
        leaf_name: &str,
        branch: &GitBranchItem,
        indent: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_current = branch.is_current;
        let is_remote = branch.is_remote;
        let is_fav = self.git.favorite_branches.contains(&branch.name);
        let menu_open = self.git.expanded_branch_menu.as_deref() == Some(branch.full_ref.as_str());

        let full_ref_toggle = branch.full_ref.clone();
        let fav_name = branch.name.clone();
        let checkout_name = branch.name.clone();
        let new_from_name = branch.name.clone();
        let merge_name = branch.name.clone();
        let delete_name = branch.name.clone();
        let upstream = branch.upstream.clone();
        let row_id = SharedString::from(format!("code-bleaf-{}", branch.full_ref));
        let fav_id = SharedString::from(format!("code-bfav-{}", branch.full_ref));

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(row_id)
                    .h(px(28.0))
                    .pl(px(indent))
                    .pr_2p5()
                    .mx_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if is_current {
                        c(ACCENT_BLUE_BG)
                    } else if menu_open {
                        c(BG_ACTIVE)
                    } else {
                        c(BG_PANEL)
                    })
                    .hover(|s| {
                        s.bg(if is_current {
                            c(ACCENT_BLUE_BG)
                        } else {
                            c(TREE_ROW_HOVER_BG)
                        })
                    })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.git.expanded_branch_menu = if this.git.expanded_branch_menu.as_deref()
                            == Some(full_ref_toggle.as_str())
                        {
                            None
                        } else {
                            Some(full_ref_toggle.clone())
                        };
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(250.0))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            // Favorite star (`★`)
                            .child(
                                div()
                                    .id(fav_id)
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .flex_shrink_0()
                                    .rounded_sm()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip(if is_fav { "取消收藏" } else { "收藏分支" }))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.git.favorite_branches.remove(&fav_name) {
                                            this.git.favorite_branches.insert(fav_name.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Star, 11.5).text_color(if is_fav {
                                        c(ACCENT_AMBER)
                                    } else {
                                        c(BORDER_STRONG)
                                    })),
                            )
                            .child(icon(IconName::GitBranch, 12.0).text_color(if is_current {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_MUTED)
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(if is_current {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if is_current {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .child(leaf_name.to_owned()),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .when_some(upstream, |r, up| {
                                r.child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(up),
                                )
                            })
                            .child(
                                icon(
                                    if menu_open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    11.0,
                                )
                                .text_color(c(TEXT_MUTED)),
                            ),
                    ),
            )
            // Inline IDEA branch submenu actions when clicked
            .when(menu_open, |d| {
                d.child(
                    div()
                        .mx_2()
                        .mb_1()
                        .pl(px(indent + 8.0))
                        .pr_2()
                        .py_1p5()
                        .rounded_md()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1p5()
                        .when(!is_current, |bar| {
                            let ck = checkout_name.clone();
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("code-bact-ck-{}", branch.full_ref)))
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded_sm()
                                    .bg(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(0xFFFFFF))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.git_checkout_branch(
                                            ck.clone(),
                                            is_remote,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .child("检出 (Checkout)"),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("code-bact-new-{}", branch.full_ref)))
                                .h(px(22.0))
                                .px_2()
                                .rounded_sm()
                                .bg(c(BG_CHROME))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.git.new_branch_from = Some(new_from_name.clone());
                                    this.git.show_checkout_rev_form = false;
                                    this.git.show_new_branch_form = true;
                                    this.git.new_branch_input.update(cx, |st, cx| {
                                        st.set_value("", window, cx);
                                        st.focus(window, cx);
                                    });
                                    cx.notify();
                                }))
                                .child("基于此新建分支"),
                        )
                        .when(!is_current, |bar| {
                            let mg = merge_name.clone();
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("code-bact-mg-{}", branch.full_ref)))
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded_sm()
                                    .bg(c(BG_CHROME))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.git_merge_branch(mg.clone(), window, cx);
                                    }))
                                    .child("合并到当前"),
                            )
                        })
                        .when(!is_current && !is_remote, |bar| {
                            let del = delete_name.clone();
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("code-bact-del-{}", branch.full_ref)))
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded_sm()
                                    .bg(c(BG_CHROME))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED)))
                                    .flex()
                                    .items_center()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_delete_branch(del.clone(), cx);
                                    }))
                                    .child("删除"),
                            )
                        }),
                )
            })
    }
}

fn render_widget_action_row(
    id: &'static str,
    symbol: IconName,
    icon_color: u32,
    label: &'static str,
    shortcut: Option<&'static str>,
    disabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(28.0))
        .px_3()
        .mx_1()
        .rounded_md()
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                .on_click(on_click)
        })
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
                .child(icon(symbol, 13.0).text_color(if disabled {
                    c(TEXT_MUTED)
                } else {
                    c(icon_color)
                }))
                .child(
                    div()
                        .truncate()
                        .text_size(crate::theme::text_caption())
                        .text_color(if disabled {
                            c(TEXT_MUTED)
                        } else {
                            c(TEXT_PRIMARY)
                        })
                        .child(label),
                ),
        )
        .when_some(shortcut, |d, sc| {
            d.child(
                div()
                    .flex_shrink_0()
                    .text_size(crate::theme::text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child(sc),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_branch(name: &str, is_current: bool) -> GitBranchItem {
        GitBranchItem {
            name: name.to_owned(),
            full_ref: format!("refs/heads/{name}"),
            is_current,
            is_remote: false,
            upstream: None,
            ahead: 0,
            behind: 0,
            commit_summary: String::new(),
        }
    }

    #[test]
    fn groups_slash_prefixed_branches_into_collapsible_folders() {
        let items = [
            mk_branch("change/CHG-20261221", true),
            mk_branch("change/CHG-20261214", false),
            mk_branch("feat/plugin-scaffold", false),
            mk_branch("master", false),
        ];
        let refs: Vec<&GitBranchItem> = items.iter().collect();
        let nodes = build_branch_tree("recent", &refs);

        assert_eq!(nodes.len(), 3); // `change` folder, `feat` folder, `master` leaf
        match &nodes[0] {
            BranchTreeNode::Folder {
                name,
                contains_current,
                children,
                ..
            } => {
                assert_eq!(name, "change");
                assert!(*contains_current);
                assert_eq!(children.len(), 2);
            }
            _ => panic!("expected change folder first"),
        }
        match &nodes[2] {
            BranchTreeNode::Leaf { leaf_name, .. } => assert_eq!(leaf_name, "master"),
            _ => panic!("expected master leaf"),
        }
    }
}
