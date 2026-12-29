//! IDEA-style left `Commit` tool window (`Commit` | `Stash` tabs).

use std::path::PathBuf;

use aio_code::{GitChangeEntry, GitFileKind, GitRepoSnapshot};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AppContext as _, Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Disableable as _, Sizable as _};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Textarea;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::popover::Popover;

use super::branches_modal::repo_swatch_color;
use super::{CommitPanelTab, DiffSource, git_kind_color};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BORDER_STRONG, BORDER_SUBTLE, IconName,
    TEXT_MUTED, TEXT_ON_PRIMARY, TEXT_PRIMARY, TEXT_SECONDARY, TREE_BG, TREE_ROW_HOVER_BG,
    TREE_ROW_SELECTED_BG, c, compact_button, icon, primary_button, tip,
};
use crate::views::code::editor_chrome::{
    DraggedCodePath, external_drag_payload_for_path, normalize_host_fs_path,
    reveal_in_file_manager_label, reveal_path_in_file_manager,
};
use crate::views::code::{CodePanelResizeTarget, CodeWorkbenchView, EditorPane};
use crate::views::workspace_sidebar::SidebarLayout;

impl CodeWorkbenchView {
    pub(crate) fn render_commit_tool_window(
        &self,
        layout: SidebarLayout,
        agent_split_open: bool,
        agent_running: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active_tab = self.git.commit_tab;
        let change_count = self.git.total_changes();
        let stash_count = self.git.total_stashes();
        let checked_count = self.git.checked_count();
        let multi_repo = self.git.snapshots.len() > 1;
        let group_by_repo = self.git.group_commit_by_repo && multi_repo;
        let show_unv = self.git.show_unversioned;
        let collapse_repo_keys: Vec<String> = self
            .git
            .snapshots
            .iter()
            .flat_map(|s| {
                let root = s.repo.host_root.display();
                [format!("changes:{root}"), format!("unversioned:{root}")]
            })
            .collect();
        let weak_view = cx.entity().downgrade();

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
                    .child(self.render_left_side_tool_tabs(cx)),
            )
            .child(
                // Commit / Stash sub-tabs + concise actions on a single row (eliminating the extra toolbar row)
                div()
                    .h(px(34.0))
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
                            .gap_0p5()
                            .flex_shrink_0()
                            .when(active_tab == CommitPanelTab::Commit, |d| {
                                let view = weak_view.clone();
                                let grp = self.git.group_commit_by_repo;
                                let collapse_keys = collapse_repo_keys.clone();
                                d.child(self.render_commit_toolbar_btn(
                                    "code-git-tb-rollback",
                                    IconName::Undo2,
                                    "回滚已勾选的文件改动",
                                    checked_count > 0,
                                    false,
                                    cx.listener(|this, _, window, cx| {
                                        this.git_rollback_checked(window, cx);
                                    }),
                                ))
                                .child(
                                    Popover::new("code-commit-view-options")
                                        .anchor(Anchor::TopRight)
                                        .appearance(false)
                                        .trigger(
                                            Button::new("code-git-tb-view-opts")
                                                .ghost()
                                                .xsmall()
                                                .compact()
                                                .w(px(24.0))
                                                .h(px(24.0))
                                                .tooltip("更多操作与视图选项")
                                                .child(
                                                    icon(IconName::Ellipsis, 14.0)
                                                        .text_color(c(TEXT_SECONDARY)),
                                                ),
                                        )
                                        .content(move |_, _window, cx| {
                                            let pop = cx.entity();
                                            let pop_refresh = pop.clone();
                                            let pop_stash = pop.clone();
                                            let pop_grp = pop.clone();
                                            let pop_unv = pop.clone();
                                            let pop_exp = pop.clone();
                                            let pop_col = pop;
                                            let v_refresh = view.clone();
                                            let v_stash = view.clone();
                                            let v_grp = view.clone();
                                            let v_unv = view.clone();
                                            let v_exp = view.clone();
                                            let v_col = view.clone();
                                            let keys = collapse_keys.clone();

                                            crate::ui::menu_panel()
                                                .min_w(px(210.0))
                                                .mt_1()
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-refresh",
                                                        false,
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        pop_refresh.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = v_refresh.update(cx, |this, cx| {
                                                            this.refresh_git(cx);
                                                        });
                                                    })
                                                    .child(crate::ui::menu_label(
                                                        IconName::RefreshCw,
                                                        TEXT_SECONDARY,
                                                        "刷新 Git 状态",
                                                    )),
                                                )
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-stash",
                                                        false,
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        pop_stash.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = v_stash.update(cx, |this, cx| {
                                                            this.open_create_stash_modal(
                                                                window, cx,
                                                            );
                                                        });
                                                    })
                                                    .child(crate::ui::menu_label(
                                                        IconName::Archive,
                                                        TEXT_SECONDARY,
                                                        "暂存当前更改",
                                                    )),
                                                )
                                                .child(crate::ui::menu_divider())
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-group-repo",
                                                        false,
                                                    )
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
                                                    .child(crate::ui::menu_label(
                                                        IconName::FolderGit2,
                                                        TEXT_SECONDARY,
                                                        "按仓库分组",
                                                    ))
                                                    .when(grp, |el| {
                                                        el.child(
                                                            icon(IconName::Check, 14.0)
                                                                .text_color(c(ACCENT_BLUE)),
                                                        )
                                                    }),
                                                )
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-show-unversioned",
                                                        false,
                                                    )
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
                                                    .child(crate::ui::menu_label(
                                                        IconName::Eye,
                                                        TEXT_SECONDARY,
                                                        "显示未跟踪文件",
                                                    ))
                                                    .when(show_unv, |el| {
                                                        el.child(
                                                            icon(IconName::Check, 14.0)
                                                                .text_color(c(ACCENT_BLUE)),
                                                        )
                                                    }),
                                                )
                                                .child(crate::ui::menu_divider())
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-expand-all",
                                                        false,
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        pop_exp.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = v_exp.update(cx, |this, cx| {
                                                            this.git.changes_collapsed = false;
                                                            this.git.unversioned_collapsed = false;
                                                            this.git.collapsed_change_repos.clear();
                                                            cx.notify();
                                                        });
                                                    })
                                                    .child(crate::ui::menu_label(
                                                        IconName::ChevronsUpDown,
                                                        TEXT_SECONDARY,
                                                        "全部展开",
                                                    )),
                                                )
                                                .child(
                                                    crate::ui::menu_item_row(
                                                        "code-git-opt-collapse-all",
                                                        false,
                                                    )
                                                    .on_click(move |_, window, cx| {
                                                        pop_col.update(cx, |st, cx| {
                                                            st.dismiss(window, cx);
                                                        });
                                                        let _ = v_col.update(cx, |this, cx| {
                                                            if group_by_repo && !keys.is_empty() {
                                                                for key in &keys {
                                                                    this.git
                                                                        .collapsed_change_repos
                                                                        .insert(key.clone());
                                                                }
                                                            } else {
                                                                this.git.changes_collapsed = true;
                                                                this.git.unversioned_collapsed =
                                                                    true;
                                                            }
                                                            cx.notify();
                                                        });
                                                    })
                                                    .child(crate::ui::menu_label(
                                                        IconName::ChevronsDownUp,
                                                        TEXT_SECONDARY,
                                                        "全部折叠",
                                                    )),
                                                )
                                        }),
                                )
                            })
                            .when(active_tab == CommitPanelTab::Stash, |d| {
                                let modal_open =
                                    matches!(self.overlay, Some(crate::views::code::CodeOverlay::CreateStash));
                                d.child(
                                    crate::ui::icon_action_trigger(
                                        "code-git-toggle-create-stash",
                                        modal_open,
                                    )
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .tooltip(tip("暂存当前更改 (新建 Stash)"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_create_stash_modal(window, cx);
                                    }))
                                    .child(icon(IconName::Plus, 13.5).text_color(
                                        if modal_open {
                                            c(ACCENT_BLUE)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        },
                                    )),
                                )
                            }),
                    ),
            )
            .child(if self.active_workspace().is_none() {
                self.render_git_empty_state("打开工作区后可查看 Git 变更", cx)
                    .into_any_element()
            } else if self.git.repos.is_empty() && !self.git.loading {
                self.render_git_empty_state("当前工作空间未检测到 Git 仓库", cx)
                    .into_any_element()
            } else {
                match active_tab {
                    CommitPanelTab::Commit => self.render_commit_tab_body(cx).into_any_element(),
                    CommitPanelTab::Stash => {
                        self.render_stash_tab_body(cx).into_any_element()
                    }
                }
            })
            .child(self.render_sidebar_tool_footer(agent_split_open, agent_running, cx))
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
            .h(px(24.0))
            .px_2p5()
            .rounded(px(crate::theme::RADIUS_SM))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(c(BG_ACTIVE))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(crate::ui::control_inset_shadow())
            })
            .when(!active, |d| {
                d.border_1()
                    .border_color(c(TREE_BG))
                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)).text_color(c(TEXT_PRIMARY)))
            })
            .flex()
            .items_center()
            .gap_1p5()
            .text_size(crate::theme::text_caption())
            .font_weight(if active {
                gpui::FontWeight::MEDIUM
            } else {
                gpui::FontWeight::NORMAL
            })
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
                        .font_family("JetBrains Mono")
                        .text_size(crate::theme::text_micro())
                        .text_color(if active { c(TEXT_PRIMARY) } else { c(TEXT_MUTED) })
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
                    .text_size(crate::theme::text_caption())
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

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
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
                        let (mut add_n, mut mod_n, mut del_n) = (0usize, 0usize, 0usize);
                        for (_, _, entries) in &tracked_by_repo {
                            for e in entries {
                                match e.unstaged.or(e.staged) {
                                    Some(aio_code::GitFileKind::Added | aio_code::GitFileKind::Untracked) => {
                                        add_n += 1
                                    }
                                    Some(aio_code::GitFileKind::Deleted) => del_n += 1,
                                    _ => mod_n += 1,
                                }
                            }
                        }
                        let diff_blocks = {
                            let total = add_n + mod_n + del_n;
                            let mut blocks: Vec<u32> = Vec::with_capacity(5);
                            if total > 0 {
                                let g = ((add_n as f32 / total as f32) * 5.0).round() as usize;
                                let r = ((del_n as f32 / total as f32) * 5.0).round() as usize;
                                let g = g.min(5);
                                let r = r.min(5 - g);
                                let y = 5usize.saturating_sub(g + r);
                                blocks.extend(std::iter::repeat_n(crate::theme::ACCENT_GREEN, g));
                                blocks.extend(std::iter::repeat_n(crate::theme::ACCENT_AMBER, y));
                                blocks.extend(std::iter::repeat_n(crate::theme::ACCENT_RED, r));
                            }
                            blocks
                        };
                        div()
                            .mx_2()
                            .my_1()
                            .rounded(px(crate::theme::RADIUS_LG))
                            .bg(c(crate::theme::BG_PANEL))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(crate::ui::surface_shadow())
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            // DiffSummaryBar header row with 5-block proportion strip
                            .child(
                                div()
                                    .id("code-git-changelist-changes")
                                    .h(px(30.0))
                                    .px_2p5()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(TREE_ROW_HOVER_BG)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1p5()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.changes_collapsed = !this.git.changes_collapsed;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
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
                                                    .text_size(crate::theme::text_caption())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child("已修改"),
                                            )
                                            .when(total_tracked > 0, |row| {
                                                row.child(
                                                    div()
                                                        .font_family("JetBrains Mono")
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format_file_count(total_tracked)),
                                                )
                                            }),
                                    )
                                    .when(!diff_blocks.is_empty(), |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .flex()
                                                .items_center()
                                                .gap(px(2.0))
                                                .children(diff_blocks.into_iter().map(|col| {
                                                    div()
                                                        .size(px(6.0))
                                                        .rounded(px(2.0))
                                                        .bg(c(col))
                                                })),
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
                                                .text_size(crate::theme::text_caption())
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child("Unversioned Files"),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::theme::text_caption())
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
                                            .text_size(crate::theme::text_caption())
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
            // Shared in-flight / feedback status banners
            .children(self.render_git_status_banners(cx))
            // Draggable horizontal splitter above the Commit message box
            .child(self.render_panel_resize_handle(
                "code-resize-git-commit-msg",
                CodePanelResizeTarget::GitCommitMessageBox,
                self.git.commit_box_height,
                false,
                cx,
            ))
            // Bottom IDEA-style commit message area (Amend bar -> Textarea -> Commit buttons)
            .child(
                div()
                    .flex_shrink_0()
                    .bg(c(BG_CHROME))
                    .flex()
                    .flex_col()
                    // IDEA Commit mini-toolbar above message box: Amend + selected count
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
                                            .text_size(crate::theme::text_caption())
                                            .text_color(c(TEXT_SECONDARY))
                                            .child("Amend"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("已选 {checked_count} 个文件")),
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
                            .text_size(crate::theme::text_ui())
                            .child(
                                Textarea::new(&self.git.commit_msg_input)
                                    .h(gpui::relative(1.0))
                                    .w_full()
                                    .appearance(false)
                                    .bordered(false),
                            ),
                    )
                    // Bottom Commit / Commit and Push action bar (unified system button primitives)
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
                                primary_button("code-git-commit-btn")
                                    .flex_1()
                                    .disabled(!can_commit)
                                    .label("提交")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.git_commit(false, window, cx);
                                    })),
                            )
                            .child(
                                compact_button("code-git-commit-push-btn")
                                    .h(px(30.0))
                                    .flex_1()
                                    .text_size(crate::theme::text_ui())
                                    .disabled(!can_commit)
                                    .label("提交并推送...")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.git_commit(true, window, cx);
                                    })),
                            ),
                    ),
            )
    }

    pub(super) fn render_commit_toolbar_btn(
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
        crate::ui::icon_action_trigger(id, active)
            .w(px(24.0))
            .h(px(24.0))
            .when(active, |d| d.bg(c(ACCENT_BLUE_BG)))
            .when(!enabled, |d| d.cursor_default().opacity(0.5))
            .when(enabled, |d| d.on_click(on_click))
            .tooltip(tip(tooltip_text))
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
                            .text_size(crate::theme::text_caption())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(repo_name.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(crate::theme::text_caption())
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
                            .text_size(crate::theme::text_micro())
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
        let drag_path = open_path.clone();
        let drag_label = entry.file_name().to_owned();
        let reveal_path = open_path.clone();
        let copy_file_path = open_path.clone();
        let menu_view = cx.entity().downgrade();
        let can_drag_or_reveal =
            kind != GitFileKind::Deleted && normalize_host_fs_path(&open_path).is_some();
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
            .when(can_drag_or_reveal, |d| {
                d.on_drag(
                    DraggedCodePath::new(drag_path, false, drag_label),
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
                .external_drag_payload(|drag: &DraggedCodePath, _, _| {
                    external_drag_payload_for_path(&drag.path, drag.is_dir)
                })
            })
            .context_menu(move |menu, _, _| {
                let p_copy = copy_file_path.clone();
                let p_reveal = reveal_path.clone();
                let v_copy = menu_view.clone();
                menu.item(
                    PopupMenuItem::new("复制文件")
                        .icon(IconName::ClipboardCopy)
                        .disabled(!can_drag_or_reveal)
                        .on_click(move |_, _, cx| {
                            let _ = v_copy.update(cx, |this, cx| {
                                this.copy_file_to_os_clipboard(p_copy.clone(), false, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(reveal_in_file_manager_label())
                        .icon(IconName::FolderOpen)
                        .disabled(!can_drag_or_reveal)
                        .on_click(move |_, _, cx| {
                            reveal_path_in_file_manager(&p_reveal, cx);
                        }),
                )
            })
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
                    .text_size(crate::theme::text_micro())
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
                            .text_size(crate::theme::text_caption())
                            .text_color(c(color))
                            .child(entry.file_name().to_owned()),
                    )
                    .when_some(display_parent, |d, parent| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::text_micro())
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

    pub(super) fn render_git_status_banners(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut banners: Vec<gpui::AnyElement> = Vec::new();
        if let Some(op) = self.git.in_flight_op.clone() {
            banners.push(
                div()
                    .px_2p5()
                    .py_1()
                    .bg(c(ACCENT_BLUE_BG))
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .text_size(crate::theme::text_caption())
                    .text_color(c(ACCENT_BLUE))
                    .child(op)
                    .into_any_element(),
            );
        }
        if let Some((msg, is_err)) = self.git.feedback.clone() {
            banners.push(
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
                            .text_size(crate::theme::text_caption())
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
                    )
                    .into_any_element(),
            );
        }
        banners
    }

    pub(super) fn render_git_checkbox(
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
                d.child(icon(IconName::Check, 10.0).text_color(c(TEXT_ON_PRIMARY)))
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

pub(super) fn format_file_count(count: usize) -> String {
    if count == 1 {
        "1 file".to_owned()
    } else {
        format!("{count} files")
    }
}
