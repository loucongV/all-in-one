//! IDEA New UI Git Branches & Multi-Repository anchored popover widget:
//! - Unified search across branches, quick VCS actions, and repositories
//! - Quick VCS actions (Update Project, Commit, Push, New Branch, Checkout Tag/Revision, Fetch)
//! - Color-swatched multi-repository list with current branch display
//! - `/` prefix-grouped collapsible branch folders (`change/`, `feat/`), favorites (`★`),
//!   upstream tracking labels, and inline branch action submenu (`Checkout`, `New Branch from`,
//!   `Merge`, `Delete`).

use std::collections::{BTreeMap, HashSet};

use aio_code::GitBranchItem;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::popover::Popover;

use super::{CodeSideTool, GitRemoteOp};
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_ROW_HOVER_BG, c,
    compact_button, icon, primary_button, tip,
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

const LEVEL1_WIDTH: f32 = 350.0;
const LEVEL2_WIDTH: f32 = 330.0;
const LEVEL3_WIDTH: f32 = 265.0;
const LEVEL4_WIDTH: f32 = 235.0;
const CASCADE_GAP: f32 = 6.0;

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
    /// Total horizontal width currently occupied by the active cascade panels (used by
    /// `overlays.rs` to keep the 3-column cascade safely clamped inside the window viewport).
    pub(crate) fn git_branches_cascade_width(&self) -> f32 {
        let multi_repo = self.git.snapshots.len() > 1;
        let has_level2 = multi_repo && self.git.branch_cascade_repo.is_some();
        let selected_branch = self.selected_cascade_branch();
        let has_level3 = selected_branch.is_some() && (!multi_repo || has_level2);
        let has_level4 = has_level3
            && self.git.tracked_branch_submenu_open
            && selected_branch.is_some_and(|b| !b.is_remote && b.upstream.is_some());
        let mut width = LEVEL1_WIDTH;
        if has_level2 {
            width += CASCADE_GAP + LEVEL2_WIDTH;
        }
        if has_level3 {
            width += CASCADE_GAP + LEVEL3_WIDTH;
        }
        if has_level4 {
            width += CASCADE_GAP + LEVEL4_WIDTH;
        }
        width
    }

    fn selected_cascade_branch(&self) -> Option<&GitBranchItem> {
        let target = self.git.expanded_branch_menu.as_deref()?;
        self.git.branches.iter().find(|b| b.full_ref == target)
    }

    pub(crate) fn render_git_branches_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self
            .git
            .branch_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let multi_repo = self.git.snapshots.len() > 1;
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

        let diverged = if multi_repo {
            let distinct: HashSet<String> = self
                .git
                .snapshots
                .iter()
                .map(|s| s.branch.display_name())
                .collect();
            distinct.len() > 1
        } else {
            false
        };

        let show_update = query.is_empty() || "update project pull 更新 拉取".contains(&query);
        let show_commit = query.is_empty() || "commit 提交".contains(&query);
        let show_push = query.is_empty() || "push 推送".contains(&query);
        let show_new_branch = query.is_empty() || "new branch 新建分支".contains(&query);
        let show_checkout_rev =
            query.is_empty() || "checkout tag revision 检出 标签 提交".contains(&query);
        let has_top_actions = show_update || show_commit || show_push;
        let has_mid_actions = show_new_branch || show_checkout_rev;

        let local_collapsed =
            query.is_empty() && self.git.collapsed_branch_sections.contains("local");
        let remote_collapsed =
            query.is_empty() && self.git.collapsed_branch_sections.contains("remote");

        let cascade_repo_root = multi_repo
            .then_some(self.git.branch_cascade_repo.as_ref())
            .flatten()
            .cloned();
        let cascade_repo_idx = cascade_repo_root.as_ref().and_then(|root| {
            matching_repos
                .iter()
                .position(|(_, s)| &s.repo.host_root == root)
        });
        let level2_open = cascade_repo_root.is_some();
        let level2_mt = cascade_repo_idx
            .map(|pos| (120.0 + (pos as f32) * 28.0).min(240.0))
            .unwrap_or(120.0);

        let selected_branch = if !multi_repo || level2_open {
            self.selected_cascade_branch().cloned()
        } else {
            None
        };
        let level3_mt = if level2_open {
            (level2_mt + 96.0).min(340.0)
        } else {
            160.0
        };

        // Level 1: Main Popover (Search + Diverged Banner + Global VCS Actions + Repo List [or single-repo branches])
        let level1_card = div()
            .w(px(LEVEL1_WIDTH))
            .max_h(px(580.0))
            .flex_shrink_0()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Top unified search bar
            .child(
                div()
                    .px_2p5()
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
                    ),
            )
            // Multi-repo diverged warning strip (matches IDEA "Branches have diverged")
            .when(diverged, |d| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .bg(c(ACCENT_AMBER_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_1p5()
                        .child(icon(IconName::TriangleAlert, 12.0).text_color(c(ACCENT_AMBER)))
                        .child(
                            div()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(ACCENT_AMBER))
                                .child("各仓库当前分支不一致"),
                        ),
                )
            })
            // Error banner (shown on Level 1 if Level 2 isn't open)
            .when(!level2_open, |d| {
                d.when_some(self.overlay_error.clone(), |d, err| {
                    d.child(self.render_branch_error_banner(err))
                })
                .when(self.git.show_checkout_rev_form, |d| {
                    d.child(self.render_inline_checkout_rev_form(cx))
                })
            })
            // Scrollable Level 1 body
            .child(
                div()
                    .id("code-git-branches-scroll")
                    .flex_1()
                    .min_h(px(120.0))
                    .overflow_y_scroll()
                    .py_1p5()
                    // 1. Global VCS actions
                    .when(has_top_actions, |d| {
                        d.when(show_update, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-update",
                                IconName::ArrowDownLeft,
                                ACCENT_BLUE,
                                "更新项目 (Pull)",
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
                                IconName::ArrowUpRight,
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
                    // 2. Branch creation / Tag checkout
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
                                    this.open_create_branch_modal(None, None, window, cx);
                                }),
                            ))
                        })
                        .when(show_checkout_rev, |col| {
                            col.child(render_widget_action_row(
                                "code-vcs-act-checkout-rev",
                                IconName::GitCommitHorizontal,
                                TEXT_SECONDARY,
                                "检出标签或提交 (Checkout Tag/Rev...)",
                                None,
                                false,
                                cx.listener(|this, _, window, cx| {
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
                    })
                    // 3a. Multi-repo mode: clicking a repository opens Level 2 cascading to the right!
                    .when(multi_repo && !matching_repos.is_empty(), |d| {
                        d.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                            .children(matching_repos.into_iter().map(|(ix, snap)| {
                                let is_cascaded = cascade_repo_root
                                    .as_ref()
                                    .is_some_and(|r| r == &snap.repo.host_root);
                                let root = snap.repo.host_root.clone();
                                let swatch = repo_swatch_color(ix);
                                let branch_name = snap.branch.display_name();
                                let ahead = snap.branch.ahead;
                                let behind = snap.branch.behind;
                                div()
                                    .id(SharedString::from(format!("code-branch-repo-row-{ix}")))
                                    .h(px(28.0))
                                    .px_2p5()
                                    .mx_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if is_cascaded {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_PANEL)
                                    })
                                    .hover(|s| {
                                        s.bg(if is_cascaded {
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
                                        this.git.expanded_branch_menu = None;
                                        this.git.tracked_branch_submenu_open = false;
                                        this.git.show_checkout_rev_form = false;
                                        this.git.branch_cascade_repo = Some(root.clone());
                                        this.select_active_git_repo(root.clone(), cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .max_w(px(165.0))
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
                                                    .font_weight(if is_cascaded {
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
                                                    .text_color(if is_cascaded {
                                                        c(TEXT_PRIMARY)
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
                                                icon(IconName::ChevronRight, 11.5).text_color(
                                                    if is_cascaded {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    },
                                                ),
                                            ),
                                    )
                            }))
                    })
                    // 3b. Single-repo mode: render branches directly in Level 1
                    .when(!multi_repo, |d| {
                        d.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                            .child(self.render_branch_tree_list(
                                &active_repo_name,
                                &local_tree,
                                &remote_tree,
                                local_branches.len(),
                                remote_branches.len(),
                                local_collapsed,
                                remote_collapsed,
                                !query.is_empty(),
                                cx,
                            ))
                    })
                    .when(
                        multi_repo && no_matching_repos && !has_top_actions && !has_mid_actions,
                        |d| {
                            d.child(
                                div()
                                    .p_5()
                                    .text_center()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child("没有匹配的仓库或操作"),
                            )
                        },
                    ),
            );

        // Level 2: Repository Branches Cascade Card (shown in multi-repo mode when a repo is clicked)
        let level2_repo_root = cascade_repo_root.clone();
        let level2_card = level2_open.then(|| {
            let repo_root_for_new = level2_repo_root.clone();
            div()
                .mt(px(level2_mt))
                .w(px(LEVEL2_WIDTH))
                .max_h(px(460.0))
                .flex_shrink_0()
                .rounded_xl()
                .bg(c(BG_PANEL))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .shadow(modal_shadow())
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when_some(self.overlay_error.clone(), |d, err| {
                    d.child(self.render_branch_error_banner(err))
                })
                .when(self.git.show_checkout_rev_form, |d| {
                    d.child(self.render_inline_checkout_rev_form(cx))
                })
                .child(
                    div()
                        .id("code-git-branches-level2-scroll")
                        .flex_1()
                        .min_h(px(120.0))
                        .overflow_y_scroll()
                        .py_1p5()
                        .child(render_widget_action_row(
                            "code-l2-new-branch",
                            IconName::Plus,
                            TEXT_PRIMARY,
                            "新建分支 (New Branch...)",
                            None,
                            false,
                            cx.listener(move |this, _, window, cx| {
                                this.open_create_branch_modal(
                                    None,
                                    repo_root_for_new.clone(),
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(render_widget_action_row(
                            "code-l2-checkout-rev",
                            IconName::GitCommitHorizontal,
                            TEXT_SECONDARY,
                            "检出标签或提交...",
                            None,
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.git.show_checkout_rev_form = !this.git.show_checkout_rev_form;
                                if this.git.show_checkout_rev_form {
                                    this.git.checkout_rev_input.update(cx, |st, cx| {
                                        st.focus(window, cx);
                                    });
                                }
                                cx.notify();
                            }),
                        ))
                        .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                        .child(self.render_branch_tree_list(
                            &active_repo_name,
                            &local_tree,
                            &remote_tree,
                            local_branches.len(),
                            remote_branches.len(),
                            local_collapsed,
                            remote_collapsed,
                            !query.is_empty(),
                            cx,
                        )),
                )
        });

        // Level 3: Contextual Branch Actions Cascade Card
        let tracked_upstream_for_l4 = selected_branch
            .as_ref()
            .filter(|b| !b.is_remote && self.git.tracked_branch_submenu_open)
            .and_then(|b| b.upstream.clone());
        let level3_card = selected_branch.map(|branch| {
            let is_current = branch.is_current;
            let is_remote = branch.is_remote;
            let name = branch.name.clone();
            let checkout_name = name.clone();
            let new_from_name = name.clone();
            let merge_name = name.clone();
            let rebase_name = name.clone();
            let delete_name = name.clone();
            let tracked_upstream = (!is_remote).then_some(branch.upstream.clone()).flatten();
            let tracked_open = self.git.tracked_branch_submenu_open && tracked_upstream.is_some();
            let new_from_label = format!("基于 '{name}' 新建分支...");
            let merge_label = format!("合并 '{name}' 到当前分支");
            let rebase_label = format!("变基当前分支到 '{name}'");

            div()
                .mt(px(level3_mt))
                .w(px(LEVEL3_WIDTH))
                .flex_shrink_0()
                .rounded_xl()
                .bg(c(BG_PANEL))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .shadow(modal_shadow())
                .py_1p5()
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(!is_current, |col| {
                    col.child(render_cascade_action_row(
                        "code-l3-checkout",
                        IconName::GitBranch,
                        ACCENT_BLUE,
                        if is_remote {
                            "检出为本地分支 (Checkout)".to_owned()
                        } else {
                            "检出 (Checkout)".to_owned()
                        },
                        false,
                        false,
                        cx.listener(move |this, _, window, cx| {
                            this.git_checkout_branch(checkout_name.clone(), is_remote, window, cx);
                        }),
                    ))
                })
                .child(render_cascade_action_row(
                    "code-l3-new-from",
                    IconName::Plus,
                    TEXT_PRIMARY,
                    new_from_label,
                    false,
                    false,
                    cx.listener(move |this, _, window, cx| {
                        let repo_root = this.git.active_repo().map(|r| r.host_root.clone());
                        this.open_create_branch_modal(
                            Some(new_from_name.clone()),
                            repo_root,
                            window,
                            cx,
                        );
                    }),
                ))
                .when(is_current, |col| {
                    col.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                        .child(render_cascade_action_row(
                            "code-l3-update",
                            IconName::ArrowDownLeft,
                            ACCENT_BLUE,
                            "更新 (Pull)".to_owned(),
                            busy,
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                                this.git_remote_op(GitRemoteOp::Pull, cx);
                            }),
                        ))
                        .child(render_cascade_action_row(
                            "code-l3-push",
                            IconName::ArrowUpRight,
                            ACCENT_GREEN,
                            "推送 (Push...)".to_owned(),
                            busy,
                            false,
                            cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                                this.git_remote_op(GitRemoteOp::Push, cx);
                            }),
                        ))
                })
                .when(!is_current, |col| {
                    col.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                        .child(render_cascade_action_row(
                            "code-l3-merge",
                            IconName::GitMerge,
                            TEXT_SECONDARY,
                            merge_label,
                            busy,
                            false,
                            cx.listener(move |this, _, window, cx| {
                                this.git_merge_branch(merge_name.clone(), window, cx);
                            }),
                        ))
                        .child(render_cascade_action_row(
                            "code-l3-rebase",
                            IconName::GitBranch,
                            TEXT_SECONDARY,
                            rebase_label,
                            busy,
                            false,
                            cx.listener(move |this, _, window, cx| {
                                this.git_rebase_branch(rebase_name.clone(), window, cx);
                            }),
                        ))
                })
                .when_some(tracked_upstream, |col, upstream| {
                    col.when(!is_current, |c_div| {
                        c_div.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                    })
                    .child(
                        div()
                            .id("code-l3-tracked-branch")
                            .h(px(28.0))
                            .px_2p5()
                            .mx_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(if tracked_open {
                                c(ACCENT_BLUE_BG)
                            } else {
                                c(BG_PANEL)
                            })
                            .hover(|s| {
                                s.bg(if tracked_open {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(TREE_ROW_HOVER_BG)
                                })
                            })
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git.tracked_branch_submenu_open =
                                    !this.git.tracked_branch_submenu_open;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(icon(IconName::GitBranch, 13.0).text_color(
                                        if tracked_open {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("跟踪分支 '{upstream}'")),
                                    ),
                            )
                            .child(
                                icon(IconName::ChevronRight, 11.0).flex_shrink_0().text_color(
                                    if tracked_open {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_MUTED)
                                    },
                                ),
                            ),
                    )
                })
                .when(!is_current && !is_remote, |col| {
                    col.child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                        .child(render_cascade_action_row(
                            "code-l3-delete",
                            IconName::Trash,
                            ACCENT_RED,
                            "删除分支 (Delete)".to_owned(),
                            busy,
                            true,
                            cx.listener(move |this, _, _, cx| {
                                this.git_delete_branch(delete_name.clone(), cx);
                            }),
                        ))
                })
        });

        // Level 4: Tracked Remote Branch Submenu (`Tracked Branch 'origin/...' >`)
        let level4_mt = (level3_mt + 76.0).min(380.0);
        let level4_card = tracked_upstream_for_l4.map(|upstream| {
            let new_from_up = upstream.clone();
            let merge_up = upstream.clone();
            let rebase_up = upstream.clone();
            let delete_up = upstream.clone();

            div()
                .mt(px(level4_mt))
                .w(px(LEVEL4_WIDTH))
                .flex_shrink_0()
                .rounded_xl()
                .bg(c(BG_PANEL))
                .border_1()
                .border_color(c(BORDER_STRONG))
                .shadow(modal_shadow())
                .py_1p5()
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(render_cascade_action_row(
                    "code-l4-new-from",
                    IconName::Plus,
                    TEXT_PRIMARY,
                    format!("基于 '{upstream}' 新建分支..."),
                    false,
                    false,
                    cx.listener(move |this, _, window, cx| {
                        let repo_root = this.git.active_repo().map(|r| r.host_root.clone());
                        this.open_create_branch_modal(
                            Some(new_from_up.clone()),
                            repo_root,
                            window,
                            cx,
                        );
                    }),
                ))
                .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                .child(render_cascade_action_row(
                    "code-l4-merge",
                    IconName::GitMerge,
                    TEXT_SECONDARY,
                    format!("合并 '{upstream}' 到当前"),
                    busy,
                    false,
                    cx.listener(move |this, _, window, cx| {
                        this.git_merge_branch(merge_up.clone(), window, cx);
                    }),
                ))
                .child(render_cascade_action_row(
                    "code-l4-rebase",
                    IconName::GitBranch,
                    TEXT_SECONDARY,
                    format!("变基当前分支到 '{upstream}'"),
                    busy,
                    false,
                    cx.listener(move |this, _, window, cx| {
                        this.git_rebase_branch(rebase_up.clone(), window, cx);
                    }),
                ))
                .child(div().h(px(1.0)).w_full().my_1().bg(c(BORDER_SUBTLE)))
                .child(render_cascade_action_row(
                    "code-l4-delete-remote",
                    IconName::Trash,
                    ACCENT_RED,
                    "删除远程分支 (Delete)".to_owned(),
                    busy,
                    true,
                    cx.listener(move |this, _, _, cx| {
                        this.git_delete_remote_branch(delete_up.clone(), cx);
                    }),
                ))
        });

        div()
            .flex()
            .flex_row()
            .items_start()
            .gap(px(CASCADE_GAP))
            .child(level1_card)
            .when_some(level2_card, |row, card| row.child(card))
            .when_some(level3_card, |row, card| row.child(card))
            .when_some(level4_card, |row, card| row.child(card))
    }

    fn render_branch_error_banner(&self, err: String) -> impl IntoElement {
        div()
            .px_3()
            .py_1p5()
            .bg(c(ACCENT_RED_BG))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .text_size(crate::theme::text_caption())
            .text_color(c(ACCENT_RED))
            .child(err)
    }

    /// Centered IDEA-style "Create New Branch" dialog (`CodeOverlay::CreateBranch`).
    pub(crate) fn render_create_branch_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.git.in_flight_op.is_some();
        let checkout = self.git.new_branch_checkout;
        let overwrite = self.git.new_branch_overwrite;
        let base_ref = self.git.new_branch_from.clone();
        let title = match base_ref.as_deref() {
            Some(base) => format!("基于 '{base}' 新建分支"),
            None => "新建分支".to_owned(),
        };

        let target_root = self
            .git
            .new_branch_repo
            .as_ref()
            .or(self.git.active_repo_root.as_ref());
        let (selected_idx, selected_repo_name) = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .find(|(_, s)| target_root.is_some_and(|r| r == &s.repo.host_root))
            .map(|(ix, s)| (ix, s.repo.name.clone()))
            .or_else(|| {
                self.git
                    .repos
                    .first()
                    .map(|r| (0, r.name.clone()))
            })
            .unwrap_or((0, "当前仓库".to_owned()));
        let selected_swatch = repo_swatch_color(selected_idx);

        let repo_options: Vec<(usize, std::path::PathBuf, String, String)> = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .map(|(ix, s)| {
                (
                    ix,
                    s.repo.host_root.clone(),
                    s.repo.name.clone(),
                    s.branch.display_name(),
                )
            })
            .collect();
        let show_root_picker = !repo_options.is_empty();
        let current_target_root = target_root.cloned();
        let weak_view = cx.entity().downgrade();

        div()
            .w(px(450.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Modal header
            .child(
                div()
                    .h(px(44.0))
                    .px_4()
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
                            .child(icon(IconName::GitBranch, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .id("code-create-branch-close")
                            .w(px(26.0))
                            .h(px(26.0))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            }))
                            .child(icon(IconName::X, 14.0).text_color(c(TEXT_MUTED))),
                    ),
            )
            // Body fields
            .child(
                div()
                    .px_4()
                    .py_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    // Row 1: Branch Name
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .w(px(76.0))
                                    .flex_shrink_0()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("分支名称:"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(32.0))
                                    .px_2p5()
                                    .rounded(px(crate::theme::RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(ACCENT_BLUE))
                                    .shadow(crate::ui::control_inset_shadow())
                                    .flex()
                                    .items_center()
                                    .child(
                                        Input::new(&self.git.new_branch_input)
                                            .w_full()
                                            .appearance(false)
                                            .bordered(false),
                                    ),
                            ),
                    )
                    // Row 2: Target Repository (Root)
                    .when(show_root_picker, |col| {
                        let options = repo_options.clone();
                        let active_root = current_target_root.clone();
                        let view = weak_view.clone();
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .w(px(76.0))
                                        .flex_shrink_0()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("目标仓库:"),
                                )
                                .child(
                                    Popover::new("code-create-branch-root-popover")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("code-create-branch-root-trigger")
                                                .ghost()
                                                .compact()
                                                .w(px(330.0))
                                                .h(px(32.0))
                                                .px_0()
                                                .child(
                                                    div()
                                                        .w(px(330.0))
                                                        .h(px(32.0))
                                                        .px_2p5()
                                                        .rounded(px(crate::theme::RADIUS_MD))
                                                        .bg(c(BG_CARD))
                                                        .border_1()
                                                        .border_color(c(BORDER_SUBTLE))
                                                        .shadow(crate::ui::control_inset_shadow())
                                                        .hover(|s| {
                                                            s.bg(c(BG_HOVER))
                                                                .border_color(c(BORDER_STRONG))
                                                        })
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
                                                                .gap_2()
                                                                .child(
                                                                    div()
                                                                        .w(px(10.0))
                                                                        .h(px(10.0))
                                                                        .flex_shrink_0()
                                                                        .rounded(px(2.5))
                                                                        .bg(c(selected_swatch)),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_size(
                                                                            crate::theme::text_caption(),
                                                                        )
                                                                        .text_color(c(TEXT_PRIMARY))
                                                                        .child(
                                                                            selected_repo_name
                                                                                .clone(),
                                                                        ),
                                                                ),
                                                        )
                                                        .child(
                                                            icon(IconName::ChevronDown, 12.0)
                                                                .flex_shrink_0()
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _, cx| {
                                            let pop = cx.entity();
                                            crate::ui::menu_panel()
                                                .w(px(330.0))
                                                .max_h(px(260.0))
                                                .mt_1()
                                                .child(
                                                    div()
                                                        .id("code-create-branch-root-list")
                                                        .overflow_y_scroll()
                                                        .max_h(px(248.0))
                                                        .flex()
                                                        .flex_col()
                                                        .gap_0p5()
                                                        .children(options.iter().map(
                                                            |(ix, root, name, branch)| {
                                                                let selected = active_root
                                                                    .as_ref()
                                                                    .is_some_and(|r| r == root);
                                                                let root_pick = root.clone();
                                                                let view = view.clone();
                                                                let pop = pop.clone();
                                                                let swatch =
                                                                    repo_swatch_color(*ix);
                                                                crate::ui::menu_item_row(
                                                                    SharedString::from(format!(
                                                                        "code-cb-root-{ix}"
                                                                    )),
                                                                    selected,
                                                                )
                                                                .on_click(move |_, window, cx| {
                                                                    pop.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    let _ = view.update(
                                                                        cx,
                                                                        |this, cx| {
                                                                            this.git.new_branch_repo =
                                                                                Some(
                                                                                    root_pick
                                                                                        .clone(),
                                                                                );
                                                                            cx.notify();
                                                                        },
                                                                    );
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
                                                                                .w(px(10.0))
                                                                                .h(px(10.0))
                                                                                .flex_shrink_0()
                                                                                .rounded(px(2.5))
                                                                                .bg(c(swatch)),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .truncate()
                                                                                .text_color(c(
                                                                                    TEXT_PRIMARY,
                                                                                ))
                                                                                .child(
                                                                                    name.clone(),
                                                                                ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .max_w(px(120.0))
                                                                        .truncate()
                                                                        .font_family(
                                                                            "JetBrains Mono",
                                                                        )
                                                                        .text_size(
                                                                            crate::theme::text_micro(),
                                                                        )
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .child(branch.clone()),
                                                                )
                                                            },
                                                        )),
                                                )
                                        }),
                                ),
                        )
                    })
                    // Row 3: Options (Checkout branch | Overwrite existing branch)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().w(px(76.0)).flex_shrink_0())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_4()
                                    .child(
                                        div()
                                            .id("code-create-branch-opt-checkout")
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git.new_branch_checkout =
                                                    !this.git.new_branch_checkout;
                                                cx.notify();
                                            }))
                                            .child(self.render_git_checkbox(
                                                "code-cb-chk-checkout".into(),
                                                checkout,
                                                cx.listener(|this, _, _, cx| {
                                                    this.git.new_branch_checkout =
                                                        !this.git.new_branch_checkout;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("创建后立即检出"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("code-create-branch-opt-overwrite")
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git.new_branch_overwrite =
                                                    !this.git.new_branch_overwrite;
                                                cx.notify();
                                            }))
                                            .child(self.render_git_checkbox(
                                                "code-cb-chk-overwrite".into(),
                                                overwrite,
                                                cx.listener(|this, _, _, cx| {
                                                    this.git.new_branch_overwrite =
                                                        !this.git.new_branch_overwrite;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(
                                                div()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_SECONDARY))
                                                    .child("覆盖同名已有分支"),
                                            ),
                                    ),
                            ),
                    )
                    .when_some(self.overlay_error.clone(), |col, err| {
                        col.child(
                            div()
                                .px_2p5()
                                .py_1p5()
                                .rounded_md()
                                .bg(c(ACCENT_RED_BG))
                                .text_size(crate::theme::text_caption())
                                .text_color(c(ACCENT_RED))
                                .child(err),
                        )
                    }),
            )
            // Modal footer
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
                        compact_button("code-create-branch-cancel")
                            .h(px(30.0))
                            .px_3()
                            .text_size(crate::theme::text_ui())
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            })),
                    )
                    .child(
                        primary_button("code-create-branch-submit")
                            .disabled(busy)
                            .label(if busy { "创建中..." } else { "创建" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.git_create_branch(window, cx);
                            })),
                    ),
            )
    }

    fn render_inline_checkout_rev_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                primary_button("code-git-checkout-rev-confirm")
                    .h(px(28.0))
                    .px_2p5()
                    .text_size(crate::theme::text_caption())
                    .label("检出")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.git_checkout_revision(window, cx);
                    })),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_branch_tree_list(
        &self,
        repo_name: &str,
        local_tree: &[BranchTreeNode],
        remote_tree: &[BranchTreeNode],
        local_count: usize,
        remote_count: usize,
        local_collapsed: bool,
        remote_collapsed: bool,
        force_expand: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .w_full()
            .flex()
            .flex_col()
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
            .when(!local_tree.is_empty(), |d| {
                d.child(self.render_branch_section_header(
                    "local",
                    format!("Local Branches in {repo_name} ({local_count})"),
                    local_collapsed,
                    cx,
                ))
                .when(!local_collapsed, |col| {
                    col.children(
                        local_tree
                            .iter()
                            .map(|node| self.render_branch_tree_node(node, 0, force_expand, cx)),
                    )
                })
            })
            .when(!remote_tree.is_empty(), |d| {
                d.child(self.render_branch_section_header(
                    "remote",
                    format!("Remote Branches in {repo_name} ({remote_count})"),
                    remote_collapsed,
                    cx,
                ))
                .when(!remote_collapsed, |col| {
                    col.children(
                        remote_tree
                            .iter()
                            .map(|node| self.render_branch_tree_node(node, 0, force_expand, cx)),
                    )
                })
            })
            .when(
                !self.git.branches_loading && local_tree.is_empty() && remote_tree.is_empty(),
                |d| {
                    d.child(
                        div()
                            .p_5()
                            .text_center()
                            .text_size(crate::theme::text_caption())
                            .text_color(c(TEXT_MUTED))
                            .child("没有匹配的分支"),
                    )
                },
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
        let is_fav = self.git.favorite_branches.contains(&branch.name);
        let menu_open = self.git.expanded_branch_menu.as_deref() == Some(branch.full_ref.as_str());

        let full_ref_toggle = branch.full_ref.clone();
        let fav_name = branch.name.clone();
        let upstream = branch.upstream.clone();
        let row_id = SharedString::from(format!("code-bleaf-{}", branch.full_ref));
        let fav_id = SharedString::from(format!("code-bfav-{}", branch.full_ref));

        div()
            .id(row_id)
            .h(px(28.0))
            .pl(px(indent))
            .pr_2p5()
            .mx_1()
            .rounded_md()
            .cursor_pointer()
            .bg(if menu_open {
                c(ACCENT_BLUE_BG)
            } else if is_current {
                c(BG_ACTIVE)
            } else {
                c(BG_PANEL)
            })
            .hover(|s| {
                s.bg(if menu_open {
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
                this.git.expanded_branch_menu = Some(full_ref_toggle.clone());
                this.git.tracked_branch_submenu_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .flex_shrink_0()
                    .max_w(px(195.0))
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
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                    .child(icon(IconName::GitBranch, 12.0).text_color(if is_current || menu_open {
                        c(ACCENT_BLUE)
                    } else {
                        c(TEXT_MUTED)
                    }))
                    .child(
                        div()
                            .truncate()
                            .text_size(crate::theme::text_caption())
                            .font_weight(if is_current || menu_open {
                                gpui::FontWeight::SEMIBOLD
                            } else {
                                gpui::FontWeight::NORMAL
                            })
                            .text_color(if is_current || menu_open {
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
                        icon(IconName::ChevronRight, 11.0).text_color(if menu_open {
                            c(ACCENT_BLUE)
                        } else {
                            c(TEXT_MUTED)
                        }),
                    ),
            )
    }
}

fn render_cascade_action_row(
    id: &'static str,
    symbol: IconName,
    icon_color: u32,
    label: String,
    disabled: bool,
    danger: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(28.0))
        .px_2p5()
        .mx_1()
        .rounded_md()
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| {
                    if danger {
                        s.bg(c(ACCENT_RED_BG)).text_color(c(ACCENT_RED))
                    } else {
                        s.bg(c(TREE_ROW_HOVER_BG))
                    }
                })
                .on_click(on_click)
        })
        .flex()
        .items_center()
        .gap_2()
        .child(icon(symbol, 13.0).text_color(if disabled {
            c(TEXT_MUTED)
        } else {
            c(icon_color)
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(crate::theme::text_caption())
                .text_color(if disabled {
                    c(TEXT_MUTED)
                } else if danger {
                    c(ACCENT_RED)
                } else {
                    c(TEXT_PRIMARY)
                })
                .child(label),
        )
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
