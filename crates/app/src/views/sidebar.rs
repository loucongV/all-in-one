use std::rc::Rc;

use gpui::{
    Anchor, Context, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;

use super::workspace_sidebar::SidebarLayout;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_RED, BG_CARD, BG_HOVER, BORDER_SUBTLE, IconName, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, agent_icon, c, icon, status_color, tip,
};
use crate::ui::{
    BadgeTone, badge, ghost_pill_trigger, menu_danger_row, menu_divider, menu_item_row, menu_label,
    menu_panel, sidebar_selectable_row,
};

type DismissFn = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

#[derive(Debug, Clone)]
pub enum SidebarContextTarget {
    Project {
        project_id: String,
        root_path: String,
    },
    Session {
        session_id: String,
        has_wt: bool,
        is_pinned: bool,
        is_archived: bool,
    },
}

#[derive(Debug, Clone)]
pub struct SidebarContextMenu {
    pub target: SidebarContextTarget,
    pub position: Point<Pixels>,
}

impl AioApp {
    /// Unified 2-level collapsible workspace tree: Project (Workspace) -> Sessions.
    pub fn render_sidebar(
        &self,
        layout: SidebarLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let projects = self.service.list_projects();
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
            .child(self.render_agent_domain_nav(cx))
            .child(div().mx_3().my_1().h_px().bg(c(BORDER_SUBTLE)))
            .child(
                // Codex-style muted section header ("工作区") with right `+` action
                div()
                    .px_3()
                    .h(px(32.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_size(crate::theme::text_caption())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_MUTED))
                                    .child("工作区"),
                            )
                            .when(!projects.is_empty(), |d| {
                                d.child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(crate::theme::text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(format!("{}", projects.len())),
                                )
                            }),
                    )
                    .child(
                        ghost_pill_trigger("open-add-project-modal", false)
                            .w(px(24.0))
                            .h(px(24.0))
                            .justify_center()
                            .tooltip(tip("添加工作区"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_project_modal(window, cx);
                            }))
                            .child(icon(IconName::Plus, 14.0).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            .child(
                // Unified Project -> Sessions collapsible tree
                div()
                    .flex_1()
                    .id("workspace-tree-scroll")
                    .overflow_y_scroll()
                    .px_2p5()
                    .pt_0p5()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap_2p5()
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
                        let pid_ctx = proj.id.clone();
                        let proj_root_copy = proj.root_path.clone();
                        let proj_root_ctx = proj.root_path.clone();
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
                                    .h(px(30.0))
                                    .px_2()
                                    .rounded(px(crate::theme::RADIUS_MD))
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
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.selected_project_id = Some(pid_ctx.clone());
                                            this.sidebar_context_menu = Some(SidebarContextMenu {
                                                target: SidebarContextTarget::Project {
                                                    project_id: pid_ctx.clone(),
                                                    root_path: proj_root_ctx.clone(),
                                                },
                                                position: ev.position,
                                            });
                                            cx.notify();
                                        }),
                                    )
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
                                                icon(IconName::FolderGit2, 14.0).text_color(
                                                    if is_selected_proj {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(TEXT_MUTED)
                                                    },
                                                ),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(crate::theme::text_ui())
                                                    .font_weight(if is_selected_proj {
                                                        gpui::FontWeight::SEMIBOLD
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(if is_selected_proj {
                                                        c(TEXT_PRIMARY)
                                                    } else {
                                                        c(TEXT_SECONDARY)
                                                    })
                                                    .child(proj.name),
                                            ),
                                    )
                                    .child(
                                        // Right slot: quiet right-aligned session count at rest;
                                        // reveals '+' and '⋯' actions cleanly on hover.
                                        div()
                                            .relative()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .when(sess_count > 0, |d| {
                                                d.child(
                                                    div()
                                                        .pr_1()
                                                        .font_family("JetBrains Mono")
                                                        .text_size(crate::theme::text_micro())
                                                        .text_color(c(TEXT_MUTED))
                                                        .group_hover(proj_group.clone(), |s| {
                                                            s.opacity(0.0)
                                                        })
                                                        .child(format!("{sess_count}")),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .absolute()
                                                    .right_0()
                                                    .flex()
                                                    .items_center()
                                                    .gap_0p5()
                                                    .opacity(0.0)
                                                    .group_hover(proj_group, |s| s.opacity(1.0))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| {
                                                            cx.stop_propagation();
                                                        },
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "proj-new-{}",
                                                                proj.id
                                                            )))
                                                            .w(px(22.0))
                                                            .h(px(22.0))
                                                            .rounded(px(RADIUS_SM))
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
                                                                icon(IconName::Plus, 13.0)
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
                                                            Button::new(SharedString::from(
                                                                format!(
                                                                    "proj-more-btn-{}",
                                                                    proj.id
                                                                ),
                                                            ))
                                                            .ghost()
                                                            .xsmall()
                                                            .icon(IconName::Ellipsis)
                                                            .tooltip("更多操作"),
                                                        )
                                                        .content(move |_, _, cx| {
                                                            let pop = cx.entity();
                                                            let dismiss: DismissFn =
                                                                Rc::new(move |window, cx| {
                                                                    pop.update(cx, |st, cx| {
                                                                        st.dismiss(window, cx);
                                                                    });
                                                                });
                                                            build_project_menu_panel(
                                                                "pop",
                                                                pid_menu.clone(),
                                                                proj_root_copy.clone(),
                                                                app_for_menu.clone(),
                                                                dismiss,
                                                            )
                                                        }),
                                                    ),
                                            ),
                                    ),
                            )
                            .when(expanded, |d| {
                                d.child(
                                    // Cleanly indented sessions under this workspace (no stiff guide line next to floating cards)
                                    div()
                                        .pl_2p5()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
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
                                                    .text_size(crate::theme::text_caption())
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
                                            let sid_ctx = sess.id.clone();
                                            let pid_sess = sess.project_id.clone();
                                            let pid_sess_ctx = sess.project_id.clone();
                                            let has_wt = sess.worktree_branch.is_some();
                                            let is_pinned = sess.pinned;
                                            let is_archived = sess.archived;
                                            let app_sess = app_for_sess.clone();
                                            let wt_branch = sess.worktree_branch.clone();
                                            let show_live_dot = !matches!(
                                                sess.status,
                                                aio_workbench::SessionStatus::Idle
                                            );
                                            let sess_group =
                                                SharedString::from(format!("sess-row-{}", sess.id));

                                            sidebar_selectable_row(
                                                SharedString::from(format!(
                                                    "tree-sess-{}",
                                                    sess.id
                                                )),
                                                selected,
                                            )
                                                .group(sess_group.clone())
                                                .min_h(px(34.0))
                                                .pl_2()
                                                .pr(px(5.0))
                                                .py_1p5()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1p5()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_project_id =
                                                        Some(pid_sess.clone());
                                                    this.select_session(sid.clone(), cx);
                                                }))
                                                .on_mouse_down(
                                                    MouseButton::Right,
                                                    cx.listener(
                                                        move |this,
                                                              ev: &gpui::MouseDownEvent,
                                                              _,
                                                              cx| {
                                                            cx.stop_propagation();
                                                            this.selected_project_id =
                                                                Some(pid_sess_ctx.clone());
                                                            this.sidebar_context_menu =
                                                                Some(SidebarContextMenu {
                                                                    target:
                                                                        SidebarContextTarget::Session {
                                                                            session_id: sid_ctx
                                                                                .clone(),
                                                                            has_wt,
                                                                            is_pinned,
                                                                            is_archived,
                                                                        },
                                                                    position: ev.position,
                                                                });
                                                            cx.notify();
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .items_center()
                                                        .gap_2()
                                                        .child(
                                                            // Clean Agent icon; status dot illuminates only on active/attention states
                                                            div()
                                                                .relative()
                                                                .w(px(16.0))
                                                                .h(px(16.0))
                                                                .flex_shrink_0()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(agent_icon(
                                                                    sess.agent_kind,
                                                                    16.0,
                                                                ))
                                                                .when(show_live_dot, |d| {
                                                                    d.child(
                                                                        div()
                                                                            .absolute()
                                                                            .bottom(px(-1.0))
                                                                            .right(px(-1.0))
                                                                            .w(px(6.0))
                                                                            .h(px(6.0))
                                                                            .rounded_full()
                                                                            .bg(status_color(
                                                                                sess.status,
                                                                            )),
                                                                    )
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .flex()
                                                                .flex_col()
                                                                .gap(px(1.5))
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_1()
                                                                        .min_w_0()
                                                                        .when(is_pinned, |d| {
                                                                            d.child(
                                                                                icon(
                                                                                    IconName::Pin,
                                                                                    12.0,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                )),
                                                                            )
                                                                        })
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .truncate()
                                                                                .text_size(
                                                                                    crate::theme::text_ui(
                                                                                    ),
                                                                                )
                                                                                .font_weight(
                                                                                    if selected {
                                                                                        gpui::FontWeight::SEMIBOLD
                                                                                    } else {
                                                                                        gpui::FontWeight::NORMAL
                                                                                    },
                                                                                )
                                                                                .text_color(
                                                                                    if is_archived {
                                                                                        c(TEXT_MUTED)
                                                                                    } else if selected
                                                                                    {
                                                                                        c(TEXT_PRIMARY)
                                                                                    } else {
                                                                                        c(TEXT_SECONDARY)
                                                                                    },
                                                                                )
                                                                                .child(sess.title),
                                                                        )
                                                                        .when(is_archived, |d| {
                                                                            d.child(
                                                                                div()
                                                                                    .flex_shrink_0()
                                                                                    .text_size(
                                                                                        crate::theme::text_micro(
                                                                                        ),
                                                                                    )
                                                                                    .text_color(c(
                                                                                        TEXT_MUTED,
                                                                                    ))
                                                                                    .child("已归档"),
                                                                            )
                                                                        }),
                                                                )
                                                                .when_some(wt_branch, |d, br| {
                                                                    let br_tip = br.clone();
                                                                    let wt_id = SharedString::from(
                                                                        format!(
                                                                            "tree-sess-wt-{}",
                                                                            sess.id
                                                                        ),
                                                                    );
                                                                    d.child(
                                                                        div()
                                                                            .id(wt_id)
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_1()
                                                                            .font_family(
                                                                                "JetBrains Mono",
                                                                            )
                                                                            .text_size(
                                                                                crate::theme::text_caption(
                                                                                ),
                                                                            )
                                                                            .text_color(c(
                                                                                TEXT_MUTED,
                                                                            ))
                                                                            .tooltip(
                                                                                move |window, cx| {
                                                                                    Tooltip::new(
                                                                                        format!(
                                                                                            "Worktree 分支：{br_tip}"
                                                                                        ),
                                                                                    )
                                                                                    .build(
                                                                                        window, cx,
                                                                                    )
                                                                                },
                                                                            )
                                                                            .child(
                                                                                icon(
                                                                                    IconName::GitBranch,
                                                                                    12.0,
                                                                                )
                                                                                .flex_shrink_0()
                                                                                .text_color(c(
                                                                                    TEXT_MUTED,
                                                                                )),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .min_w_0()
                                                                                    .truncate()
                                                                                    .child(br),
                                                                            ),
                                                                    )
                                                                }),
                                                        ),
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
                                                                let dismiss: DismissFn =
                                                                    Rc::new(move |window, cx| {
                                                                        pop.update(cx, |st, cx| {
                                                                            st.dismiss(window, cx);
                                                                        });
                                                                    });
                                                                build_session_menu_panel(
                                                                    "sp",
                                                                    sid_menu.clone(),
                                                                    has_wt,
                                                                    is_pinned,
                                                                    is_archived,
                                                                    app_sess.clone(),
                                                                    dismiss,
                                                                )
                                                            }),
                                                        ),
                                                )
                                        })),
                                )
                            })
                    })),
            )
            .when(archived_total > 0 || self.show_archived_sessions, |panel| {
                panel.child(
                    div()
                        .px_2p5()
                        .py_1()
                        .flex()
                        .items_center()
                        .child(
                            ghost_pill_trigger("sidebar-toggle-archived", self.show_archived_sessions)
                                .h(px(24.0))
                                .px_2()
                                .text_size(crate::theme::text_caption())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_archived_sessions = !this.show_archived_sessions;
                                    cx.notify();
                                }))
                                .child(icon(IconName::Archive, 12.0).text_color(c(TEXT_MUTED)))
                                .child(format!("已归档 · {archived_total}")),
                        ),
                )
            })
            .child(self.render_sidebar_settings_footer(cx))
    }

    pub fn render_sidebar_context_menu(
        &self,
        menu: SidebarContextMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let weak_app = cx.entity().downgrade();
        let weak_dismiss = weak_app.clone();
        let dismiss: DismissFn = Rc::new(move |_window, cx| {
            let _ = weak_dismiss.update(cx, |this, cx| {
                this.sidebar_context_menu = None;
                cx.notify();
            });
        });

        let panel = match menu.target {
            SidebarContextTarget::Project {
                project_id,
                root_path,
            } => build_project_menu_panel("ctx-proj", project_id, root_path, weak_app, dismiss),
            SidebarContextTarget::Session {
                session_id,
                has_wt,
                is_pinned,
                is_archived,
            } => build_session_menu_panel(
                "ctx-sess",
                session_id,
                has_wt,
                is_pinned,
                is_archived,
                weak_app,
                dismiss,
            ),
        };

        deferred(
            div()
                .id("sidebar-ctx-layer")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.sidebar_context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.sidebar_context_menu = None;
                        cx.notify();
                    }),
                )
                .child(
                    anchored()
                        .position(menu.position)
                        .snap_to_window_with_margin(px(8.0))
                        .child(
                            div()
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                                .child(panel),
                        ),
                ),
        )
        .with_priority(1)
    }
}

