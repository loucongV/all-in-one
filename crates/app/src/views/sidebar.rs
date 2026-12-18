use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_ACTIVE, BG_CARD,
    BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SIDEBAR_WIDTH, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, icon, status_color,
};

impl AioApp {
    /// Unified 2-level collapsible workspace tree: Project (Workspace) -> Sessions (with Worktree support).
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let projects = self.service.list_projects();

        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .bg(c(BG_PANEL))
            .border_r_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                // Sidebar header
                div()
                    .px_3()
                    .h(px(34.0))
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_SECONDARY))
                            .child("工作空间"),
                    )
                    .child(
                        div()
                            .id("open-add-project-modal")
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_project_modal(window, cx);
                            }))
                            .child(icon(IconName::FolderPlus, 12.0).text_color(c(ACCENT_BLUE)))
                            .child("添加"),
                    ),
            )
            .child(
                // Single unified Project -> Sessions collapsible tree
                div()
                    .flex_1()
                    .id("workspace-tree-scroll")
                    .overflow_y_scroll()
                    .p_1p5()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(projects.is_empty(), |d| {
                        d.child(
                            div()
                                .p_3()
                                .rounded_md()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .flex_col()
                                .gap_2()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(c(TEXT_MUTED))
                                        .child("还没有工作空间，点击下方按钮选择一个项目目录。"),
                                )
                                .child(
                                    div()
                                        .id("empty-add-project-btn")
                                        .px_2p5()
                                        .py_1()
                                        .rounded_sm()
                                        .bg(c(ACCENT_BLUE))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(c(TEXT_PRIMARY))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_add_project_modal(window, cx);
                                        }))
                                        .child(icon(IconName::FolderPlus, 12.0).text_color(c(TEXT_PRIMARY)))
                                        .child("添加工作空间"),
                                ),
                        )
                    })
                    .children(projects.into_iter().map(|proj| {
                        let pid = proj.id.clone();
                        let pid_new = proj.id.clone();
                        let pid_imp = proj.id.clone();
                        let pid_del = proj.id.clone();
                        let pid_empty_new = proj.id.clone();
                        let expanded = self.expanded_projects.contains(&proj.id);
                        let is_selected_proj = self.selected_project_id.as_deref() == Some(&proj.id);
                        let sessions = self.service.list_sessions(Some(&proj.id));
                        let sess_count = sessions.len();

                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                // Project (Workspace) row
                                div()
                                    .id(SharedString::from(format!("tree-proj-{}", proj.id)))
                                    .px_1p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if is_selected_proj {
                                        c(BG_ACTIVE)
                                    } else {
                                        c(BG_PANEL)
                                    })
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected_project_id = Some(pid.clone());
                                        if !this.expanded_projects.remove(&pid) {
                                            this.expanded_projects.insert(pid.clone());
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                icon(
                                                    if expanded {
                                                        IconName::ChevronDown
                                                    } else {
                                                        IconName::ChevronRight
                                                    },
                                                    12.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                icon(IconName::FolderGit2, 13.0).text_color(
                                                    if is_selected_proj {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    },
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(proj.name),
                                            )
                                            .when(sess_count > 0, |d| {
                                                d.child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format!("({sess_count})")),
                                                )
                                            }),
                                    )
                                    .child(
                                        // Per-project quick actions: New Session / Import Native / Remove Project
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("proj-new-{}", proj.id)))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded_sm()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        cx.stop_propagation();
                                                        this.open_new_session_modal(pid_new.clone(), window, cx);
                                                    }))
                                                    .child(icon(IconName::Plus, 12.0).text_color(c(TEXT_SECONDARY))),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("proj-imp-{}", proj.id)))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded_sm()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.open_import_native_modal(pid_imp.clone(), cx);
                                                    }))
                                                    .child(icon(IconName::Download, 11.0).text_color(c(TEXT_MUTED))),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("proj-del-{}", proj.id)))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded_sm()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.delete_project(pid_del.clone(), cx);
                                                    }))
                                                    .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                                            ),
                                    ),
                            )
                            .when(expanded, |d| {
                                d.child(
                                    // Indented Sessions under this Workspace
                                    div()
                                        .ml_3()
                                        .pl_2()
                                        .border_l_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .when(sessions.is_empty(), |inner| {
                                            inner.child(
                                                div()
                                                    .id(SharedString::from(format!("proj-empty-new-{pid_empty_new}")))
                                                    .px_2()
                                                    .py_1()
                                                    .rounded_sm()
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .gap_1()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.open_new_session_modal(pid_empty_new.clone(), window, cx);
                                                    }))
                                                    .child(icon(IconName::Plus, 11.0).text_color(c(TEXT_MUTED)))
                                                    .child("新建会话（支持 Worktree）"),
                                            )
                                        })
                                        .children(sessions.into_iter().map(|sess| {
                                            let selected = self.selected_session_id.as_deref()
                                                == Some(&sess.id);
                                            let sid = sess.id.clone();
                                            let sid_del = sess.id.clone();
                                            let pid_sess = sess.project_id.clone();
                                            let has_wt = sess.worktree_branch.is_some();
                                            let ctx_pct = if sess.context_size > 0 {
                                                format!(
                                                    " · {}%",
                                                    ((sess.context_used as f64
                                                        / sess.context_size as f64)
                                                        * 100.0)
                                                        .round()
                                                        as u32
                                                )
                                            } else {
                                                String::new()
                                            };

                                            div()
                                                .id(SharedString::from(format!("tree-sess-{}", sess.id)))
                                                .px_2()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(if selected { c(BG_CARD) } else { c(BG_PANEL) })
                                                .border_1()
                                                .border_color(if selected {
                                                    c(BORDER_STRONG)
                                                } else {
                                                    c(BG_PANEL)
                                                })
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_project_id = Some(pid_sess.clone());
                                                    this.select_session(sid.clone(), cx);
                                                }))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .child(
                                                                    div()
                                                                        .w(px(6.0))
                                                                        .h(px(6.0))
                                                                        .rounded_full()
                                                                        .bg(status_color(sess.status)),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .font_weight(if selected {
                                                                            gpui::FontWeight::MEDIUM
                                                                        } else {
                                                                            gpui::FontWeight::NORMAL
                                                                        })
                                                                        .text_color(if selected {
                                                                            c(TEXT_PRIMARY)
                                                                        } else {
                                                                            c(TEXT_SECONDARY)
                                                                        })
                                                                        .child(sess.title),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!("del-{}", sess.id)))
                                                                .w(px(18.0))
                                                                .h(px(18.0))
                                                                .rounded_sm()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .hover(|s| s.text_color(c(ACCENT_RED)))
                                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                                    cx.stop_propagation();
                                                                    this.delete_session(sid_del.clone(), has_wt, cx);
                                                                }))
                                                                .child(icon(IconName::X, 10.0).text_color(c(TEXT_MUTED))),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .text_size(px(10.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format!(
                                                            "{}{}",
                                                            sess.status.display_zh(),
                                                            ctx_pct
                                                        ))
                                                        .when_some(sess.worktree_branch, |d, br| {
                                                            d.child(
                                                                div()
                                                                    .px_1()
                                                                    .py_0p5()
                                                                    .rounded_sm()
                                                                    .bg(c(ACCENT_AMBER_BG))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_0p5()
                                                                    .text_color(c(ACCENT_AMBER))
                                                                    .child(
                                                                        icon(IconName::GitBranch, 9.0)
                                                                            .text_color(c(ACCENT_AMBER)),
                                                                    )
                                                                    .child(br),
                                                            )
                                                        }),
                                                )
                                        })),
                                )
                            })
                    })),
            )
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.0))
                    .text_color(c(TEXT_MUTED))
                    .child("项目 → 会话（Worktree）")
                    .child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .bg(c(ACCENT_BLUE_BG))
                            .text_color(c(ACCENT_BLUE))
                            .child("ACP"),
                    ),
            )
    }
}
