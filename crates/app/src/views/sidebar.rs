use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, ACCENT_RED_BG, BG_CARD,
    BG_CHROME, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SIDEBAR_WIDTH,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, status_color, tip,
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
                            .tooltip(tip("添加新的工作空间目录"))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(c(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_project_menu_id = None;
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
                    .px_2()
                    .py_2()
                    .flex()
                    .flex_col()
                    .gap_2()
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
                                        .child("还没有工作空间，点击下方添加一个项目目录。"),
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
                                        .child(
                                            icon(IconName::FolderPlus, 12.0)
                                                .text_color(c(TEXT_PRIMARY)),
                                        )
                                        .child("添加工作空间"),
                                ),
                        )
                    })
                    .children(projects.into_iter().map(|proj| {
                        let pid = proj.id.clone();
                        let pid_new = proj.id.clone();
                        let pid_menu = proj.id.clone();
                        let pid_menu_new = proj.id.clone();
                        let pid_menu_imp = proj.id.clone();
                        let pid_menu_del = proj.id.clone();
                        let pid_empty_new = proj.id.clone();
                        let expanded = self.expanded_projects.contains(&proj.id);
                        let menu_open = self.open_project_menu_id.as_deref() == Some(&proj.id);
                        let is_selected_proj =
                            self.selected_project_id.as_deref() == Some(&proj.id);
                        let sessions = self.service.list_sessions(Some(&proj.id));
                        let sess_count = sessions.len();

                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                // Clean restrained Project row (no chunky background box; only + and ⋯ with tooltips)
                                div()
                                    .id(SharedString::from(format!("tree-proj-{}", proj.id)))
                                    .h(px(28.0))
                                    .px_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.open_project_menu_id = None;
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
                                                    11.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                icon(IconName::FolderGit2, 13.0).text_color(
                                                    if is_selected_proj {
                                                        c(ACCENT_BLUE)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    },
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(if is_selected_proj {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    })
                                                    .child(proj.name),
                                            )
                                            .when(sess_count > 0, |d| {
                                                d.child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(format!("{sess_count}")),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "proj-new-{}",
                                                        proj.id
                                                    )))
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded_sm()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .tooltip(tip("在此项目下新建会话"))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
                                                            this.open_project_menu_id = None;
                                                            this.open_new_session_modal(
                                                                pid_new.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child(
                                                        icon(IconName::Plus, 12.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "proj-more-{}",
                                                        proj.id
                                                    )))
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded_sm()
                                                    .bg(if menu_open {
                                                        c(BG_CARD)
                                                    } else {
                                                        c(BG_PANEL)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                    .tooltip(tip("更多工作空间操作"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        if this.open_project_menu_id.as_deref()
                                                            == Some(&pid_menu)
                                                        {
                                                            this.open_project_menu_id = None;
                                                        } else {
                                                            this.open_project_menu_id =
                                                                Some(pid_menu.clone());
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(IconName::Ellipsis, 13.0)
                                                            .text_color(c(TEXT_MUTED)),
                                                    ),
                                            ),
                                    ),
                            )
                            .when(menu_open, |d| {
                                // Explicit labeled action menu (zero mystery icons, prevents accidental delete)
                                d.child(
                                    div()
                                        .mx_1()
                                        .p_1()
                                        .rounded_md()
                                        .bg(c(BG_CHROME))
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .flex()
                                        .flex_col()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "menu-new-{pid_menu_new}"
                                                )))
                                                .px_2()
                                                .py_1()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_xs()
                                                .text_color(c(TEXT_PRIMARY))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_project_menu_id = None;
                                                        this.open_new_session_modal(
                                                            pid_menu_new.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    icon(IconName::Plus, 12.0)
                                                        .text_color(c(ACCENT_BLUE)),
                                                )
                                                .child("新建会话（支持 Worktree）"),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "menu-imp-{pid_menu_imp}"
                                                )))
                                                .px_2()
                                                .py_1()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_xs()
                                                .text_color(c(TEXT_PRIMARY))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_project_menu_id = None;
                                                    this.open_import_native_modal(
                                                        pid_menu_imp.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .child(
                                                    icon(IconName::Download, 12.0)
                                                        .text_color(c(TEXT_SECONDARY)),
                                                )
                                                .child("导入本机 agy 历史会话"),
                                        )
                                        .child(div().h(px(1.0)).w_full().bg(c(BORDER_SUBTLE)).my_0p5())
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "menu-del-{pid_menu_del}"
                                                )))
                                                .px_2()
                                                .py_1()
                                                .rounded_sm()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .text_xs()
                                                .text_color(c(ACCENT_RED))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_project_menu_id = None;
                                                    this.delete_project(pid_menu_del.clone(), cx);
                                                }))
                                                .child(
                                                    icon(IconName::X, 12.0)
                                                        .text_color(c(ACCENT_RED)),
                                                )
                                                .child("移除此工作空间"),
                                        ),
                                )
                            })
                            .when(expanded, |d| {
                                d.child(
                                    // Indented Sessions under this Workspace
                                    div()
                                        .ml_3()
                                        .pl_2p5()
                                        .border_l_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .when(sessions.is_empty(), |inner| {
                                            inner.child(
                                                div()
                                                    .px_1p5()
                                                    .py_1()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .text_size(px(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .child("暂无会话")
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "proj-empty-new-{pid_empty_new}"
                                                            )))
                                                            .px_1p5()
                                                            .py_0p5()
                                                            .rounded_sm()
                                                            .cursor_pointer()
                                                            .hover(|s| s.bg(c(BG_HOVER)))
                                                            .text_color(c(ACCENT_BLUE))
                                                            .on_click(cx.listener(
                                                                move |this, _, window, cx| {
                                                                    this.open_new_session_modal(
                                                                        pid_empty_new.clone(),
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .child("+ 新建"),
                                                    ),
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
                                                .id(SharedString::from(format!(
                                                    "tree-sess-{}",
                                                    sess.id
                                                )))
                                                .px_2()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .bg(if selected {
                                                    c(BG_CARD)
                                                } else {
                                                    c(BG_PANEL)
                                                })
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
                                                    this.open_project_menu_id = None;
                                                    this.selected_project_id =
                                                        Some(pid_sess.clone());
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
                                                                        .bg(status_color(
                                                                            sess.status,
                                                                        )),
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
                                                                .id(SharedString::from(format!(
                                                                    "del-{}",
                                                                    sess.id
                                                                )))
                                                                .w(px(18.0))
                                                                .h(px(18.0))
                                                                .rounded_sm()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                                                .tooltip(tip("删除此会话"))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        cx.stop_propagation();
                                                                        this.delete_session(
                                                                            sid_del.clone(),
                                                                            has_wt,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .child(
                                                                    icon(IconName::X, 10.0)
                                                                        .text_color(c(TEXT_MUTED)),
                                                                ),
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
                                                                        icon(
                                                                            IconName::GitBranch,
                                                                            9.0,
                                                                        )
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
                    .child("工作空间 → 会话")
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