fn build_project_menu_panel(
    prefix: &'static str,
    pid: String,
    root_path: String,
    weak_app: WeakEntity<AioApp>,
    dismiss: DismissFn,
) -> gpui::Div {
    let d1 = dismiss.clone();
    let d_code = dismiss.clone();
    let d2 = dismiss.clone();
    let d3 = dismiss.clone();
    let d4 = dismiss.clone();
    let d5 = dismiss;
    let a1 = weak_app.clone();
    let a_code = weak_app.clone();
    let a2 = weak_app.clone();
    let a3 = weak_app.clone();
    let a4 = weak_app.clone();
    let a5 = weak_app;
    let p1 = pid.clone();
    let p_code = pid.clone();
    let p2 = pid.clone();
    let p3 = pid.clone();
    let p4 = pid.clone();
    let p5 = pid;

    menu_panel()
        .min_w(px(216.0))
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-new-{p1}")), false)
                .on_click(move |_, window, cx| {
                    d1(window, cx);
                    if let Some(app) = a1.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_new_session_modal(p1.clone(), window, cx);
                        });
                    }
                })
                .child(menu_label(IconName::Plus, TEXT_SECONDARY, "新建会话")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-code-{p_code}")), false)
                .on_click(move |_, window, cx| {
                    d_code(window, cx);
                    if let Some(app) = a_code.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_project_in_code(&p_code, window, cx);
                        });
                    }
                })
                .child(menu_label(IconName::FolderOpen, TEXT_SECONDARY, "打开工作区")),
        )
        .child(menu_divider())
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-imp-{p2}")), false)
                .on_click(move |_, window, cx| {
                    d2(window, cx);
                    if let Some(app) = a2.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_import_native_modal(p2.clone(), cx);
                        });
                    }
                })
                .child(menu_label(IconName::Download, TEXT_SECONDARY, "导入历史对话")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-ren-{p3}")), false)
                .on_click(move |_, window, cx| {
                    d3(window, cx);
                    if let Some(app) = a3.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_rename_project_modal(p3.clone(), window, cx);
                        });
                    }
                })
                .child(menu_label(IconName::Pencil, TEXT_SECONDARY, "重命名项目")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-copy-{p4}")), false)
                .on_click(move |_, window, cx| {
                    d4(window, cx);
                    if let Some(app) = a4.upgrade() {
                        app.update(cx, |this, cx| {
                            this.copy_text_with_feedback(
                                format!("proj-{p4}"),
                                root_path.clone(),
                                Some("已复制项目路径"),
                                cx,
                            );
                        });
                    }
                })
                .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制目录路径")),
        )
        .child(menu_divider())
        .child(
            menu_danger_row(SharedString::from(format!("{prefix}-del-{p5}")))
                .on_click(move |_, window, cx| {
                    d5(window, cx);
                    if let Some(app) = a5.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_confirm_delete_project(p5.clone(), cx);
                        });
                    }
                })
                .child(menu_label(IconName::X, ACCENT_RED, "移除项目")),
        )
}

