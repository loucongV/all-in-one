//! IDEA-style Git Branches overlay modal (Checkout / New Branch / Merge / Delete / Pull / Push).

use aio_code::GitBranchItem;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::input::Input;

use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_RED, ACCENT_RED_BG,
    BG_ACTIVE, BG_CARD, BG_CHROME, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE,
    IconName, ModalSize, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, fs, icon, tip,
};
use crate::views::code::CodeWorkbenchView;
use crate::views::modals::modal_shadow;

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

        div()
            .w(px(ModalSize::Md.width_px()))
            .max_h(px(560.0))
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(c(BORDER_STRONG))
            .shadow(modal_shadow())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Header
            .child(
                div()
                    .px_4()
                    .py_3()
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
                            .child(icon(IconName::GitBranch, 15.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(fs(13.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(match &active_repo {
                                        Some(r) => format!("Git 分支 · {}", r.name),
                                        None => "Git 分支".to_owned(),
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .id("code-git-branch-new-toggle")
                                    .h(px(26.0))
                                    .px_2p5()
                                    .rounded_md()
                                    .bg(c(ACCENT_BLUE_BG))
                                    .border_1()
                                    .border_color(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(fs(11.5))
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.git.show_new_branch_form =
                                            !this.git.show_new_branch_form;
                                        if this.git.show_new_branch_form {
                                            this.git.new_branch_input.update(cx, |st, cx| {
                                                st.focus(window, cx);
                                            });
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::GitBranchPlus, 12.0)
                                            .text_color(c(ACCENT_BLUE)),
                                    )
                                    .child("新建分支"),
                            )
                            .child(
                                div()
                                    .id("code-git-branch-close")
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
                                    .child(icon(IconName::X, 13.0).text_color(c(TEXT_SECONDARY))),
                            ),
                    ),
            )
            // Multi-repo selector strip when workspace has multiple repositories
            .when(self.git.repos.len() > 1, |d| {
                d.child(
                    div()
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .flex_wrap()
                        .children(self.git.repos.iter().enumerate().map(|(ix, repo)| {
                            let is_active = active_repo
                                .as_ref()
                                .is_some_and(|r| r.host_root == repo.host_root);
                            let root = repo.host_root.clone();
                            div()
                                .id(SharedString::from(format!("code-branch-repo-{ix}")))
                                .px_2()
                                .py_0p5()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(if is_active {
                                    c(ACCENT_BLUE_BG)
                                } else {
                                    c(BG_CARD)
                                })
                                .border_1()
                                .border_color(if is_active {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .text_size(fs(11.0))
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
            // Inline New Branch creation form
            .when(self.git.show_new_branch_form, |d| {
                d.child(
                    div()
                        .px_4()
                        .py_2p5()
                        .bg(c(BG_CHROME))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .h(px(30.0))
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
                                .h(px(30.0))
                                .px_3()
                                .rounded_md()
                                .bg(c(ACCENT_BLUE))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.9))
                                .flex()
                                .items_center()
                                .text_size(fs(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c(0xFFFFFF))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.git_create_branch(window, cx);
                                }))
                                .child("创建并切换"),
                        ),
                )
            })
            // Search filter input
            .child(
                div()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(
                        div()
                            .h(px(30.0))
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
            // Error banner
            .when_some(self.overlay_error.clone(), |d, err| {
                d.child(
                    div()
                        .px_4()
                        .py_1p5()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .text_size(fs(11.5))
                        .text_color(c(ACCENT_RED))
                        .child(err),
                )
            })
            // Scrollable branch sections
            .child(
                div()
                    .id("code-git-branches-scroll")
                    .flex_1()
                    .min_h(px(180.0))
                    .overflow_y_scroll()
                    .py_2()
                    .when(self.git.branches_loading && self.git.branches.is_empty(), |d| {
                        d.child(
                            div()
                                .p_6()
                                .text_center()
                                .text_size(fs(12.0))
                                .text_color(c(TEXT_MUTED))
                                .child("正在加载分支列表..."),
                        )
                    })
                    .when(!local_branches.is_empty(), |d| {
                        d.child(render_branch_section_header("本地分支", local_branches.len()))
                            .children(local_branches.iter().enumerate().map(|(ix, b)| {
                                self.render_branch_row("local", ix, b, cx)
                            }))
                    })
                    .when(!remote_branches.is_empty(), |d| {
                        d.child(render_branch_section_header("远程分支", remote_branches.len()))
                            .children(remote_branches.iter().enumerate().map(|(ix, b)| {
                                self.render_branch_row("remote", ix, b, cx)
                            }))
                    })
                    .when(
                        !self.git.branches_loading
                            && local_branches.is_empty()
                            && remote_branches.is_empty(),
                        |d| {
                            d.child(
                                div()
                                    .p_6()
                                    .text_center()
                                    .text_size(fs(12.0))
                                    .text_color(c(TEXT_MUTED))
                                    .child("没有匹配的分支"),
                            )
                        },
                    ),
            )
    }

    fn render_branch_row(
        &self,
        section: &'static str,
        ix: usize,
        branch: &GitBranchItem,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_current = branch.is_current;
        let is_remote = branch.is_remote;
        let checkout_name = branch.name.clone();
        let merge_name = branch.name.clone();
        let delete_name = branch.name.clone();

        div()
            .id(SharedString::from(format!("code-branch-{section}-{ix}")))
            .group("git-branch-row")
            .min_h(px(34.0))
            .px_4()
            .py_1()
            .cursor_pointer()
            .bg(if is_current {
                c(BG_ACTIVE)
            } else {
                c(BG_PANEL)
            })
            .hover(|s| s.bg(c(BG_HOVER)))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .when(!is_current, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    this.git_checkout_branch(checkout_name.clone(), is_remote, window, cx);
                }))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                icon(
                                    if is_current {
                                        IconName::Check
                                    } else {
                                        IconName::GitBranch
                                    },
                                    12.0,
                                )
                                .text_color(if is_current {
                                    c(ACCENT_GREEN)
                                } else {
                                    c(TEXT_MUTED)
                                }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(fs(12.5))
                                    .font_weight(if is_current {
                                        gpui::FontWeight::SEMIBOLD
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(branch.name.clone()),
                            )
                            .when(is_current, |d| {
                                d.child(
                                    div()
                                        .px_1p5()
                                        .rounded_sm()
                                        .bg(c(ACCENT_GREEN_BG))
                                        .text_size(fs(10.0))
                                        .text_color(c(ACCENT_GREEN))
                                        .child("当前"),
                                )
                            })
                            .when(branch.ahead > 0 || branch.behind > 0, |d| {
                                d.child(
                                    div()
                                        .text_size(fs(10.5))
                                        .text_color(c(ACCENT_BLUE))
                                        .child(format!(
                                            "{}{}",
                                            if branch.ahead > 0 {
                                                format!("↑{} ", branch.ahead)
                                            } else {
                                                String::new()
                                            },
                                            if branch.behind > 0 {
                                                format!("↓{}", branch.behind)
                                            } else {
                                                String::new()
                                            }
                                        )),
                                )
                            }),
                    )
                    .when(!branch.commit_summary.is_empty(), |d| {
                        d.child(
                            div()
                                .pl(px(18.0))
                                .truncate()
                                .text_size(fs(10.5))
                                .text_color(c(TEXT_MUTED))
                                .child(branch.commit_summary.clone()),
                        )
                    }),
            )
            .when(!is_current, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .flex_shrink_0()
                        .invisible()
                        .group_hover("git-branch-row", |s| s.visible())
                        .child(
                            div()
                                .id(SharedString::from(format!(
                                    "code-branch-merge-{section}-{ix}"
                                )))
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .hover(|s| s.bg(c(ACCENT_BLUE_BG)))
                                .tooltip(tip("合并到当前分支"))
                                .text_size(fs(10.5))
                                .text_color(c(ACCENT_BLUE))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.git_merge_branch(merge_name.clone(), window, cx);
                                }))
                                .child("合并"),
                        )
                        .when(!is_remote, |box_el| {
                            box_el.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "code-branch-del-{section}-{ix}"
                                    )))
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded_sm()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                    .tooltip(tip("删除本地分支"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.git_delete_branch(delete_name.clone(), cx);
                                    }))
                                    .child(icon(IconName::Trash, 11.5).text_color(c(ACCENT_RED))),
                            )
                        }),
                )
            })
    }
}

fn render_branch_section_header(title: &'static str, count: usize) -> impl IntoElement {
    div()
        .px_4()
        .py_1()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(fs(10.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c(TEXT_MUTED))
                .child(format!("{title} ({count})")),
        )
}
