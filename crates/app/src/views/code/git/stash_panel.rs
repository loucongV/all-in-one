//! IDEA-style multi-repository `Stash` tab inside the left Commit tool window:
//! - Collapsible inline Create Stash form (toggled from header `+` or Commit toolbar)
//! - Top multi-repo grouped Stash list with IDEA color swatches and branch badges
//! - Draggable horizontal splitter
//! - Bottom selected Stash file preview with Show Diff / Expand / Collapse toolbar
//! - Bottom `Apply`, `Pop`, and `Drop` action bar.

use std::path::PathBuf;

use aio_code::GitRepoSnapshot;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Disableable as _;
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;

use super::branches_modal::repo_swatch_color;
use super::commit_panel::format_file_count;
use super::{GitStashOp, git_kind_color};
use crate::theme::{
    ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED_BG, BG_CANVAS, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    TREE_BG, TREE_ROW_HOVER_BG, TREE_ROW_SELECTED_BG, c, compact_button, icon, primary_button, tip,
};
use crate::views::code::{CodePanelResizeTarget, CodeWorkbenchView, EditorPane};
use crate::views::modals::{form_input, modal_shadow};

impl CodeWorkbenchView {
    pub(super) fn render_stash_tab_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.git.in_flight_op.is_some();

        // Aggregate all repositories that currently hold stashes (matching IDEA multi-repo Stash view).
        let repos_with_stashes: Vec<(usize, &GitRepoSnapshot)> = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.stashes.is_empty())
            .collect();

        // Active selected stash `(repo_root, stash_ref)` — `None` by default so the bottom
        // preview pane stays collapsed until the user selects a specific stash entry.
        let selected_key = self.git.expanded_stash.clone().filter(|(root, r)| {
            self.git.snapshots.iter().any(|s| {
                &s.repo.host_root == root && s.stashes.iter().any(|st| &st.reference == r)
            })
        });

        let selected_repo_meta: Option<(usize, String)> = selected_key.as_ref().and_then(|(root, _)| {
            self.git
                .snapshots
                .iter()
                .enumerate()
                .find(|(_, s)| &s.repo.host_root == root)
                .map(|(ix, s)| (ix, s.repo.name.clone()))
        });
        let selected_files = selected_key
            .as_ref()
            .and_then(|k| self.git.stash_files_cache.get(k).cloned());
        let first_diff_file = selected_key.as_ref().and_then(|(root, r)| {
            selected_files
                .as_ref()
                .and_then(|fs| fs.first())
                .map(|f| (root.clone(), r.clone(), f.rel_path.clone()))
        });
        let can_act = !busy && selected_key.is_some();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top Pane: IDEA multi-repo grouped Stash list
            .child(
                div()
                    .id("code-git-stash-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .py_1()
                    .when(repos_with_stashes.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_8()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .child(icon(IconName::Archive, 18.0).text_color(c(TEXT_MUTED)))
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .text_color(c(TEXT_MUTED))
                                        .child("暂无 Stash 暂存记录"),
                                )
                                .child(
                                    compact_button("code-git-stash-empty-create")
                                        .h(px(28.0))
                                        .px_3()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_create_stash_modal(window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    icon(IconName::Plus, 12.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                                .child("暂存当前更改"),
                                        ),
                                ),
                        )
                    })
                    .children(repos_with_stashes.iter().map(|(repo_idx, snap)| {
                        let repo_root = snap.repo.host_root.clone();
                        let toggle_root = repo_root.clone();
                        let collapsed = !self.git.expanded_stash_repos.contains(&repo_root);
                        let swatch = repo_swatch_color(*repo_idx);
                        let selected_ref = selected_key.as_ref();

                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            // Repo group header row: `⌄ [swatch] finance-backend-platform  3`
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-stash-repo-hdr-{repo_idx}"
                                    )))
                                    .mx_1()
                                    .h(px(26.0))
                                    .px_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.git.expanded_stash_repos.remove(&toggle_root) {
                                            this.git
                                                .expanded_stash_repos
                                                .insert(toggle_root.clone());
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
                                            .w(px(10.0))
                                            .h(px(10.0))
                                            .rounded(px(2.5))
                                            .flex_shrink_0()
                                            .bg(c(swatch)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(crate::theme::text_caption())
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(snap.repo.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_MUTED))
                                            .child(snap.stashes.len().to_string()),
                                    ),
                            )
                            // Stash rows under this repo
                            .when(!collapsed, |list| {
                                list.children(snap.stashes.iter().enumerate().map(|(ix, stash)| {
                                    let sel_repo = repo_root.clone();
                                    let sel_ref = stash.reference.clone();
                                    let is_selected = selected_ref
                                        .is_some_and(|(r, rf)| r == &repo_root && rf == &stash.reference);
                                    div()
                                        .id(SharedString::from(format!(
                                            "code-git-stash-item-{repo_idx}-{ix}"
                                        )))
                                        .mx_1()
                                        .h(px(26.0))
                                        .pl(px(24.0))
                                        .pr_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if is_selected {
                                            c(TREE_ROW_SELECTED_BG)
                                        } else {
                                            c(TREE_BG)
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
                                        .justify_between()
                                        .gap_2()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_stash(
                                                sel_repo.clone(),
                                                sel_ref.clone(),
                                                cx,
                                            );
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(crate::theme::text_caption())
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(stash.message.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(stash.relative_time.clone()),
                                                )
                                                .when_some(stash.branch.clone(), |meta, br| {
                                                    meta.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_0p5()
                                                            .max_w(px(130.0))
                                                            .child(
                                                                icon(IconName::GitBranch, 10.0)
                                                                    .text_color(c(ACCENT_GREEN)),
                                                            )
                                                            .child(
                                                                div()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_size(crate::theme::text_micro())
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child(br),
                                                            ),
                                                    )
                                                }),
                                        )
                                }))
                            })
                    })),
            )
            // Draggable horizontal splitter + Bottom Stash Files preview (collapsed by default
            // until the user selects a specific Stash entry)
            .when(selected_key.is_some(), |panel| {
                let files_collapsed = self.git.stash_files_collapsed;
                panel
                    .child(self.render_panel_resize_handle(
                        "code-resize-git-stash-files",
                        CodePanelResizeTarget::GitStashFilesPane,
                        self.git.stash_files_height,
                        false,
                        cx,
                    ))
                    .child(
                        div()
                            .h(px(self.git.stash_files_height))
                            .w_full()
                            .flex_shrink_0()
                            .bg(c(TREE_BG))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            // Mini toolbar: [Show Diff] | [Toggle Expand] [Close preview]
                            .child(
                                div()
                                    .h(px(28.0))
                                    .w_full()
                                    .flex_shrink_0()
                                    .px_2()
                                    .border_b_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child({
                                                let target = first_diff_file.clone();
                                                self.render_commit_toolbar_btn(
                                                    "code-stash-tb-diff",
                                                    IconName::FileDiff,
                                                    "查看暂存文件对比 (Show Diff)",
                                                    target.is_some(),
                                                    false,
                                                    cx.listener(move |this, _, _, cx| {
                                                        if let Some((repo, sref, rel)) =
                                                            target.clone()
                                                        {
                                                            this.open_stash_diff(
                                                                repo, sref, rel, cx,
                                                            );
                                                        }
                                                    }),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .child(self.render_commit_toolbar_btn(
                                                "code-stash-tb-toggle-files",
                                                if files_collapsed {
                                                    IconName::ChevronsUpDown
                                                } else {
                                                    IconName::ChevronsDownUp
                                                },
                                                if files_collapsed {
                                                    "展开文件列表"
                                                } else {
                                                    "收起文件列表"
                                                },
                                                true,
                                                false,
                                                cx.listener(|this, _, _, cx| {
                                                    this.git.stash_files_collapsed =
                                                        !this.git.stash_files_collapsed;
                                                    cx.notify();
                                                }),
                                            ))
                                            .child(self.render_commit_toolbar_btn(
                                                "code-stash-tb-close",
                                                IconName::X,
                                                "收起暂存文件预览",
                                                true,
                                                false,
                                                cx.listener(|this, _, _, cx| {
                                                    this.git.expanded_stash = None;
                                                    cx.notify();
                                                }),
                                            )),
                                    ),
                            )
                            // Scrollable file list for the selected stash
                            .child(
                                div()
                                    .id("code-git-stash-files-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .w_full()
                                    .overflow_y_scroll()
                                    .py_1()
                                    .when(
                                        self.git.stash_files_loading && selected_files.is_none(),
                                        |d| {
                                            d.child(
                                                div()
                                                    .px_3()
                                                    .py_3()
                                                    .text_size(crate::theme::text_caption())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("正在加载文件列表..."),
                                            )
                                        },
                                    )
                                    .when_some(
                                        selected_key.clone().zip(selected_files),
                                        |d, ((sel_repo, sel_ref), file_list)| {
                                            let (repo_idx, repo_name) = selected_repo_meta
                                                .clone()
                                                .unwrap_or_else(|| (0, "仓库".to_owned()));
                                            let swatch = repo_swatch_color(repo_idx);
                                            let count_label = format_file_count(file_list.len());
                                            d.child(
                                                div()
                                                    .id("code-stash-files-repo-hdr")
                                                    .mx_1()
                                                    .h(px(26.0))
                                                    .px_1p5()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.git.stash_files_collapsed =
                                                            !this.git.stash_files_collapsed;
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(
                                                            if files_collapsed {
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
                                                            .w(px(10.0))
                                                            .h(px(10.0))
                                                            .rounded(px(2.5))
                                                            .flex_shrink_0()
                                                            .bg(c(swatch)),
                                                    )
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(crate::theme::text_caption())
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_PRIMARY))
                                                            .child(repo_name),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(crate::theme::text_caption())
                                                            .text_color(c(TEXT_MUTED))
                                                            .child(count_label),
                                                    ),
                                            )
                                            .when(!files_collapsed, |list| {
                                                list.children(file_list.into_iter().enumerate().map(
                                                    |(fix, file)| {
                                                        let d_repo = sel_repo.clone();
                                                        let d_ref = sel_ref.clone();
                                                        let d_rel = file.rel_path.clone();
                                                        let open_path = self
                                                            .git
                                                            .repo_by_root(&sel_repo)
                                                            .map(|r| r.host_file_path(&file.rel_path))
                                                            .unwrap_or_else(|| {
                                                                sel_repo.join(&file.rel_path)
                                                            });
                                                        let can_open_source = file.status
                                                            != aio_code::GitFileKind::Deleted;
                                                        let color = git_kind_color(file.status);
                                                        let fname = file.file_name().to_owned();
                                                        let pdir =
                                                            file.parent_dir().map(str::to_owned);
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "code-stash-file-row-{fix}"
                                                            )))
                                                            .group("git-stash-file-row")
                                                            .mx_1()
                                                            .h(px(24.0))
                                                            .pl(px(24.0))
                                                            .pr_1p5()
                                                            .rounded_md()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.open_stash_diff(
                                                                        d_repo.clone(),
                                                                        d_ref.clone(),
                                                                        d_rel.clone(),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child(
                                                                div()
                                                                    .w(px(14.0))
                                                                    .flex_shrink_0()
                                                                    .text_size(
                                                                        crate::theme::text_micro(),
                                                                    )
                                                                    .font_weight(
                                                                        gpui::FontWeight::BOLD,
                                                                    )
                                                                    .text_color(c(color))
                                                                    .child(file.status.short_code()),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .flex()
                                                                    .items_baseline()
                                                                    .gap_1p5()
                                                                    .overflow_hidden()
                                                                    .child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .text_size(
                                                                                crate::theme::text_caption(),
                                                                            )
                                                                            .text_color(c(color))
                                                                            .child(fname),
                                                                    )
                                                                    .when_some(pdir, |el, parent| {
                                                                        el.child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .truncate()
                                                                                .text_size(
                                                                                    crate::theme::text_micro(),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child(parent),
                                                                        )
                                                                    }),
                                                            )
                                                            .when(can_open_source, |row| {
                                                                row.child(
                                                                    div()
                                                                        .id(SharedString::from(format!(
                                                                            "code-stash-file-open-{fix}"
                                                                        )))
                                                                        .w(px(18.0))
                                                                        .h(px(18.0))
                                                                        .flex_shrink_0()
                                                                        .rounded_sm()
                                                                        .invisible()
                                                                        .group_hover(
                                                                            "git-stash-file-row",
                                                                            |s| s.visible(),
                                                                        )
                                                                        .hover(|s| s.bg(c(BG_HOVER)))
                                                                        .tooltip(tip("打开源文件"))
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_center()
                                                                        .on_mouse_down(
                                                                            MouseButton::Left,
                                                                            |_, _, cx| {
                                                                                cx.stop_propagation();
                                                                            },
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
                                                                            icon(
                                                                                IconName::FileCode,
                                                                                11.0,
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_SECONDARY,
                                                                            )),
                                                                        ),
                                                                )
                                                            })
                                                    },
                                                ))
                                            })
                                        },
                                    ),
                            ),
                    )
            })
            // Shared in-flight / feedback status banners
            .children(self.render_git_status_banners(cx))
            // IDEA Bottom Stash Action Bar (shown when a Stash is selected)
            .when(selected_key.is_some(), |panel| {
                panel.child(
                    div()
                        .h(px(40.0))
                        .w_full()
                        .flex_shrink_0()
                        .px_2p5()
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
                                .gap_2()
                                .child({
                                    let sel = selected_key.clone();
                                    compact_button("code-stash-footer-apply")
                                        .h(px(26.0))
                                        .px_3()
                                        .disabled(!can_act)
                                        .label("Apply")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some((repo, sref)) = sel.clone() {
                                                this.git_stash_action(
                                                    repo,
                                                    sref,
                                                    GitStashOp::Apply,
                                                    cx,
                                                );
                                            }
                                        }))
                                })
                                .child({
                                    let sel = selected_key.clone();
                                    compact_button("code-stash-footer-pop")
                                        .h(px(26.0))
                                        .px_3()
                                        .disabled(!can_act)
                                        .label("Pop")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some((repo, sref)) = sel.clone() {
                                                this.git_stash_action(
                                                    repo,
                                                    sref,
                                                    GitStashOp::Pop,
                                                    cx,
                                                );
                                            }
                                        }))
                                }),
                        )
                        .child({
                            let sel = selected_key;
                            div()
                                .id("code-stash-footer-drop")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded_md()
                                .when(can_act, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some((repo, sref)) = sel.clone() {
                                                this.git_stash_action(
                                                    repo,
                                                    sref,
                                                    GitStashOp::Drop,
                                                    cx,
                                                );
                                            }
                                        }))
                                })
                                .tooltip(tip("删除选中的 Stash (git stash drop)"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(IconName::Trash, 13.0).text_color(if can_act {
                                    c(TEXT_SECONDARY)
                                } else {
                                    c(TEXT_MUTED)
                                }))
                        }),
                )
            })
    }

    /// Centered modal for creating a new Git Stash (`CodeOverlay::CreateStash`).
    pub(crate) fn render_create_stash_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.git.in_flight_op.is_some();
        let include_untracked = self.git.stash_include_untracked;
        let active_snap = self.git.active_snapshot();
        let active_repo_root = active_snap.map(|s| s.repo.host_root.clone());
        let active_repo_name = active_snap
            .map(|s| s.repo.name.clone())
            .unwrap_or_else(|| "当前仓库".to_owned());
        let active_branch = active_snap
            .map(|s| s.branch.display_name())
            .unwrap_or_default();
        let active_idx = active_repo_root
            .as_ref()
            .and_then(|root| self.git.repos.iter().position(|r| &r.host_root == root))
            .unwrap_or(0);

        let repo_items: Vec<(usize, String, String, PathBuf, bool)> = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .map(|(ix, snap)| {
                let is_active = active_repo_root.as_ref() == Some(&snap.repo.host_root);
                (
                    ix,
                    snap.repo.name.clone(),
                    snap.branch.display_name(),
                    snap.repo.host_root.clone(),
                    is_active,
                )
            })
            .collect();
        let weak_view = cx.entity().downgrade();

        div()
            .w(px(460.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.blur(cx);
            })
            // Header
            .child(
                div()
                    .h(px(46.0))
                    .px_4()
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
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(icon(IconName::Archive, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("暂存更改 (Stash)"),
                            ),
                    )
                    .child(
                        crate::ui::icon_action_trigger("code-create-stash-close", false)
                            .tooltip(tip("关闭 (Esc)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            }))
                            .child(icon(IconName::X, 14.0)),
                    ),
            )
            // Body
            .child(
                div()
                    .p_5()
                    .bg(c(BG_CANVAS))
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Target repository selector
                    .when(!repo_items.is_empty(), |body| {
                        body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1p5()
                                .child(
                                    div()
                                        .text_size(crate::theme::text_caption())
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(c(TEXT_SECONDARY))
                                        .child("目标仓库"),
                                )
                                .child(
                                    Popover::new("code-create-stash-repo-popover")
                                        .anchor(Anchor::TopLeft)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("code-create-stash-repo-trigger")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .w_full()
                                                .h(px(36.0))
                                                .px_3()
                                                .rounded(px(RADIUS_MD))
                                                .bg(c(BG_INPUT))
                                                .border_1()
                                                .border_color(c(BORDER_SUBTLE))
                                                .shadow(crate::ui::control_inset_shadow())
                                                .child(
                                                    div()
                                                        .w_full()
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
                                                                        .w(px(8.0))
                                                                        .h(px(8.0))
                                                                        .rounded(px(2.0))
                                                                        .flex_shrink_0()
                                                                        .bg(c(repo_swatch_color(
                                                                            active_idx,
                                                                        ))),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .truncate()
                                                                        .text_size(
                                                                            crate::theme::text_ui(),
                                                                        )
                                                                        .text_color(c(TEXT_PRIMARY))
                                                                        .child(active_repo_name),
                                                                )
                                                                .when(!active_branch.is_empty(), |r| {
                                                                    r.child(
                                                                        div()
                                                                            .flex_shrink_0()
                                                                            .font_family(
                                                                                "JetBrains Mono",
                                                                            )
                                                                            .text_size(
                                                                                crate::theme::text_micro(),
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_MUTED,
                                                                            ))
                                                                            .child(active_branch),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            icon(IconName::ChevronDown, 13.0)
                                                                .flex_shrink_0()
                                                                .text_color(c(TEXT_MUTED)),
                                                        ),
                                                ),
                                        )
                                        .content(move |_, _window, cx| {
                                            let pop = cx.entity();
                                            let items = repo_items.clone();
                                            let view = weak_view.clone();
                                            crate::ui::menu_panel()
                                                .w(px(420.0))
                                                .mt_1()
                                                .on_scroll(|_, _, cx| cx.stop_propagation())
                                                .child(
                                                    div()
                                                        .id("code-create-stash-repo-list")
                                                        .w_full()
                                                        .max_h(px(240.0))
                                                        .overflow_y_scroll()
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .flex()
                                                                .flex_col()
                                                                .gap(px(2.0))
                                                                .children(items.into_iter().map(
                                                                    move |(
                                                                        ix,
                                                                        name,
                                                                        branch,
                                                                        root,
                                                                        is_active,
                                                                    )| {
                                                                        let pop_item = pop.clone();
                                                                        let v = view.clone();
                                                                        crate::ui::menu_item_row(
                                                                            SharedString::from(format!(
                                                                                "code-create-stash-repo-opt-{ix}"
                                                                            )),
                                                                            is_active,
                                                                        )
                                                                        .w_full()
                                                                        .on_click(
                                                                            move |_, window, cx| {
                                                                                pop_item.update(
                                                                                    cx,
                                                                                    |st, cx| {
                                                                                        st.dismiss(
                                                                                            window,
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                                let _ = v.update(
                                                                                    cx,
                                                                                    |this, cx| {
                                                                                        this.select_active_git_repo(
                                                                                            root.clone(),
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                );
                                                                            },
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .flex()
                                                                                .items_center()
                                                                                .gap_2()
                                                                                .child(
                                                                                    div()
                                                                                        .w(px(8.0))
                                                                                        .h(px(8.0))
                                                                                        .rounded(px(
                                                                                            2.0,
                                                                                        ))
                                                                                        .flex_shrink_0()
                                                                                        .bg(c(
                                                                                            repo_swatch_color(
                                                                                                ix,
                                                                                            ),
                                                                                        )),
                                                                                )
                                                                                .child(
                                                                                    div()
                                                                                        .truncate()
                                                                                        .text_size(
                                                                                            crate::theme::text_ui(),
                                                                                        )
                                                                                        .text_color(
                                                                                            if is_active {
                                                                                                c(ACCENT_BLUE)
                                                                                            } else {
                                                                                                c(TEXT_PRIMARY)
                                                                                            },
                                                                                        )
                                                                                        .child(name),
                                                                                ),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .flex_shrink_0()
                                                                                .font_family(
                                                                                    "JetBrains Mono",
                                                                                )
                                                                                .text_size(
                                                                                    crate::theme::text_micro(),
                                                                                )
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                ))
                                                                                .child(branch),
                                                                        )
                                                                    },
                                                                )),
                                                        ),
                                                )
                                        }),
                                ),
                        )
                    })
                    // Stash message input
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("暂存说明"),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .child(form_input(&self.git.stash_msg_input, false)),
                            ),
                    )
                    // Include untracked toggle switch
                    .child(
                        div()
                            .id("code-create-stash-untracked-toggle")
                            .w_full()
                            .px_3p5()
                            .py_2p5()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.git.stash_include_untracked =
                                    !this.git.stash_include_untracked;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(crate::theme::text_ui())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("包含未跟踪文件"),
                            )
                            .child(crate::ui::pill_toggle(include_untracked)),
                    ),
            )
            // Footer
            .child(
                div()
                    .h(px(50.0))
                    .px_4()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        compact_button("code-create-stash-cancel")
                            .h(px(32.0))
                            .px_4()
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_overlay(window, cx);
                            })),
                    )
                    .child(
                        primary_button("code-create-stash-save")
                            .h(px(32.0))
                            .px_4()
                            .disabled(busy)
                            .label("保存暂存")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.git_stash_save(window, cx);
                            })),
                    ),
            )
    }
}
