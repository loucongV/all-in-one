//! IDEA-style collapsible bottom `Git` Log tool window.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::Input;

use super::{DiffSource, git_kind_color, ref_badge_color};
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL,
    BORDER_STRONG, BORDER_SUBTLE, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    TREE_ROW_HOVER_BG, TREE_ROW_SELECTED_BG, c, fs, icon, tip,
};
use crate::views::code::CodeWorkbenchView;

impl CodeWorkbenchView {
    pub(crate) fn render_git_log_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_repo = self.git.active_repo().cloned();
        let selected_commit = self
            .git
            .selected_commit_hash
            .as_deref()
            .and_then(|h| self.git.log_commits.iter().find(|c| c.hash == h))
            .cloned();

        div()
            .h(px(self.git.log_height))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_t_1()
            .border_color(c(BORDER_STRONG))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top bar: `Git` | `日志` | repo chips | search | All branches | height toggle | refresh | close
            .child(
                div()
                    .h(px(32.0))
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
                                            .text_size(fs(12.0))
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child("Git 日志"),
                                    ),
                            )
                            .when(self.git.repos.len() > 1, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .flex_shrink_0()
                                        .children(self.git.repos.iter().enumerate().map(
                                            |(ix, repo)| {
                                                let is_active = active_repo
                                                    .as_ref()
                                                    .is_some_and(|r| r.host_root == repo.host_root);
                                                let root = repo.host_root.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "code-log-repo-{ix}"
                                                    )))
                                                    .h(px(21.0))
                                                    .px_1p5()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .bg(if is_active {
                                                        c(ACCENT_BLUE_BG)
                                                    } else {
                                                        c(BG_CARD)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .text_size(fs(10.5))
                                                    .text_color(if is_active {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.select_active_git_repo(
                                                            root.clone(),
                                                            cx,
                                                        );
                                                    }))
                                                    .child(repo.name.clone())
                                            },
                                        )),
                                )
                            })
                            .child(
                                div()
                                    .w(px(220.0))
                                    .h(px(23.0))
                                    .rounded_md()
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
                                    .id("code-git-log-all-branches")
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(if self.git.log_all_branches {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_CARD)
                                    })
                                    .border_1()
                                    .border_color(if self.git.log_all_branches {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .flex()
                                    .items_center()
                                    .text_size(fs(11.0))
                                    .text_color(if self.git.log_all_branches {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.git.log_all_branches = !this.git.log_all_branches;
                                        this.refresh_git_log(cx);
                                    }))
                                    .child("全部分支"),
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
                                        this.git.log_height = if this.git.log_height < 320.0 {
                                            380.0
                                        } else {
                                            248.0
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
                                    .tooltip(tip("刷新提交日志"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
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
            // Body: left commit table + right selected commit detail & changed files
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    // Left: Commit list
                    .child(
                        div()
                            .id("code-git-log-list")
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .py_0p5()
                            .when(self.git.log_commits.is_empty(), |d| {
                                d.child(
                                    div()
                                        .p_6()
                                        .text_size(fs(12.0))
                                        .text_color(c(TEXT_MUTED))
                                        .child(if self.git.log_loading {
                                            "正在加载提交历史..."
                                        } else {
                                            "暂无匹配的提交记录"
                                        }),
                                )
                            })
                            .children(self.git.log_commits.iter().enumerate().map(
                                |(ix, commit)| {
                                    let is_selected = self.git.selected_commit_hash.as_deref()
                                        == Some(commit.hash.as_str());
                                    let hash = commit.hash.clone();
                                    div()
                                        .id(SharedString::from(format!("code-git-commit-{ix}")))
                                        .h(px(26.0))
                                        .px_2p5()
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
                                        .child(
                                            div()
                                                .w(px(58.0))
                                                .flex_shrink_0()
                                                .font_family("JetBrains Mono")
                                                .text_size(fs(11.0))
                                                .text_color(c(ACCENT_BLUE))
                                                .child(commit.short_hash.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .overflow_hidden()
                                                .children(commit.refs.iter().take(3).map(|r| {
                                                    let rc = ref_badge_color(r);
                                                    div()
                                                        .px_1()
                                                        .py(px(0.5))
                                                        .rounded_sm()
                                                        .flex_shrink_0()
                                                        .bg(c(BG_CARD))
                                                        .border_1()
                                                        .border_color(c(rc))
                                                        .text_size(fs(10.0))
                                                        .text_color(c(rc))
                                                        .child(r.clone())
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(fs(12.0))
                                                        .text_color(c(TEXT_PRIMARY))
                                                        .child(commit.subject.clone()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w(px(108.0))
                                                .flex_shrink_0()
                                                .truncate()
                                                .text_size(fs(11.0))
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(commit.author.clone()),
                                        )
                                        .child(
                                            div()
                                                .w(px(92.0))
                                                .flex_shrink_0()
                                                .text_right()
                                                .truncate()
                                                .text_size(fs(11.0))
                                                .text_color(c(TEXT_MUTED))
                                                .child(commit.relative_time.clone()),
                                        )
                                },
                            )),
                    )
                    // Divider
                    .child(div().w(px(1.0)).h_full().flex_shrink_0().bg(c(BORDER_SUBTLE)))
                    // Right: Selected commit changed files (click to open Diff)
                    .child(
                        div()
                            .w(px(330.0))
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
                                        .text_size(fs(11.5))
                                        .text_color(c(TEXT_MUTED))
                                        .child("选择左侧提交以查看变更文件"),
                                )
                            })
                            .when_some(selected_commit, |d, commit| {
                                let repo_root = active_repo
                                    .as_ref()
                                    .map(|r| r.host_root.clone())
                                    .unwrap_or_default();
                                d.child(
                                    div()
                                        .px_2p5()
                                        .py_1p5()
                                        .border_b_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_size(fs(12.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .truncate()
                                                .child(commit.subject.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(fs(10.5))
                                                .text_color(c(TEXT_MUTED))
                                                .child(format!(
                                                    "{} · {} · {}",
                                                    commit.short_hash,
                                                    commit.author,
                                                    commit.relative_time
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("code-git-commit-files-scroll")
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_y_scroll()
                                        .py_1()
                                        .when(self.git.selected_commit_files_loading, |f| {
                                            f.child(
                                                div()
                                                    .px_2p5()
                                                    .py_2()
                                                    .text_size(fs(11.5))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("正在加载变更文件..."),
                                            )
                                        })
                                        .children(
                                            self.git.selected_commit_files.iter().enumerate().map(
                                                |(ix, file)| {
                                                    let color = git_kind_color(file.status);
                                                    let c_repo = repo_root.clone();
                                                    let c_hash = commit.hash.clone();
                                                    let c_short = commit.short_hash.clone();
                                                    let c_rel = file.rel_path.clone();
                                                    let is_diff_open = self
                                                        .git
                                                        .active_diff
                                                        .as_ref()
                                                        .is_some_and(|ad| {
                                                            ad.rel_path == file.rel_path
                                                                && matches!(
                                                                    &ad.source,
                                                                    DiffSource::Commit { hash, .. }
                                                                        if hash == &commit.hash
                                                                )
                                                        });
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "code-git-cf-{ix}"
                                                        )))
                                                        .h(px(24.0))
                                                        .px_2p5()
                                                        .cursor_pointer()
                                                        .bg(if is_diff_open {
                                                            c(BG_ACTIVE)
                                                        } else {
                                                            c(BG_CHROME)
                                                        })
                                                        .hover(|s| s.bg(c(BG_HOVER)))
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.open_commit_diff(
                                                                    c_repo.clone(),
                                                                    c_hash.clone(),
                                                                    c_short.clone(),
                                                                    c_rel.clone(),
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            div()
                                                                .w(px(14.0))
                                                                .flex_shrink_0()
                                                                .text_size(fs(10.5))
                                                                .font_weight(
                                                                    gpui::FontWeight::BOLD,
                                                                )
                                                                .text_color(c(color))
                                                                .child(file.status.short_code()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .text_size(fs(11.5))
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .child(file.file_name().to_owned()),
                                                        )
                                                        .when_some(file.parent_dir(), |p, dir| {
                                                            p.child(
                                                                div()
                                                                    .flex_1()
                                                                    .min_w_0()
                                                                    .truncate()
                                                                    .text_size(fs(10.5))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child(dir.to_owned()),
                                                            )
                                                        })
                                                },
                                            ),
                                        ),
                                )
                            }),
                    ),
            )
    }
}