fn build_session_menu_panel(
    prefix: &'static str,
    sid: String,
    has_wt: bool,
    is_pinned: bool,
    is_archived: bool,
    weak_app: WeakEntity<AioApp>,
    dismiss: DismissFn,
) -> gpui::Div {
    let d0 = dismiss.clone();
    let d1 = dismiss.clone();
    let d2 = dismiss.clone();
    let d3 = dismiss.clone();
    let d4 = dismiss.clone();
    let d5 = dismiss;
    let a0 = weak_app.clone();
    let a1 = weak_app.clone();
    let a2 = weak_app.clone();
    let a3 = weak_app.clone();
    let a4 = weak_app.clone();
    let a5 = weak_app;
    let s0 = sid.clone();
    let s1 = sid.clone();
    let s2 = sid.clone();
    let s3 = sid.clone();
    let s4 = sid.clone();
    let s5 = sid;

    menu_panel()
        .min_w(px(216.0))
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-code-{s0}")), false)
                .on_click(move |_, window, cx| {
                    d0(window, cx);
                    if let Some(app) = a0.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_session_in_code(&s0, None, window, cx);
                        });
                    }
                })
                .child(menu_label(IconName::FolderOpen, TEXT_SECONDARY, "打开工作区"))
                .when(has_wt, |d| d.child(badge("Worktree", BadgeTone::Amber))),
        )
        .child(menu_divider())
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-ren-{s1}")), false)
                .on_click(move |_, window, cx| {
                    d1(window, cx);
                    if let Some(app) = a1.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_rename_session_modal(s1.clone(), window, cx);
                        });
                    }
                })
                .child(menu_label(IconName::Pencil, TEXT_SECONDARY, "重命名")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-pin-{s2}")), false)
                .on_click(move |_, window, cx| {
                    d2(window, cx);
                    if let Some(app) = a2.upgrade() {
                        app.update(cx, |this, cx| {
                            this.toggle_pin_session(s2.clone(), cx);
                        });
                    }
                })
                .child(menu_label(
                    IconName::Pin,
                    TEXT_SECONDARY,
                    if is_pinned { "取消置顶" } else { "置顶会话" },
                )),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-arch-{s3}")), false)
                .on_click(move |_, window, cx| {
                    d3(window, cx);
                    if let Some(app) = a3.upgrade() {
                        app.update(cx, |this, cx| {
                            this.toggle_archive_session(s3.clone(), cx);
                        });
                    }
                })
                .child(menu_label(
                    if is_archived {
                        IconName::ArchiveRestore
                    } else {
                        IconName::Archive
                    },
                    TEXT_SECONDARY,
                    if is_archived { "取消归档" } else { "归档会话" },
                )),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-exp-{s4}")), false)
                .on_click(move |_, window, cx| {
                    d4(window, cx);
                    if let Some(app) = a4.upgrade() {
                        app.update(cx, |this, cx| {
                            this.export_session(s4.clone(), cx);
                        });
                    }
                })
                .child(menu_label(
                    IconName::FileDown,
                    TEXT_SECONDARY,
                    "导出 Markdown",
                )),
        )
        .child(menu_divider())
        .child(
            menu_danger_row(SharedString::from(format!("{prefix}-del-{s5}")))
                .on_click(move |_, window, cx| {
                    d5(window, cx);
                    if let Some(app) = a5.upgrade() {
                        app.update(cx, |this, cx| {
                            this.open_confirm_delete_session(s5.clone(), has_wt, cx);
                        });
                    }
                })
                .child(menu_label(IconName::X, ACCENT_RED, "删除会话")),
        )
}
