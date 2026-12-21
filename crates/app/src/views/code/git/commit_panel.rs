//! IDEA-style left `Commit` tool window (`Commit` | `Stash` tabs).

use std::path::PathBuf;

use aio_code::GitChangeEntry;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::{Input, Textarea};

use super::{CommitPanelTab, DiffSource, git_kind_color};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED,
    ACCENT_RED_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BORDER_STRONG, BORDER_SUBTLE,
    IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG, TREE_ROW_HOVER_BG,
    TREE_ROW_SELECTED_BG, c, fs, icon, tip,
};
use crate::views::code::{CodeWorkbenchView, EditorPane};
use crate::views::workspace_sidebar::SidebarLayout;

impl CodeWorkbenchView {
    pub(crate) fn render_commit_tool_window(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_tab = self.git.commit_tab;
        let change_count = self.git.total_changes();
        let stash_count = self.git.total_stashes();

        layout
            .panel()
            .bg(c(TREE_BG))
            .overflow_hidden()
            .child(
                // IDEA New UI Commit tool window header: [Commit] [Stash] + actions
                div()
                    .h(px(36.0))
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
                            .min_w_0()
                            .child(self.render_commit_header_tab(
                                "code-git-tab-commit",
                                "Commit",
                                change_count,
                                active_tab == CommitPanelTab::Commit,
                                CommitPanelTab::Commit,
                                cx,
                            ))
                            .child(self.render_commit_header_tab(
                                "code-git-tab-stash",
                                "Stash",
                                stash_count,
                                active_tab == CommitPanelTab::Stash,
                                CommitPanelTab::Stash,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .flex_shrink_0()
                            .when(active_tab == CommitPanelTab::Commit, |d| {
                                d.child(
                                    div()
                                        .id("code-git-rollback-checked")
                                        .w(px(24.0))
                                        .h(px(24.0))
                                        .rounded_md()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                        .tooltip(tip("回滚当前仓库已勾选的文件"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.git_rollback_checked(window, cx);
                                        }))
                                        .child(
                                            icon(IconName::Undo2, 13.5)
                                                .text_color(c(TEXT_SECONDARY)),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id("code-git-refresh")
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .tooltip(tip("刷新 Git 状态"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_git(cx);
                                    }))
                                    .child(
                                        icon(IconName::RefreshCw, 13.5)
                                            .text_color(if self.git.loading {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            }),
                                    ),
                            ),
                    ),
            )
            .child(if self.active_workspace().is_none() {
                self.render_git_empty_state("打开代码工作空间后可查看 Git 变更", cx)
                    .into_any_element()
            } else if self.git.repos.is_empty() && !self.git.loading {
                self.render_git_empty_state("当前工作空间未检测到 Git 仓库", cx)
                    .into_any_element()
            } else {
                match active_tab {
                    CommitPanelTab::Commit => self.render_commit_tab_body(cx).into_any_element(),
                    CommitPanelTab::Stash => self.render_stash_tab_body(cx).into_any_element(),
                }
            })
    }

    fn render_commit_header_tab(
        &self,
        id: &'static str,
        label: &'static str,
        count: usize,
        active: bool,
        tab: CommitPanelTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(23.0))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(TREE_BG) })
            .border_1()
            .border_color(if active {
                c(ACCENT_BLUE)
            } else {
                c(TREE_BG)
            })
            .hover(|s| {
                if active {
                    s
                } else {
                    s.bg(c(TREE_ROW_HOVER_BG))
                }
            })
            .flex()
            .items_center()
            .gap_1()
            .text_size(fs(11.5))
            .text_color(if active {
                c(TEXT_PRIMARY)
            } else {
                c(TEXT_SECONDARY)
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_commit_panel_tab(tab, cx);
            }))
            .child(label)
            .when(count > 0, |d| {
                d.child(
                    div()
                        .text_size(fs(10.0))
                        .text_color(if active { c(ACCENT_BLUE) } else { c(TEXT_MUTED) })
                        .child(count.to_string()),
                )
            })
    }

    fn render_git_empty_state(
        &self,
        message: &'static str,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        div()
            .flex_1()
            .w_full()
            .px_4()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(icon(IconName::GitBranch, 20.0).text_color(c(TEXT_MUTED)))
            .child(
                div()
                    .text_size(fs(12.0))
                    .text_color(c(TEXT_MUTED))
                    .text_center()
                    .child(message),
            )
    }

    fn render_commit_tab_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let multi_repo = self.git.snapshots.len() > 1;
        let checked_count = self.git.checked_count();
        let busy = self.git.in_flight_op.is_some();
        let can_commit = !busy && (checked_count > 0 || self.git.amend);

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                // Scrollable changes list (IDEA Changes / Unversioned Files tree)
                div()
                    .id("code-git-changes-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .py_1()
                    .when(self.git.total_changes() == 0, |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_6()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_1p5()
                                .child(icon(IconName::Check, 16.0).text_color(c(ACCENT_GREEN)))
                                .child(
                                    div()
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(if self.git.loading {
                                            "正在扫描工作区变更..."
                                        } else {
                                            "工作区干净，暂无待提交变更"
                                        }),
                                ),
                        )
                    })
                    .when(self.git.total_changes() > 0, |d| {
                        d.children(self.git.snapshots.iter().enumerate().map(|(repo_idx, snap)| {
                            let repo_root = snap.repo.host_root.clone();
                            let repo_collapsed = self.git.collapsed_repos.contains(&repo_root);
                            let tracked: Vec<&GitChangeEntry> = snap
                                .changes
                                .iter()
                                .filter(|c| !c.is_untracked_only())
                                .collect();
                            let untracked: Vec<&GitChangeEntry> = snap
                                .changes
                                .iter()
                                .filter(|c| c.is_untracked_only())
                                .collect();

                            let repo_all_keys: Vec<(PathBuf, String)> = snap
                                .changes
                                .iter()
                                .map(|c| (c.repo_root.clone(), c.rel_path.clone()))
                                .collect();
                            let repo_checked = repo_all_keys
                                .iter()
                                .filter(|k| self.git.checked_files.contains(*k))
                                .count();
                            let repo_all_checked =
                                !repo_all_keys.is_empty() && repo_checked == repo_all_keys.len();

                            let tracked_keys: Vec<(PathBuf, String)> = tracked
                                .iter()
                                .map(|c| (c.repo_root.clone(), c.rel_path.clone()))
                                .collect();
                            let tracked_all_checked = !tracked_keys.is_empty()
                                && tracked_keys
                                    .iter()
                                    .all(|k| self.git.checked_files.contains(k));

                            let untracked_keys: Vec<(PathBuf, String)> = untracked
                                .iter()
                                .map(|c| (c.repo_root.clone(), c.rel_path.clone()))
                                .collect();
                            let untracked_all_checked = !untracked_keys.is_empty()
                                && untracked_keys
                                    .iter()
                                    .all(|k| self.git.checked_files.contains(k));

                            div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .when(multi_repo && !snap.changes.is_empty(), |box_el| {
                                    let toggle_root = repo_root.clone();
                                    let check_keys = repo_all_keys.clone();
                                    box_el.child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "code-git-repo-hdr-{repo_idx}"
                                            )))
                                            .h(px(26.0))
                                            .px_2()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if !this.git.collapsed_repos.remove(&toggle_root) {
                                                    this.git
                                                        .collapsed_repos
                                                        .insert(toggle_root.clone());
                                                }
                                                cx.notify();
                                            }))
                                            .child(
                                                icon(
                                                    if repo_collapsed {
                                                        IconName::ChevronRight
                                                    } else {
                                                        IconName::ChevronDown
                                                    },
                                                    11.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(self.render_git_checkbox(
                                                SharedString::from(format!(
                                                    "code-git-repo-chk-{repo_idx}"
                                                )),
                                                repo_all_checked,
                                                cx.listener(move |this, _, _, cx| {
                                                    this.toggle_git_group_checked(
                                                        check_keys.clone(),
                                                        !repo_all_checked,
                                                        cx,
                                                    );
                                                }),
                                            ))
                                            .child(
                                                icon(IconName::FolderGit2, 12.0)
                                                    .text_color(c(ACCENT_BLUE)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(12.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(snap.repo.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!(
                                                        "{} · {}",
                                                        snap.branch.display_name(),
                                                        snap.changes.len()
                                                    )),
                                            ),
                                    )
                                })
                                .when(!repo_collapsed, |box_el| {
                                    let indent = if multi_repo { 12.0 } else { 4.0 };
                                    box_el
                                        .when(!tracked.is_empty(), |g| {
                                            let keys = tracked_keys.clone();
                                            g.child(
                                                div()
                                                    .h(px(24.0))
                                                    .pl(px(indent + 4.0))
                                                    .pr_2()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .child(self.render_git_checkbox(
                                                        SharedString::from(format!(
                                                            "code-git-tracked-chk-{repo_idx}"
                                                        )),
                                                        tracked_all_checked,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.toggle_git_group_checked(
                                                                keys.clone(),
                                                                !tracked_all_checked,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(fs(11.5))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(TEXT_SECONDARY))
                                                            .child(format!(
                                                                "变更 ({})",
                                                                tracked.len()
                                                            )),
                                                    ),
                                            )
                                            .children(tracked.iter().enumerate().map(
                                                |(ix, entry)| {
                                                    self.render_change_row(
                                                        repo_idx,
                                                        "t",
                                                        ix,
                                                        entry,
                                                        indent + 12.0,
                                                        cx,
                                                    )
                                                },
                                            ))
                                        })
                                        .when(!untracked.is_empty(), |g| {
                                            let keys = untracked_keys.clone();
                                            let collapsed = self.git.unversioned_collapsed;
                                            g.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-git-untracked-hdr-{repo_idx}"
                                                    )))
                                                    .h(px(24.0))
                                                    .pl(px(indent + 4.0))
                                                    .pr_2()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1p5()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.git.unversioned_collapsed =
                                                            !this.git.unversioned_collapsed;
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
                                                    .child(self.render_git_checkbox(
                                                        SharedString::from(format!(
                                                            "code-git-untracked-chk-{repo_idx}"
                                                        )),
                                                        untracked_all_checked,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.toggle_git_group_checked(
                                                                keys.clone(),
                                                                !untracked_all_checked,
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_size(fs(11.5))
                                                            .font_weight(gpui::FontWeight::MEDIUM)
                                                            .text_color(c(ACCENT_AMBER))
                                                            .child(format!(
                                                                "未跟踪文件 ({})",
                                                                untracked.len()
                                                            )),
                                                    ),
                                            )
                                            .when(!collapsed, |list| {
                                                list.children(untracked.iter().enumerate().map(
                                                    |(ix, entry)| {
                                                        self.render_change_row(
                                                            repo_idx,
                                                            "u",
                                                            ix,
                                                            entry,
                                                            indent + 12.0,
                                                            cx,
                                                        )
                                                    },
                                                ))
                                            })
                                        })
                                })
                        }))
                    }),
            )
            // Feedback / in-flight banner
            .when_some(self.git.in_flight_op.clone(), |d, op| {
                d.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .bg(c(ACCENT_BLUE_BG))
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(11.0))
                        .text_color(c(ACCENT_BLUE))
                        .child(op),
                )
            })
            .when_some(self.git.feedback.clone(), |d, (msg, is_err)| {
                d.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .bg(if is_err {
                            c(ACCENT_RED_BG)
                        } else {
                            c(ACCENT_GREEN_BG)
                        })
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_start()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(fs(11.0))
                                .text_color(if is_err {
                                    c(ACCENT_RED)
                                } else {
                                    c(ACCENT_GREEN)
                                })
                                .child(msg),
                        )
                        .child(
                            div()
                                .id("code-git-feedback-close")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.git.feedback = None;
                                    cx.notify();
                                }))
                                .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                        ),
                )
            })
            // Bottom IDEA-style commit message area (Amend bar -> Textarea -> Commit buttons)
            .child(
                div()
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(c(BORDER_STRONG))
                    .bg(c(BG_CHROME))
                    .flex()
                    .flex_col()
                    // IDEA Commit mini-toolbar above message box: Amend + selected count + height toggle
                    .child(
                        div()
                            .h(px(30.0))
                            .px_2p5()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .id("code-git-amend-toggle")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.amend = !this.git.amend;
                                        cx.notify();
                                    }))
                                    .child(self.render_git_checkbox(
                                        SharedString::from("code-git-amend-box"),
                                        self.git.amend,
                                        cx.listener(|this, _, _, cx| {
                                            this.git.amend = !this.git.amend;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .text_size(fs(12.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("Amend"),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_size(fs(11.0))
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("已选 {checked_count} 个文件")),
                                    )
                                    .child(
                                        div()
                                            .id("code-git-msg-height-toggle")
                                            .w(px(20.0))
                                            .h(px(20.0))
                                            .rounded_sm()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .tooltip(tip("切换提交说明输入框高度"))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.git.commit_box_height =
                                                    if this.git.commit_box_height < 210.0 {
                                                        248.0
                                                    } else {
                                                        156.0
                                                    };
                                                cx.notify();
                                            }))
                                            .child(
                                                icon(IconName::ChevronsUpDown, 12.0)
                                                    .text_color(c(TEXT_MUTED)),
                                            ),
                                    ),
                            ),
                    )
                    // Full-width flush IDEA commit message Textarea (zero weird left margin)
                    .child(
                        div()
                            .h(px(self.git.commit_box_height))
                            .w_full()
                            .bg(c(BG_INPUT))
                            .px_2p5()
                            .py_2()
                            .overflow_hidden()
                            .text_size(fs(12.5))
                            .child(
                                Textarea::new(&self.git.commit_msg_input)
                                    .h(gpui::relative(1.0))
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    // IDEA bottom Commit / Commit and Push action bar
                    .child(
                        div()
                            .px_2p5()
                            .py_2()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .id("code-git-commit-btn")
                                    .flex_1()
                                    .h(px(30.0))
                                    .rounded_md()
                                    .bg(if can_commit {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(BG_ACTIVE)
                                    })
                                    .when(can_commit, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.opacity(0.9))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_commit(false, window, cx);
                                            }))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(fs(12.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(if can_commit {
                                        c(0xFFFFFF)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child("提交"),
                            )
                            .child(
                                div()
                                    .id("code-git-commit-push-btn")
                                    .flex_1()
                                    .h(px(30.0))
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .when(can_commit, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_commit(true, window, cx);
                                            }))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(fs(12.5))
                                    .text_color(if can_commit {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child("提交并推送..."),
                            ),
                    ),
            )
    }

    fn render_change_row(
        &self,
        repo_idx: usize,
        group: &'static str,
        ix: usize,
        entry: &GitChangeEntry,
        indent_px: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = (entry.repo_root.clone(), entry.rel_path.clone());
        let checked = self.git.checked_files.contains(&key);
        let kind = entry.primary_kind();
        let color = git_kind_color(kind);
        let is_selected_diff = self.git.active_diff.as_ref().is_some_and(|d| {
            d.repo_root == entry.repo_root
                && d.rel_path == entry.rel_path
                && matches!(d.source, DiffSource::WorkingTree { .. })
        });

        let chk_repo = entry.repo_root.clone();
        let chk_rel = entry.rel_path.clone();
        let diff_repo = entry.repo_root.clone();
        let diff_rel = entry.rel_path.clone();
        let open_path = self
            .git
            .repo_by_root(&entry.repo_root)
            .map(|r| r.host_file_path(&entry.rel_path))
            .unwrap_or_else(|| entry.repo_root.join(&entry.rel_path));
        let rollback_repo = entry.repo_root.clone();
        let rollback_entry = entry.clone();

        div()
            .id(SharedString::from(format!(
                "code-git-chg-{repo_idx}-{group}-{ix}"
            )))
            .group("git-chg-row")
            .h(px(26.0))
            .pl(px(indent_px))
            .pr_1p5()
            .cursor_pointer()
            .bg(if is_selected_diff {
                c(TREE_ROW_SELECTED_BG)
            } else {
                c(TREE_BG)
            })
            .hover(|s| {
                s.bg(if is_selected_diff {
                    c(TREE_ROW_SELECTED_BG)
                } else {
                    c(TREE_ROW_HOVER_BG)
                })
            })
            .flex()
            .items_center()
            .gap_1p5()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_working_diff(diff_repo.clone(), diff_rel.clone(), kind, cx);
            }))
            .child(self.render_git_checkbox(
                SharedString::from(format!("code-git-chk-{repo_idx}-{group}-{ix}")),
                checked,
                cx.listener(move |this, _, _, cx| {
                    this.toggle_git_file_checked(chk_repo.clone(), chk_rel.clone(), cx);
                }),
            ))
            .child(
                div()
                    .w(px(14.0))
                    .flex_shrink_0()
                    .text_size(fs(10.5))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(c(color))
                    .child(kind.short_code()),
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
                            .text_size(fs(12.0))
                            .text_color(c(color))
                            .child(entry.file_name().to_owned()),
                    )
                    .when_some(entry.parent_dir(), |d, parent| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child(parent.to_owned()),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .flex_shrink_0()
                    .invisible()
                    .group_hover("git-chg-row", |s| s.visible())
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "code-git-open-{repo_idx}-{group}-{ix}"
                            )))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded_sm()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("打开源文件"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.git.active_diff = None;
                                this.open_file(
                                    open_path.clone(),
                                    EditorPane::Primary,
                                    None,
                                    true,
                                    window,
                                    cx,
                                );
                            }))
                            .child(icon(IconName::FileCode, 11.5).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "code-git-rb-{repo_idx}-{group}-{ix}"
                            )))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded_sm()
                            .hover(|s| s.bg(c(ACCENT_RED_BG)))
                            .tooltip(tip("回滚该文件改动"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.git_rollback_entries(
                                    rollback_repo.clone(),
                                    vec![rollback_entry.clone()],
                                    window,
                                    cx,
                                );
                            }))
                            .child(icon(IconName::Undo2, 11.5).text_color(c(ACCENT_RED))),
                    ),
            )
    }

    fn render_stash_tab_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.git.in_flight_op.is_some();
        let active_snap = self.git.active_snapshot();
        let active_repo_root = active_snap.map(|s| s.repo.host_root.clone());
        let stashes = active_snap.map(|s| s.stashes.clone()).unwrap_or_default();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top "Create Stash" bar
            .child(
                div()
                    .flex_shrink_0()
                    .p_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_CHROME))
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when(self.git.repos.len() > 1, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .flex_wrap()
                                .children(self.git.repos.iter().enumerate().map(|(ix, repo)| {
                                    let is_active =
                                        active_repo_root.as_ref() == Some(&repo.host_root);
                                    let root = repo.host_root.clone();
                                    div()
                                        .id(SharedString::from(format!("code-stash-repo-{ix}")))
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .cursor_pointer()
                                        .bg(if is_active {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(BG_CARD)
                                        })
                                        .text_size(fs(10.5))
                                        .text_color(if is_active {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_active_git_repo(root.clone(), cx);
                                        }))
                                        .child(repo.name.clone())
                                })),
                        )
                    })
                    .child(
                        div()
                            .h(px(28.0))
                            .rounded_md()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .px_1p5()
                            .flex()
                            .items_center()
                            .child(
                                Input::new(&self.git.stash_msg_input)
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("code-git-stash-untracked-toggle")
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.stash_include_untracked =
                                            !this.git.stash_include_untracked;
                                        cx.notify();
                                    }))
                                    .child(self.render_git_checkbox(
                                        SharedString::from("code-git-stash-untracked-box"),
                                        self.git.stash_include_untracked,
                                        cx.listener(|this, _, _, cx| {
                                            this.git.stash_include_untracked =
                                                !this.git.stash_include_untracked;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        div()
                                            .text_size(fs(11.0))
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("含未跟踪文件"),
                                    ),
                            )
                            .child(
                                div()
                                    .id("code-git-stash-save-btn")
                                    .h(px(24.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .bg(if busy { c(BG_ACTIVE) } else { c(ACCENT_BLUE_BG) })
                                    .border_1()
                                    .border_color(c(ACCENT_BLUE))
                                    .when(!busy, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.opacity(0.9))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.git_stash_save(window, cx);
                                            }))
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(fs(11.5))
                                    .text_color(c(ACCENT_BLUE))
                                    .child(icon(IconName::Archive, 11.5).text_color(c(ACCENT_BLUE)))
                                    .child("暂存更改"),
                            ),
                    ),
            )
            // Scrollable stash entries list
            .child(
                div()
                    .id("code-git-stash-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .py_1()
                    .when(stashes.is_empty(), |d| {
                        d.child(
                            div()
                                .px_3()
                                .py_6()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_1p5()
                                .child(icon(IconName::Archive, 16.0).text_color(c(TEXT_MUTED)))
                                .child(
                                    div()
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("暂无 Stash 暂存记录"),
                                ),
                        )
                    })
                    .children(stashes.into_iter().enumerate().map(|(ix, stash)| {
                        let repo_root = active_repo_root.clone().unwrap_or_default();
                        let key = (repo_root.clone(), stash.reference.clone());
                        let expanded = self.git.expanded_stash.as_ref() == Some(&key);
                        let files = self.git.stash_files_cache.get(&key).cloned();

                        let exp_repo = repo_root.clone();
                        let exp_ref = stash.reference.clone();
                        let pop_repo = repo_root.clone();
                        let pop_ref = stash.reference.clone();
                        let apply_repo = repo_root.clone();
                        let apply_ref = stash.reference.clone();
                        let drop_repo = repo_root.clone();
                        let drop_ref = stash.reference.clone();

                        div()
                            .w_full()
                            .border_b_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id(SharedString::from(format!("code-git-stash-item-{ix}")))
                                    .px_2()
                                    .py_1p5()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.toggle_stash_expand(
                                            exp_repo.clone(),
                                            exp_ref.clone(),
                                            cx,
                                        );
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                icon(
                                                    if expanded {
                                                        IconName::ChevronDown
                                                    } else {
                                                        IconName::ChevronRight
                                                    },
                                                    11.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(fs(12.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(stash.message.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .pl(px(15.0))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_size(fs(10.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .truncate()
                                                    .child(match &stash.branch {
                                                        Some(b) => format!(
                                                            "{} · {} · {}",
                                                            stash.reference, b, stash.relative_time
                                                        ),
                                                        None => format!(
                                                            "{} · {}",
                                                            stash.reference, stash.relative_time
                                                        ),
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .flex_shrink_0()
                                                    .child(self.render_stash_action_pill(
                                                        SharedString::from(format!(
                                                            "code-stash-pop-{ix}"
                                                        )),
                                                        "Pop",
                                                        ACCENT_GREEN,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.git_stash_action(
                                                                pop_repo.clone(),
                                                                pop_ref.clone(),
                                                                "pop",
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(self.render_stash_action_pill(
                                                        SharedString::from(format!(
                                                            "code-stash-apply-{ix}"
                                                        )),
                                                        "应用",
                                                        ACCENT_BLUE,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.git_stash_action(
                                                                apply_repo.clone(),
                                                                apply_ref.clone(),
                                                                "apply",
                                                                cx,
                                                            );
                                                        }),
                                                    ))
                                                    .child(self.render_stash_action_pill(
                                                        SharedString::from(format!(
                                                            "code-stash-drop-{ix}"
                                                        )),
                                                        "删除",
                                                        ACCENT_RED,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.git_stash_action(
                                                                drop_repo.clone(),
                                                                drop_ref.clone(),
                                                                "drop",
                                                                cx,
                                                            );
                                                        }),
                                                    )),
                                            ),
                                    ),
                            )
                            .when(expanded, |d| {
                                d.child(
                                    div()
                                        .pl_5()
                                        .pr_2()
                                        .pb_1p5()
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .when(self.git.stash_files_loading && files.is_none(), |f| {
                                            f.child(
                                                div()
                                                    .text_size(fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("正在加载文件列表..."),
                                            )
                                        })
                                        .when_some(files, |f, file_list| {
                                            f.children(file_list.into_iter().enumerate().map(
                                                |(fix, file)| {
                                                    let d_repo = repo_root.clone();
                                                    let d_ref = stash.reference.clone();
                                                    let d_rel = file.rel_path.clone();
                                                    let color = git_kind_color(file.status);
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "code-stash-f-{ix}-{fix}"
                                                        )))
                                                        .h(px(22.0))
                                                        .px_1p5()
                                                        .rounded_sm()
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
                                                                .text_size(fs(10.0))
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
                                                                .truncate()
                                                                .text_size(fs(11.5))
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(file.rel_path.clone()),
                                                        )
                                                },
                                            ))
                                        }),
                                )
                            })
                    })),
            )
    }

    fn render_stash_action_pill(
        &self,
        id: SharedString,
        label: &'static str,
        color: u32,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .bg(c(BG_CARD))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .cursor_pointer()
            .hover(|s| s.bg(c(BG_HOVER)))
            .text_size(fs(10.0))
            .text_color(c(color))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(on_click)
            .child(label)
    }

    fn render_git_checkbox(
        &self,
        id: SharedString,
        checked: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .rounded(px(3.0))
            .bg(if checked { c(ACCENT_BLUE) } else { c(BG_INPUT) })
            .border_1()
            .border_color(if checked {
                c(ACCENT_BLUE)
            } else {
                c(BORDER_STRONG)
            })
            .cursor_pointer()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(on_click)
            .when(checked, |d| {
                d.child(icon(IconName::Check, 10.0).text_color(c(0xFFFFFF)))
            })
    }
}
