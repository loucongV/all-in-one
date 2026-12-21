//! IDEA-style left `Commit` tool window (`Commit` | `Stash` tabs).

use std::path::PathBuf;

use aio_code::{GitChangeEntry, GitRepoSnapshot};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, Textarea};
use gpui_component::popover::Popover;

use super::branches_modal::repo_swatch_color;
use super::{CommitPanelTab, DiffSource, git_kind_color};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG, TREE_ROW_HOVER_BG,
    TREE_ROW_SELECTED_BG, c, fs, icon, tip,
};
use crate::views::code::{CodePanelResizeTarget, CodeWorkbenchView, EditorPane};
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
                            .when(active_tab == CommitPanelTab::Stash, |d| {
                                let form_open = self.git.show_create_stash_form;
                                d.child(
                                    div()
                                        .id("code-git-toggle-create-stash")
                                        .w(px(24.0))
                                        .h(px(24.0))
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(if form_open {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(TREE_BG)
                                        })
                                        .hover(|s| {
                                            s.bg(if form_open {
                                                c(ACCENT_BLUE_BG)
                                            } else {
                                                c(TREE_ROW_HOVER_BG)
                                            })
                                        })
                                        .tooltip(tip("暂存当前更改 (新建 Stash)"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git.show_create_stash_form =
                                                !this.git.show_create_stash_form;
                                            cx.notify();
                                        }))
                                        .child(icon(IconName::Plus, 13.5).text_color(
                                            if form_open {
                                                c(ACCENT_BLUE)
                                            } else {
                                                c(TEXT_SECONDARY)
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .id("code-git-refresh-stash")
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
                                            icon(IconName::RefreshCw, 13.5).text_color(
                                                if self.git.loading {
                                                    c(ACCENT_BLUE)
                                                } else {
                                                    c(TEXT_SECONDARY)
                                                },
                                            ),
                                        ),
                                )
                            }),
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
                    CommitPanelTab::Stash => {
                        self.render_stash_tab_body(layout.width, cx).into_any_element()
                    }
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
        let group_by_repo = self.git.group_commit_by_repo && multi_repo;
        let show_unversioned = self.git.show_unversioned;
        let checked_count = self.git.checked_count();
        let busy = self.git.in_flight_op.is_some();
        let can_commit = !busy && (checked_count > 0 || self.git.amend);

        // IDEA Changelist-first grouping:
        // 1) `Changes` (tracked modifications across repos)
        // 2) `Unversioned Files` (untracked files across repos)
        let mut tracked_by_repo: Vec<(usize, &GitRepoSnapshot, Vec<&GitChangeEntry>)> = Vec::new();
        let mut untracked_by_repo: Vec<(usize, &GitRepoSnapshot, Vec<&GitChangeEntry>)> =
            Vec::new();
        let mut all_tracked_keys: Vec<(PathBuf, String)> = Vec::new();
        let mut all_untracked_keys: Vec<(PathBuf, String)> = Vec::new();

        for (repo_idx, snap) in self.git.snapshots.iter().enumerate() {
            let tracked: Vec<&GitChangeEntry> = snap
                .changes
                .iter()
                .filter(|c| !c.is_untracked_only())
                .collect();
            if !tracked.is_empty() {
                for entry in &tracked {
                    all_tracked_keys.push((entry.repo_root.clone(), entry.rel_path.clone()));
                }
                tracked_by_repo.push((repo_idx, snap, tracked));
            }
            let untracked: Vec<&GitChangeEntry> = snap
                .changes
                .iter()
                .filter(|c| c.is_untracked_only())
                .collect();
            if !untracked.is_empty() {
                for entry in &untracked {
                    all_untracked_keys.push((entry.repo_root.clone(), entry.rel_path.clone()));
                }
                untracked_by_repo.push((repo_idx, snap, untracked));
            }
        }

        let total_tracked = all_tracked_keys.len();
        let total_untracked = all_untracked_keys.len();
        let tracked_all_checked = !all_tracked_keys.is_empty()
            && all_tracked_keys
                .iter()
                .all(|k| self.git.checked_files.contains(k));
        let untracked_all_checked = !all_untracked_keys.is_empty()
            && all_untracked_keys
                .iter()
                .all(|k| self.git.checked_files.contains(k));

        // First candidate entry for the toolbar `Show Diff` action.
        let diff_target = self
            .git
            .snapshots
            .iter()
            .flat_map(|s| s.changes.iter())
            .find(|entry| {
                self.git
                    .checked_files
                    .contains(&(entry.repo_root.clone(), entry.rel_path.clone()))
            })
            .or_else(|| {
                self.git
                    .snapshots
                    .iter()
                    .flat_map(|s| s.changes.iter())
                    .next()
            })
            .map(|entry| {
                (
                    entry.repo_root.clone(),
                    entry.rel_path.clone(),
                    entry.primary_kind(),
                )
            });

        // Keys for `Collapse All` action.
        let collapse_repo_keys: Vec<String> = tracked_by_repo
            .iter()
            .map(|(_, s, _)| format!("changes:{}", s.repo.host_root.display()))
            .chain(
                untracked_by_repo
                    .iter()
                    .map(|(_, s, _)| format!("unversioned:{}", s.repo.host_root.display())),
            )
            .collect();

        let weak_view = cx.entity().downgrade();

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // IDEA Commit icon action toolbar:
            // [Refresh] [Rollback] [Show Diff] [Stash] [View Options (Eye)] | [Expand All] [Collapse All]
            .child(
                div()
                    .h(px(30.0))
                    .w_full()
                    .flex_shrink_0()
                    .px_2()
                    .bg(c(TREE_BG))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(self.render_commit_toolbar_btn(
                        "code-git-tb-refresh",
                        IconName::RefreshCw,
                        "刷新 Git 状态",
                        true,
                        self.git.loading,
                        cx.listener(|this, _, _, cx| {
                            this.refresh_git(cx);
                        }),
                    ))
                    .child(self.render_commit_toolbar_btn(
                        "code-git-tb-rollback",
                        IconName::Undo2,
                        "回滚已勾选的文件改动",
                        checked_count > 0,
                        false,
                        cx.listener(|this, _, window, cx| {
                            this.git_rollback_checked(window, cx);
                        }),
                    ))
                    .child({
                        let target = diff_target.clone();
                        self.render_commit_toolbar_btn(
                            "code-git-tb-diff",
                            IconName::FileDiff,
                            "查看变更对比 (Show Diff)",
                            target.is_some(),
                            self.git.active_diff.is_some(),
                            cx.listener(move |this, _, _, cx| {
                                if let Some((repo, rel, kind)) = target.clone() {
                                    this.open_working_diff(repo, rel, kind, cx);
                                }
                            }),
                        )
                    })
                    .child(self.render_commit_toolbar_btn(
                        "code-git-tb-stash",
                        IconName::Download,
                        "暂存更改 (新建 Stash)",
                        true,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.open_create_stash_in_tab(cx);
                        }),
                    ))
                    .child({
                        let view = weak_view.clone();
                        let grp = self.git.group_commit_by_repo;
                        let show_unv = self.git.show_unversioned;
                        Popover::new("code-commit-view-options")
                            .anchor(Anchor::TopLeft)
                            .appearance(false)
                            .trigger(
                                Button::new("code-git-tb-view-opts")
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .tooltip("视图选项 (分组 / 显示设置)")
                                    .child(icon(IconName::Eye, 13.5).text_color(c(TEXT_SECONDARY))),
                            )
                            .content(move |_, _window, cx| {
                                let pop = cx.entity();
                                let pop_grp = pop.clone();
                                let pop_unv = pop;
                                let v_grp = view.clone();
                                let v_unv = view.clone();
                                div()
                                    .w(px(220.0))
                                    .mt_1()
                                    .p_1()
                                    .rounded_lg()
                                    .bg(c(BG_PANEL))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .shadow(crate::views::modals::modal_shadow())
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .px_2()
                                            .py_1()
                                            .text_size(fs(10.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_MUTED))
                                            .child("视图选项 (View Options)"),
                                    )
                                    .child(
                                        div()
                                            .id("code-git-opt-group-repo")
                                            .h(px(28.0))
                                            .px_2()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(move |_, window, cx| {
                                                pop_grp.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = v_grp.update(cx, |this, cx| {
                                                    this.git.group_commit_by_repo =
                                                        !this.git.group_commit_by_repo;
                                                    cx.notify();
                                                });
                                            })
                                            .child(
                                                div()
                                                    .text_size(fs(12.0))
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("按仓库分组"),
                                            )
                                            .when(grp, |el| {
                                                el.child(
                                                    icon(IconName::Check, 12.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("code-git-opt-show-unversioned")
                                            .h(px(28.0))
                                            .px_2()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .on_click(move |_, window, cx| {
                                                pop_unv.update(cx, |st, cx| {
                                                    st.dismiss(window, cx);
                                                });
                                                let _ = v_unv.update(cx, |this, cx| {
                                                    this.git.show_unversioned =
                                                        !this.git.show_unversioned;
                                                    cx.notify();
                                                });
                                            })
                                            .child(
                                                div()
                                                    .text_size(fs(12.0))
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("显示未跟踪文件"),
                                            )
                                            .when(show_unv, |el| {
                                                el.child(
                                                    icon(IconName::Check, 12.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                            }),
                                    )
                            })
                    })
                    .child(div().w(px(1.0)).h(px(14.0)).mx_1().bg(c(BORDER_STRONG)))
                    .child(self.render_commit_toolbar_btn(
                        "code-git-tb-expand-all",
                        IconName::ChevronsUpDown,
                        "全部展开",
                        true,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.git.changes_collapsed = false;
                            this.git.unversioned_collapsed = false;
                            this.git.collapsed_change_repos.clear();
                            cx.notify();
                        }),
                    ))
                    .child(self.render_commit_toolbar_btn(
                        "code-git-tb-collapse-all",
                        IconName::ChevronsDownUp,
                        "全部折叠",
                        true,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            if group_by_repo && !collapse_repo_keys.is_empty() {
                                for key in &collapse_repo_keys {
                                    this.git.collapsed_change_repos.insert(key.clone());
                                }
                            } else {
                                this.git.changes_collapsed = true;
                                this.git.unversioned_collapsed = true;
                            }
                            cx.notify();
                        }),
                    )),
            )
            .child(
                // Scrollable IDEA changes tree: `Changes` -> [Repo swatch + branch] -> files,
                // then `Unversioned Files` -> [Repo swatch + branch] -> files.
                div()
                    .id("code-git-changes-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .py_1()
                    .child({
                        let tracked_keys = all_tracked_keys.clone();
                        let changes_collapsed = self.git.changes_collapsed;
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            // Top-level `Changes` changelist row (always shown, matching IDEA)
                            .child(
                                div()
                                    .id("code-git-changelist-changes")
                                    .mx_1()
                                    .h(px(26.0))
                                    .px_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if total_tracked == 0 && !changes_collapsed {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(TREE_BG)
                                    })
                                    .hover(|s| {
                                        s.bg(if total_tracked == 0 && !changes_collapsed {
                                            c(ACCENT_BLUE_BG)
                                        } else {
                                            c(TREE_ROW_HOVER_BG)
                                        })
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.changes_collapsed = !this.git.changes_collapsed;
                                        cx.notify();
                                    }))
                                    .when(total_tracked > 0, |row| {
                                        row.child(
                                            icon(
                                                if changes_collapsed {
                                                    IconName::ChevronRight
                                                } else {
                                                    IconName::ChevronDown
                                                },
                                                11.0,
                                            )
                                            .text_color(c(TEXT_MUTED)),
                                        )
                                        .child(self.render_git_checkbox(
                                            SharedString::from("code-git-changes-all-chk"),
                                            tracked_all_checked,
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_git_group_checked(
                                                    tracked_keys.clone(),
                                                    !tracked_all_checked,
                                                    cx,
                                                );
                                            }),
                                        ))
                                    })
                                    .child(
                                        div()
                                            .text_size(fs(12.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child("Changes"),
                                    )
                                    .when(total_tracked > 0, |row| {
                                        row.child(
                                            div()
                                                .text_size(fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format_file_count(total_tracked)),
                                        )
                                    }),
                            )
                            // Tracked file rows under `Changes`
                            .when(!changes_collapsed && total_tracked > 0, |sec| {
                                if group_by_repo {
                                    sec.children(tracked_by_repo.iter().map(
                                        |(repo_idx, snap, entries)| {
                                            self.render_changelist_repo_group(
                                                "changes",
                                                *repo_idx,
                                                snap,
                                                entries,
                                                true,
                                                cx,
                                            )
                                        },
                                    ))
                                } else {
                                    let mut rows = Vec::new();
                                    for (repo_idx, snap, entries) in &tracked_by_repo {
                                        let prefix =
                                            multi_repo.then_some(snap.repo.name.as_str());
                                        for (ix, entry) in entries.iter().enumerate() {
                                            rows.push(self.render_change_row(
                                                ChangeRowSpec {
                                                    repo_idx: *repo_idx,
                                                    group: "t",
                                                    ix,
                                                    entry,
                                                    repo_prefix: prefix,
                                                    indent_px: 22.0,
                                                },
                                                cx,
                                            ));
                                        }
                                    }
                                    sec.children(rows)
                                }
                            })
                    })
                    // Second top-level group: `Unversioned Files` (matching IDEA screenshot)
                    .when(show_unversioned && total_untracked > 0, |d| {
                        let untracked_keys = all_untracked_keys.clone();
                        let collapsed = self.git.unversioned_collapsed;
                        d.child(
                            div()
                                .w_full()
                                .mt_0p5()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .id("code-git-changelist-unversioned")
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
                                                11.0,
                                            )
                                            .text_color(c(TEXT_MUTED)),
                                        )
                                        .child(self.render_git_checkbox(
                                            SharedString::from("code-git-unversioned-all-chk"),
                                            untracked_all_checked,
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_git_group_checked(
                                                    untracked_keys.clone(),
                                                    !untracked_all_checked,
                                                    cx,
                                                );
                                            }),
                                        ))
                                        .child(
                                            div()
                                                .text_size(fs(12.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child("Unversioned Files"),
                                        )
                                        .child(
                                            div()
                                                .text_size(fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format_file_count(total_untracked)),
                                        ),
                                )
                                .when(!collapsed, |sec| {
                                    if group_by_repo {
                                        sec.children(untracked_by_repo.iter().map(
                                            |(repo_idx, snap, entries)| {
                                                self.render_changelist_repo_group(
                                                    "unversioned",
                                                    *repo_idx,
                                                    snap,
                                                    entries,
                                                    true,
                                                    cx,
                                                )
                                            },
                                        ))
                                    } else {
                                        let mut rows = Vec::new();
                                        for (repo_idx, snap, entries) in &untracked_by_repo {
                                            let prefix =
                                                multi_repo.then_some(snap.repo.name.as_str());
                                            for (ix, entry) in entries.iter().enumerate() {
                                                rows.push(self.render_change_row(
                                                    ChangeRowSpec {
                                                        repo_idx: *repo_idx,
                                                        group: "u",
                                                        ix,
                                                        entry,
                                                        repo_prefix: prefix,
                                                        indent_px: 22.0,
                                                    },
                                                    cx,
                                                ));
                                            }
                                        }
                                        sec.children(rows)
                                    }
                                }),
                        )
                    })
                    .when(
                        total_tracked == 0 && (!show_unversioned || total_untracked == 0),
                        |d| {
                            d.child(
                                div()
                                    .px_3()
                                    .py_5()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_1p5()
                                    .child(icon(IconName::Check, 15.0).text_color(c(ACCENT_GREEN)))
                                    .child(
                                        div()
                                            .text_size(fs(11.5))
                                            .text_color(c(TEXT_MUTED))
                                            .child(if self.git.loading {
                                                "正在扫描工作区变更..."
                                            } else {
                                                "工作区干净，暂无待提交变更"
                                            }),
                                    ),
                            )
                        },
                    ),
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

    fn render_commit_toolbar_btn(
        &self,
        id: &'static str,
        icon_name: IconName,
        tooltip_text: &'static str,
        enabled: bool,
        active: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let icon_color = if !enabled {
            c(TEXT_MUTED)
        } else if active {
            c(ACCENT_BLUE)
        } else {
            c(TEXT_SECONDARY)
        };
        div()
            .id(id)
            .w(px(24.0))
            .h(px(24.0))
            .rounded_md()
            .bg(if active { c(ACCENT_BLUE_BG) } else { c(TREE_BG) })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|s| {
                        s.bg(if active {
                            c(ACCENT_BLUE_BG)
                        } else {
                            c(TREE_ROW_HOVER_BG)
                        })
                    })
                    .on_click(on_click)
            })
            .tooltip(tip(tooltip_text))
            .flex()
            .items_center()
            .justify_center()
            .child(icon(icon_name, 13.5).text_color(icon_color))
    }

    fn render_changelist_repo_group(
        &self,
        section: &'static str,
        repo_idx: usize,
        snap: &GitRepoSnapshot,
        entries: &[&GitChangeEntry],
        show_repo_prefix: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let collapse_key = format!("{section}:{}", snap.repo.host_root.display());
        let collapsed = self.git.collapsed_change_repos.contains(&collapse_key);
        let group_keys: Vec<(PathBuf, String)> = entries
            .iter()
            .map(|e| (e.repo_root.clone(), e.rel_path.clone()))
            .collect();
        let all_checked = !group_keys.is_empty()
            && group_keys
                .iter()
                .all(|k| self.git.checked_files.contains(k));
        let swatch = repo_swatch_color(repo_idx);
        let branch_label = snap.branch.display_name();
        let repo_name = snap.repo.name.clone();
        let count_label = format_file_count(entries.len());

        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!(
                        "code-git-cl-repo-{section}-{repo_idx}"
                    )))
                    .h(px(26.0))
                    .pl(px(18.0))
                    .pr_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.git.collapsed_change_repos.remove(&collapse_key) {
                            this.git
                                .collapsed_change_repos
                                .insert(collapse_key.clone());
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
                    .child(self.render_git_checkbox(
                        SharedString::from(format!("code-git-cl-repo-chk-{section}-{repo_idx}")),
                        all_checked,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_git_group_checked(group_keys.clone(), !all_checked, cx);
                        }),
                    ))
                    // IDEA 10x10 rounded repository color swatch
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
                            .text_size(fs(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(repo_name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(fs(11.0))
                            .text_color(c(TEXT_MUTED))
                            .child(count_label),
                    )
                    // IDEA branch pill right beside file count (`master`, `change/...`)
                    .child(
                        div()
                            .max_w(px(130.0))
                            .px_1p5()
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .truncate()
                            .text_size(fs(10.5))
                            .text_color(c(TEXT_SECONDARY))
                            .child(branch_label),
                    ),
            )
            .when(!collapsed, |list| {
                list.children(entries.iter().enumerate().map(|(ix, entry)| {
                    self.render_change_row(
                        ChangeRowSpec {
                            repo_idx,
                            group: section,
                            ix,
                            entry,
                            repo_prefix: show_repo_prefix.then_some(repo_name.as_str()),
                            indent_px: 38.0,
                        },
                        cx,
                    )
                }))
            })
    }

    fn render_change_row(
        &self,
        spec: ChangeRowSpec<'_>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ChangeRowSpec {
            repo_idx,
            group,
            ix,
            entry,
            repo_prefix,
            indent_px,
        } = spec;
        let key = (entry.repo_root.clone(), entry.rel_path.clone());
        let checked = self.git.checked_files.contains(&key);
        let kind = entry.primary_kind();
        let color = git_kind_color(kind);
        let is_selected_diff = self.git.active_diff.as_ref().is_some_and(|d| {
            d.repo_root == entry.repo_root
                && d.rel_path == entry.rel_path
                && matches!(d.source, DiffSource::WorkingTree { .. })
        });
        let display_parent = match (repo_prefix, entry.parent_dir()) {
            (Some(repo), Some(parent)) if !parent.is_empty() => Some(format!("{repo}/{parent}")),
            (Some(repo), _) => Some(repo.to_owned()),
            (None, Some(parent)) if !parent.is_empty() => Some(parent.to_owned()),
            (None, _) => None,
        };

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
                    .when_some(display_parent, |d, parent| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child(parent),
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

    fn render_stash_tab_body(
        &self,
        sidebar_width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let busy = self.git.in_flight_op.is_some();
        let active_snap = self.git.active_snapshot();
        let active_repo_root = active_snap.map(|s| s.repo.host_root.clone());
        let stash_repo_w = (sidebar_width - 16.0).max(180.0);

        // Aggregate all repositories that currently hold stashes (matching IDEA multi-repo Stash view).
        let repos_with_stashes: Vec<(usize, &GitRepoSnapshot)> = self
            .git
            .snapshots
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.stashes.is_empty())
            .collect();

        // Active selected stash `(repo_root, stash_ref)` and its repo metadata.
        let selected_key = self
            .git
            .expanded_stash
            .clone()
            .filter(|(root, r)| {
                self.git.snapshots.iter().any(|s| {
                    &s.repo.host_root == root && s.stashes.iter().any(|st| &st.reference == r)
                })
            })
            .or_else(|| {
                repos_with_stashes.first().and_then(|(_, s)| {
                    s.stashes
                        .first()
                        .map(|st| (s.repo.host_root.clone(), st.reference.clone()))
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
            // Collapsible inline "Create Stash" bar (opened via `+` in header or Commit toolbar)
            .when(self.git.show_create_stash_form, |panel| {
                panel.child(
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
                            let active_repo_name = active_snap
                                .map(|s| s.repo.name.clone())
                                .unwrap_or_else(|| "选择仓库".to_owned());
                            let active_idx = active_repo_root
                                .as_ref()
                                .and_then(|root| {
                                    self.git
                                        .repos
                                        .iter()
                                        .position(|r| &r.host_root == root)
                                })
                                .unwrap_or(0);
                            let repo_items: Vec<(usize, String, PathBuf, bool)> = self
                                .git
                                .repos
                                .iter()
                                .enumerate()
                                .map(|(ix, repo)| {
                                    let is_active =
                                        active_repo_root.as_ref() == Some(&repo.host_root);
                                    (ix, repo.name.clone(), repo.host_root.clone(), is_active)
                                })
                                .collect();
                            let weak_view = cx.entity().downgrade();
                            d.child(
                                Popover::new("code-stash-repo-popover")
                                    .anchor(Anchor::TopLeft)
                                    .appearance(false)
                                    .trigger(
                                        Button::new("code-stash-repo-trigger")
                                            .ghost()
                                            .xsmall()
                                            .compact()
                                            .w_full()
                                            .h(px(26.0))
                                            .px_2()
                                            .rounded_md()
                                            .bg(c(BG_INPUT))
                                            .border_1()
                                            .border_color(c(BORDER_STRONG))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1p5()
                                                            .min_w_0()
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
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_size(fs(11.5))
                                                                    .text_color(c(TEXT_PRIMARY))
                                                                    .child(active_repo_name),
                                                            ),
                                                    )
                                                    .child(
                                                        icon(IconName::ChevronDown, 11.0)
                                                            .text_color(c(TEXT_MUTED)),
                                                    ),
                                            ),
                                    )
                                    .content(move |_, _window, cx| {
                                        let pop = cx.entity();
                                        let items = repo_items.clone();
                                        let view = weak_view.clone();
                                        div()
                                            .w(px(stash_repo_w))
                                            .mt_1()
                                            .p_1()
                                            .rounded_lg()
                                            .bg(c(BG_PANEL))
                                            .border_1()
                                            .border_color(c(BORDER_STRONG))
                                            .shadow(crate::views::modals::modal_shadow())
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .children(items.into_iter().map(
                                                move |(ix, name, root, is_active)| {
                                                    let pop_item = pop.clone();
                                                    let v = view.clone();
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "code-stash-repo-opt-{ix}"
                                                        )))
                                                        .h(px(26.0))
                                                        .px_2()
                                                        .rounded_md()
                                                        .cursor_pointer()
                                                        .bg(if is_active {
                                                            c(ACCENT_BLUE_BG)
                                                        } else {
                                                            c(BG_PANEL)
                                                        })
                                                        .hover(|s| {
                                                            s.bg(if is_active {
                                                                c(ACCENT_BLUE_BG)
                                                            } else {
                                                                c(TREE_ROW_HOVER_BG)
                                                            })
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .on_click(move |_, window, cx| {
                                                            pop_item.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v.update(cx, |this, cx| {
                                                                this.select_active_git_repo(
                                                                    root.clone(),
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(
                                                            div()
                                                                .w(px(8.0))
                                                                .h(px(8.0))
                                                                .rounded(px(2.0))
                                                                .flex_shrink_0()
                                                                .bg(c(repo_swatch_color(ix))),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(fs(11.5))
                                                                .text_color(if is_active {
                                                                    c(ACCENT_BLUE)
                                                                } else {
                                                                    c(TEXT_PRIMARY)
                                                                })
                                                                .child(name),
                                                        )
                                                },
                                            ))
                                    }),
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
                                        .bg(if busy {
                                            c(BG_ACTIVE)
                                        } else {
                                            c(ACCENT_BLUE_BG)
                                        })
                                        .border_1()
                                        .border_color(c(ACCENT_BLUE))
                                        .when(!busy, |d| {
                                            d.cursor_pointer()
                                                .hover(|s| s.opacity(0.9))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.git.show_create_stash_form = false;
                                                    this.git_stash_save(window, cx);
                                                }))
                                        })
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(fs(11.5))
                                        .text_color(c(ACCENT_BLUE))
                                        .child(
                                            icon(IconName::Archive, 11.5)
                                                .text_color(c(ACCENT_BLUE)),
                                        )
                                        .child("保存暂存"),
                                ),
                        ),
                )
            })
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
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child("暂无 Stash 暂存记录"),
                                )
                                .child(
                                    div()
                                        .id("code-git-stash-empty-create")
                                        .h(px(26.0))
                                        .px_3()
                                        .rounded_md()
                                        .bg(c(BG_CARD))
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c(BG_HOVER)))
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(fs(11.5))
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git.show_create_stash_form = true;
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(IconName::Plus, 11.5).text_color(c(ACCENT_BLUE)),
                                        )
                                        .child("暂存当前更改"),
                                ),
                        )
                    })
                    .children(repos_with_stashes.iter().map(|(repo_idx, snap)| {
                        let repo_root = snap.repo.host_root.clone();
                        let toggle_root = repo_root.clone();
                        let collapsed = self.git.collapsed_stash_repos.contains(&repo_root);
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
                                        if !this.git.collapsed_stash_repos.remove(&toggle_root) {
                                            this.git
                                                .collapsed_stash_repos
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
                                            .text_size(fs(12.0))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(snap.repo.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(fs(11.0))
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
                                                .text_size(fs(12.0))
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
                                                        .text_size(fs(10.5))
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
                                                                    .text_size(fs(10.5))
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
            // Draggable horizontal splitter between Stash list and bottom Stash Files preview
            .child(self.render_panel_resize_handle(
                "code-resize-git-stash-files",
                CodePanelResizeTarget::GitStashFilesPane,
                self.git.stash_files_height,
                false,
                cx,
            ))
            // Bottom Pane: Selected Stash Changed Files (matching IDEA bottom Stash tree)
            .child(
                div()
                    .h(px(self.git.stash_files_height))
                    .w_full()
                    .flex_shrink_0()
                    .bg(c(TREE_BG))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Mini toolbar: [Show Diff] | [Expand All] [Collapse All]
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
                                                if let Some((repo, sref, rel)) = target.clone() {
                                                    this.open_stash_diff(repo, sref, rel, cx);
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
                                        "code-stash-tb-expand",
                                        IconName::ChevronsUpDown,
                                        "展开文件列表",
                                        true,
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.git.stash_files_collapsed = false;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(self.render_commit_toolbar_btn(
                                        "code-stash-tb-collapse",
                                        IconName::ChevronsDownUp,
                                        "收起文件列表",
                                        true,
                                        false,
                                        cx.listener(|this, _, _, cx| {
                                            this.git.stash_files_collapsed = true;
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
                            .when(selected_key.is_none(), |d| {
                                d.child(
                                    div()
                                        .px_3()
                                        .py_4()
                                        .text_size(fs(11.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child("选择上方 Stash 记录查看变更文件"),
                                )
                            })
                            .when(
                                selected_key.is_some()
                                    && self.git.stash_files_loading
                                    && selected_files.is_none(),
                                |d| {
                                    d.child(
                                        div()
                                            .px_3()
                                            .py_3()
                                            .text_size(fs(11.5))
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
                                    let files_collapsed = self.git.stash_files_collapsed;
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
                                                    .text_size(fs(12.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(repo_name),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_size(fs(11.0))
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
                                                let color = git_kind_color(file.status);
                                                let fname = file.file_name().to_owned();
                                                let pdir = file.parent_dir().map(str::to_owned);
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-stash-file-row-{fix}"
                                                    )))
                                                    .h(px(24.0))
                                                    .pl(px(26.0))
                                                    .pr_2()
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
                                                            .text_size(fs(10.5))
                                                            .font_weight(gpui::FontWeight::BOLD)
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
                                                                    .text_size(fs(12.0))
                                                                    .text_color(c(color))
                                                                    .child(fname),
                                                            )
                                                            .when_some(pdir, |el, parent| {
                                                                el.child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .text_size(fs(10.5))
                                                                        .text_color(c(TEXT_MUTED))
                                                                        .child(parent),
                                                                )
                                                            }),
                                                    )
                                            },
                                        ))
                                    })
                                },
                            ),
                    ),
            )
            // Feedback / in-flight banner for Stash operations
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
                        .text_size(fs(11.0))
                        .text_color(if is_err {
                            c(ACCENT_RED)
                        } else {
                            c(ACCENT_GREEN)
                        })
                        .child(msg),
                )
            })
            // IDEA Bottom Stash Action Bar: [Apply] [Pop]  ...  [Drop]
            .child(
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
                                div()
                                    .id("code-stash-footer-apply")
                                    .h(px(26.0))
                                    .px_3()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .when(can_act, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some((repo, sref)) = sel.clone() {
                                                    this.git_stash_action(repo, sref, "apply", cx);
                                                }
                                            }))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(fs(12.0))
                                    .text_color(if can_act {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child("Apply")
                            })
                            .child({
                                let sel = selected_key.clone();
                                div()
                                    .id("code-stash-footer-pop")
                                    .h(px(26.0))
                                    .px_3()
                                    .rounded_md()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_STRONG))
                                    .when(can_act, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.bg(c(BG_HOVER)))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some((repo, sref)) = sel.clone() {
                                                    this.git_stash_action(repo, sref, "pop", cx);
                                                }
                                            }))
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(fs(12.0))
                                    .text_color(if can_act {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_MUTED)
                                    })
                                    .child("Pop")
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
                                            this.git_stash_action(repo, sref, "drop", cx);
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

struct ChangeRowSpec<'a> {
    repo_idx: usize,
    group: &'static str,
    ix: usize,
    entry: &'a GitChangeEntry,
    repo_prefix: Option<&'a str>,
    indent_px: f32,
}

fn format_file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}
