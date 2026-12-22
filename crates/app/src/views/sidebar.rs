use gpui::{
    Anchor, BoxShadow, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, hsla, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;

use super::workspace_sidebar::SidebarLayout;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_RED, ACCENT_RED_BG, BG_CARD, BG_HOVER,
    BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, c, icon, status_color, tip,
};

impl AioApp {
    /// Unified 2-level collapsible workspace tree: Project (Workspace) -> Sessions.
    pub fn render_sidebar(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let projects = self.service.list_projects();
        let multiple = self.service.agent_settings().enabled().count() > 1;
        let archived_total = self
            .service
            .list_sessions(None)
            .into_iter()
            .filter(|s| s.archived)
            .count();
        let weak_app = cx.entity().downgrade();

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Sidebar header
                div()
                    .px_3()
                    .h(px(SUBBAR_HEIGHT))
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
                            .child("项目"),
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
                            .tooltip(tip("添加项目"))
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
                // Unified Project -> Sessions collapsible tree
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
                                        .child("还没有项目，点击下方添加一个项目。"),
                                )
                                .child(
                                    crate::theme::action_button("empty-add-project-btn")
                                        .primary()
                                        .icon(IconName::FolderPlus)
                                        .label("添加项目")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_add_project_modal(window, cx);
                                        })),
                                ),
                        )
                    })
                    .children(projects.into_iter().map(|proj| {
                        let pid = proj.id.clone();
                        let pid_new = proj.id.clone();
                        let pid_menu = proj.id.clone();
                        let proj_root_copy = proj.root_path.clone();
                        let pid_empty_new = proj.id.clone();
                        let app_for_menu = weak_app.clone();
                        let app_for_sess = weak_app.clone();
                        let expanded = self.expanded_projects.contains(&proj.id);
                        let is_selected_proj =
                            self.selected_project_id.as_deref() == Some(&proj.id);
                        let sessions: Vec<_> = self
                            .service
                            .list_sessions(Some(&proj.id))
                            .into_iter()
                            .filter(|s| self.show_archived_sessions || !s.archived)
                            .collect();
                        let sess_count = sessions.len();

                        let proj_group = SharedString::from(format!("proj-row-{}", proj.id));
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                // Project header row with hover-revealed '+' and Popover menu '⋯'
                                div()
                                    .id(SharedString::from(format!("tree-proj-{}", proj.id)))
                                    .group(proj_group.clone())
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
                                                    .min_w_0()
                                                    .truncate()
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
                                                        .text_size(crate::theme::fs(10.0))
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
                                            .opacity(0.0)
                                            .group_hover(proj_group, |s| s.opacity(1.0))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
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
                                                    .tooltip(tip("新建会话"))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            cx.stop_propagation();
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
                                                Popover::new(SharedString::from(format!(
                                                    "proj-pop-{}",
                                                    proj.id
                                                )))
                                                .anchor(Anchor::TopRight)
                                                .appearance(false)
                                                .trigger(
                                                    Button::new(SharedString::from(format!(
                                                        "proj-more-btn-{}",
                                                        proj.id
                                                    )))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Ellipsis)
                                                    .tooltip("更多操作"),
                                                )
                                                .content(move |_, _, cx| {
                                                    let pop_entity = cx.entity();
                                                    let pop_code = pop_entity.clone();
                                                    let pop1 = pop_entity.clone();
                                                    let pop2 = pop_entity.clone();
                                                    let pop3 = pop_entity.clone();
                                                    let pop4 = pop_entity.clone();
                                                    let pop5 = pop_entity.clone();
                                                    let app_code = app_for_menu.clone();
                                                    let app1 = app_for_menu.clone();
                                                    let app2 = app_for_menu.clone();
                                                    let app3 = app_for_menu.clone();
                                                    let app4 = app_for_menu.clone();
                                                    let app5 = app_for_menu.clone();
                                                    let pid_code = pid_menu.clone();
                                                    let pid1 = pid_menu.clone();
                                                    let pid2 = pid_menu.clone();
                                                    let pid3 = pid_menu.clone();
                                                    let pid4 = pid_menu.clone();
                                                    let pid5 = pid_menu.clone();
                                                    let root4 = proj_root_copy.clone();

                                                    div()
                                                        .min_w(px(188.0))
                                                        .p_1p5()
                                                        .rounded_xl()
                                                        .bg(c(BG_CARD))
                                                        .border_1()
                                                        .border_color(c(BORDER_STRONG))
                                                        .shadow(vec![BoxShadow {
                                                            color: hsla(0.0, 0.0, 0.0, 0.45),
                                                            offset: point(px(0.0), px(6.0)),
                                                            blur_radius: px(18.0),
                                                            spread_radius: px(0.0),
                                                            inset: false,
                                                        }])
                                                        .flex()
                                                        .flex_col()
                                                        .gap_0p5()
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-new-{pid1}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .on_click(move |_, window, cx| {
                                                                    pop1.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) = app1.upgrade() {
                                                                        app.update(cx, |this, cx| {
                                                                            this.open_new_session_modal(
                                                                                pid1.clone(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::Plus, 13.0)
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_SECONDARY)),
                                                                )
                                                                .child("新建会话"),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-code-{pid_code}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .on_click(move |_, window, cx| {
                                                                    pop_code.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) =
                                                                        app_code.upgrade()
                                                                    {
                                                                        app.update(cx, |this, cx| {
                                                                            this.open_project_in_code(
                                                                                &pid_code,
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::Code, 13.0)
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_SECONDARY)),
                                                                )
                                                                .child("打开代码"),
                                                        )
                                                        .child(
                                                            div()
                                                                .h(px(1.0))
                                                                .w_full()
                                                                .bg(c(BORDER_SUBTLE))
                                                                .my_1(),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-imp-{pid2}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .on_click(move |_, window, cx| {
                                                                    pop2.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) = app2.upgrade() {
                                                                        app.update(cx, |this, cx| {
                                                                            this.open_import_native_modal(
                                                                                pid2.clone(),
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::Download, 13.0)
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_SECONDARY)),
                                                                )
                                                                .child("导入历史对话"),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-ren-{pid3}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .on_click(move |_, window, cx| {
                                                                    pop3.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) = app3.upgrade() {
                                                                        app.update(cx, |this, cx| {
                                                                            this.open_rename_project_modal(
                                                                                pid3.clone(),
                                                                                window,
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::Pencil, 12.5)
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_SECONDARY)),
                                                                )
                                                                .child("重命名项目"),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-copy-{pid4}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(TEXT_PRIMARY))
                                                                .on_click(move |_, window, cx| {
                                                                    pop4.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) = app4.upgrade() {
                                                                        app.update(cx, |this, cx| {
                                                                            this.copy_text_with_feedback(
                                                                                format!("proj-{pid4}"),
                                                                                root4.clone(),
                                                                                Some("已复制项目路径"),
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::Copy, 12.5)
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_SECONDARY)),
                                                                )
                                                                .child("复制目录路径"),
                                                        )
                                                        .child(
                                                            div()
                                                                .h(px(1.0))
                                                                .w_full()
                                                                .bg(c(BORDER_SUBTLE))
                                                                .my_1(),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "pop-del-{pid5}"
                                                                )))
                                                                .h(px(30.0))
                                                                .px_2p5()
                                                                .rounded_lg()
                                                                .cursor_pointer()
                                                                .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                                                .flex()
                                                                .items_center()
                                                                .gap_2p5()
                                                                .whitespace_nowrap()
                                                                .text_xs()
                                                                .text_color(c(ACCENT_RED))
                                                                .on_click(move |_, window, cx| {
                                                                    pop5.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                    if let Some(app) = app5.upgrade() {
                                                                        app.update(cx, |this, cx| {
                                                                            this.open_confirm_delete_project(
                                                                                pid5.clone(),
                                                                                cx,
                                                                            );
                                                                        });
                                                                    }
                                                                })
                                                                .child(
                                                                    icon(IconName::X, 13.0)
                                                                        .text_color(c(ACCENT_RED)),
                                                                )
                                                                .child("移除项目"),
                                                        )
                                                }),
                                            ),
                                    ),
                            )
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
                                        .gap_0p5()
                                        .when(sessions.is_empty(), |inner| {
                                            inner.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "proj-empty-new-{pid_empty_new}"
                                                    )))
                                                    .h(px(26.0))
                                                    .px_2()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .hover(|s| {
                                                        s.bg(c(BG_HOVER))
                                                            .text_color(c(TEXT_SECONDARY))
                                                    })
                                                    .tooltip(tip("点击新建会话"))
                                                    .flex()
                                                    .items_center()
                                                    .text_size(crate::theme::fs(11.0))
                                                    .text_color(c(TEXT_MUTED))
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.open_new_session_modal(
                                                                pid_empty_new.clone(),
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    ))
                                                    .child("暂无会话"),
                                            )
                                        })
                                        .children(sessions.into_iter().map(|sess| {
                                            let selected = self.selected_session_id.as_deref()
                                                == Some(&sess.id);
                                            let sid = sess.id.clone();
                                            let sid_menu = sess.id.clone();
                                            let pid_sess = sess.project_id.clone();
                                            let has_wt = sess.worktree_branch.is_some();
                                            let is_pinned = sess.pinned;
                                            let is_archived = sess.archived;
                                            let app_sess = app_for_sess.clone();
                                            let wt_branch = sess.worktree_branch.clone();
                                            let sess_group =
                                                SharedString::from(format!("sess-row-{}", sess.id));

                                            div()
                                                .id(SharedString::from(format!(
                                                    "tree-sess-{}",
                                                    sess.id
                                                )))
                                                .group(sess_group.clone())
                                                .h(px(28.0))
                                                .pl_2()
                                                .pr(px(5.0))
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
                                                .items_center()
                                                .justify_between()
                                                .gap_1()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_project_id =
                                                        Some(pid_sess.clone());
                                                    this.select_session(sid.clone(), cx);
                                                }))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1p5()
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .w(px(6.0))
                                                                .h(px(6.0))
                                                                .rounded_full()
                                                                .bg(status_color(sess.status)),
                                                        )
                                                        .when(multiple, |d| {
                                                            d.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .px_1()
                                                                    .rounded_sm()
                                                                    .bg(c(BG_CARD))
                                                                    .text_size(crate::theme::fs(
                                                                        10.0,
                                                                    ))
                                                                    .text_color(c(TEXT_SECONDARY))
                                                                    .child(sess.agent_kind.name()),
                                                            )
                                                        })
                                                        .when(is_pinned, |d| {
                                                            d.child(
                                                                icon(IconName::Pin, 10.0)
                                                                    .flex_shrink_0()
                                                                    .text_color(c(TEXT_MUTED)),
                                                            )
                                                        })
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w(px(52.0))
                                                                .truncate()
                                                                .text_xs()
                                                                .font_weight(if selected {
                                                                    gpui::FontWeight::MEDIUM
                                                                } else {
                                                                    gpui::FontWeight::NORMAL
                                                                })
                                                                .text_color(if is_archived {
                                                                    c(TEXT_MUTED)
                                                                } else if selected {
                                                                    c(TEXT_PRIMARY)
                                                                } else {
                                                                    c(TEXT_SECONDARY)
                                                                })
                                                                .child(sess.title),
                                                        )
                                                        .when(is_archived, |d| {
                                                            d.child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .px_1()
                                                                    .rounded_sm()
                                                                    .bg(c(BG_CARD))
                                                                    .text_size(crate::theme::fs(
                                                                        9.0,
                                                                    ))
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child("归档"),
                                                            )
                                                        })
                                                        .when_some(wt_branch, |d, br| {
                                                            let br_tip = br.clone();
                                                            let wt_id = SharedString::from(
                                                                format!("tree-sess-wt-{}", sess.id),
                                                            );
                                                            d.child(
                                                                div()
                                                                    .id(wt_id)
                                                                    .min_w_0()
                                                                    .max_w(px(160.0))
                                                                    .px_1p5()
                                                                    .py(px(1.0))
                                                                    .rounded_sm()
                                                                    .bg(c(ACCENT_AMBER_BG))
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_0p5()
                                                                    .text_size(crate::theme::fs(
                                                                        9.5,
                                                                    ))
                                                                    .text_color(c(ACCENT_AMBER))
                                                                    .tooltip(move |window, cx| {
                                                                        Tooltip::new(format!(
                                                                            "Worktree 分支：{br_tip}"
                                                                        ))
                                                                        .build(window, cx)
                                                                    })
                                                                    .child(
                                                                        icon(
                                                                            IconName::GitBranch,
                                                                            9.5,
                                                                        )
                                                                        .flex_shrink_0()
                                                                        .text_color(c(ACCENT_AMBER)),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .truncate()
                                                                            .child(br),
                                                                    ),
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .opacity(0.0)
                                                        .group_hover(sess_group, |s| s.opacity(1.0))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| {
                                                                cx.stop_propagation();
                                                            },
                                                        )
                                                        .child(
                                                            Popover::new(SharedString::from(
                                                                format!("sess-pop-{sid_menu}"),
                                                            ))
                                                            .anchor(Anchor::TopRight)
                                                            .appearance(false)
                                                            .trigger(
                                                                Button::new(SharedString::from(
                                                                    format!(
                                                                        "sess-more-{sid_menu}"
                                                                    ),
                                                                ))
                                                                .ghost()
                                                                .xsmall()
                                                                .icon(IconName::Ellipsis)
                                                                .tooltip("会话操作"),
                                                            )
                                                            .content(move |_, _, cx| {
                                                                let pop = cx.entity();
                                                                let p0 = pop.clone();
                                                                let p1 = pop.clone();
                                                                let p2 = pop.clone();
                                                                let p3 = pop.clone();
                                                                let p4 = pop.clone();
                                                                let p5 = pop.clone();
                                                                let a0 = app_sess.clone();
                                                                let a1 = app_sess.clone();
                                                                let a2 = app_sess.clone();
                                                                let a3 = app_sess.clone();
                                                                let a4 = app_sess.clone();
                                                                let a5 = app_sess.clone();
                                                                let s0 = sid_menu.clone();
                                                                let s1 = sid_menu.clone();
                                                                let s2 = sid_menu.clone();
                                                                let s3 = sid_menu.clone();
                                                                let s4 = sid_menu.clone();
                                                                let s5 = sid_menu.clone();

                                                                div()
                                                                    .min_w(px(188.0))
                                                                    .p_1p5()
                                                                    .rounded_xl()
                                                                    .bg(c(BG_CARD))
                                                                    .border_1()
                                                                    .border_color(c(BORDER_STRONG))
                                                                    .shadow(vec![BoxShadow {
                                                                        color: hsla(
                                                                            0.0, 0.0, 0.0, 0.45,
                                                                        ),
                                                                        offset: point(
                                                                            px(0.0),
                                                                            px(6.0),
                                                                        ),
                                                                        blur_radius: px(18.0),
                                                                        spread_radius: px(0.0),
                                                                        inset: false,
                                                                    }])
                                                                    .flex()
                                                                    .flex_col()
                                                                    .gap_0p5()
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-code-{s0}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_between()
                                                                            .gap_3()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p0.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a0.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.open_session_in_code(
                                                                                                    &s0,
                                                                                                    None,
                                                                                                    window,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .gap_2p5()
                                                                                    .child(
                                                                                        icon(
                                                                                            IconName::Code,
                                                                                            13.0,
                                                                                        )
                                                                                        .flex_shrink_0()
                                                                                        .text_color(c(
                                                                                            TEXT_SECONDARY,
                                                                                        )),
                                                                                    )
                                                                                    .child("打开代码"),
                                                                            )
                                                                            .when(has_wt, |d| {
                                                                                d.child(
                                                                                    div()
                                                                                        .flex_shrink_0()
                                                                                        .px_1p5()
                                                                                        .py(px(1.0))
                                                                                        .rounded_sm()
                                                                                        .bg(c(ACCENT_AMBER_BG))
                                                                                        .text_size(crate::theme::fs(9.5))
                                                                                        .text_color(c(ACCENT_AMBER))
                                                                                        .child("Worktree"),
                                                                                )
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .h(px(1.0))
                                                                            .w_full()
                                                                            .bg(c(BORDER_SUBTLE))
                                                                            .my_1(),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-ren-{s1}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p1.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a1.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.open_rename_session_modal(s1.clone(), window, cx);
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::Pencil,
                                                                                    12.5,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_SECONDARY,
                                                                                )),
                                                                            )
                                                                            .child("重命名"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-pin-{s2}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p2.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a2.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.toggle_pin_session(s2.clone(), cx);
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::Pin,
                                                                                    12.5,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_SECONDARY,
                                                                                )),
                                                                            )
                                                                            .child(if is_pinned {
                                                                                "取消置顶"
                                                                            } else {
                                                                                "置顶会话"
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-arch-{s3}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p3.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a3.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.toggle_archive_session(s3.clone(), cx);
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    if is_archived {
                                                                                        IconName::ArchiveRestore
                                                                                    } else {
                                                                                        IconName::Archive
                                                                                    },
                                                                                    12.5,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_SECONDARY,
                                                                                )),
                                                                            )
                                                                            .child(if is_archived {
                                                                                "取消归档"
                                                                            } else {
                                                                                "归档会话"
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-exp-{s4}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(BG_HOVER))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                TEXT_PRIMARY,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p4.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a4.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.export_session(s4.clone(), cx);
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::FileDown,
                                                                                    12.5,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_SECONDARY,
                                                                                )),
                                                                            )
                                                                            .child("导出 Markdown"),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .h(px(1.0))
                                                                            .w_full()
                                                                            .bg(c(BORDER_SUBTLE))
                                                                            .my_1(),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                format!(
                                                                                    "sp-del-{s5}"
                                                                                ),
                                                                            ))
                                                                            .h(px(30.0))
                                                                            .px_2p5()
                                                                            .rounded_lg()
                                                                            .cursor_pointer()
                                                                            .hover(|s| {
                                                                                s.bg(c(
                                                                                    ACCENT_RED_BG,
                                                                                ))
                                                                            })
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_2p5()
                                                                            .whitespace_nowrap()
                                                                            .text_xs()
                                                                            .text_color(c(
                                                                                ACCENT_RED,
                                                                            ))
                                                                            .on_click(
                                                                                move |_,
                                                                                      window,
                                                                                      cx| {
                                                                                    p5.update(
                                                                                        cx,
                                                                                        |st, cx| {
                                                                                            st.dismiss(window, cx);
                                                                                        },
                                                                                    );
                                                                                    if let Some(
                                                                                        app,
                                                                                    ) = a5.upgrade()
                                                                                    {
                                                                                        app.update(
                                                                                            cx,
                                                                                            |this,
                                                                                             cx| {
                                                                                                this.open_confirm_delete_session(
                                                                                                    s5.clone(),
                                                                                                    has_wt,
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        );
                                                                                    }
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::X,
                                                                                    13.0,
                                                                                )
                                                                                .text_color(c(
                                                                                    ACCENT_RED,
                                                                                )),
                                                                            )
                                                                            .child("删除会话"),
                                                                    )
                                                            }),
                                                        ),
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
                    .text_size(crate::theme::fs(10.0))
                    .text_color(c(TEXT_MUTED))
                    .child(if archived_total > 0 || self.show_archived_sessions {
                        div()
                            .id("sidebar-toggle-archived")
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(if self.show_archived_sessions {
                                c(BG_CARD)
                            } else {
                                c(BG_PANEL)
                            })
                            .hover(|s| s.bg(c(BG_HOVER)).text_color(c(TEXT_PRIMARY)))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(if self.show_archived_sessions {
                                c(TEXT_PRIMARY)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_archived_sessions = !this.show_archived_sessions;
                                cx.notify();
                            }))
                            .child(icon(IconName::Archive, 10.0).text_color(c(TEXT_MUTED)))
                            .child(format!("已归档 · {archived_total}"))
                            .into_any_element()
                    } else {
                        div().child("项目 → 会话").into_any_element()
                    }),
            )
    }
}
