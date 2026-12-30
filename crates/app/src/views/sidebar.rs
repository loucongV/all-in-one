use std::rc::Rc;

use gpui::{
    Anchor, AppContext as _, Context, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, WeakEntity, Window, anchored,
    deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::popover::Popover;
use gpui_component::tooltip::Tooltip;

use super::workspace_sidebar::SidebarLayout;
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_RED, BG_CARD, BG_CONTROL_HOVER, BG_FLOAT, BG_HOVER,
    BG_INPUT, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, agent_icon, c, icon, status_color, tip,
};
use crate::ui::{
    BadgeTone, badge, control_inset_shadow, count_pill, ghost_pill_trigger, menu_danger_row,
    menu_divider, menu_item_row, menu_label, menu_panel, popover_shadow, search_filter_input,
    sidebar_selectable_row,
};

type DismissFn = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

/// Floating drag preview shown while reordering projects in the workspace sidebar.
#[derive(Clone)]
struct DraggedProject {
    project_id: String,
    name: String,
    source_index: usize,
}

impl gpui::Render for DraggedProject {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(240.0))
            .px_2p5()
            .py_1()
            .rounded(px(RADIUS_MD))
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(ACCENT_BLUE))
            .shadow(popover_shadow())
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                icon(IconName::FolderGit2, 12.5)
                    .flex_shrink_0()
                    .text_color(c(TEXT_SECONDARY)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(crate::theme::text_caption())
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(self.name.clone()),
            )
    }
}

#[derive(Debug, Clone)]
pub struct ProjectMenuTarget {
    pub project_id: String,
    pub root_path: String,
    pub default_workflow_id: Option<String>,
    pub available_workflows: Vec<(String, String)>,
    pub can_move_top: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

#[derive(Debug, Clone)]
pub struct SessionMenuTarget {
    pub session_id: String,
    pub has_wt: bool,
    pub is_pinned: bool,
    pub is_archived: bool,
}

#[derive(Debug, Clone)]
pub enum SidebarContextTarget {
    Project(ProjectMenuTarget),
    Session(SessionMenuTarget),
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
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let projects = self.service.list_projects();
        let (archived_total, mut sessions_by_project) =
            self.service.sidebar_sessions_grouped(self.show_archived_sessions);
        let filter_query = self
            .sidebar_filter_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let is_filtering = !filter_query.is_empty();
        let total_projects = projects.len();
        let filtered_projects: Vec<_> = if is_filtering {
            projects
                .into_iter()
                .filter(|proj| {
                    let proj_match = proj.name.to_lowercase().contains(&filter_query);
                    let any_sess_match = sessions_by_project
                        .get(&proj.id)
                        .is_some_and(|list| {
                            list.iter().any(|s| {
                                s.title.to_lowercase().contains(&filter_query)
                                    || s.worktree_branch
                                        .as_deref()
                                        .is_some_and(|b| b.to_lowercase().contains(&filter_query))
                            })
                        });
                    proj_match || any_sess_match
                })
                .collect()
        } else {
            projects
        };
        let visible_projects_count = filtered_projects.len();
        let weak_app = cx.entity().downgrade();

        layout
            .panel()
            .overflow_hidden()
            .child(
                // Row 1: Filter bar + Add Project trigger cleanly inset inside the rounded left island.
                div()
                    .px_3()
                    .pt_3()
                    .pb_2p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().flex_1().min_w_0().child(search_filter_input(
                        "sidebar-filter-frame",
                        "sidebar-filter-clear",
                        &self.sidebar_filter_input,
                        window,
                        cx,
                    )))
                    .child(
                        div()
                            .id("open-add-project-modal")
                            .w(px(32.0))
                            .h(px(32.0))
                            .flex_shrink_0()
                            .rounded(px(RADIUS_MD))
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .shadow(control_inset_shadow())
                            .cursor_pointer()
                            .hover(|s| {
                                s.bg(c(BG_CONTROL_HOVER))
                                    .border_color(c(BORDER_STRONG))
                                    .text_color(c(TEXT_PRIMARY))
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("添加项目"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_add_project_modal(window, cx);
                            }))
                            .child(icon(IconName::Plus, 14.0).text_color(c(TEXT_SECONDARY))),
                    ),
            )
            .child(
                // Row 2: Quiet section heading (`Workspace Explorer` rhythm)
                div()
                    .px_3()
                    .pb_1p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(crate::theme::text_caption())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(c(TEXT_MUTED))
                            .child("工作区"),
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
                    .gap_1()
                    .when(total_projects == 0, |d| {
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
                                        .text_size(crate::theme::text_caption()).line_height(crate::theme::lh_caption())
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
                    .children(filtered_projects.into_iter().enumerate().map(|(row_idx, proj)| {
                        let pid = proj.id.clone();
                        let pid_new = proj.id.clone();
                        let pid_drag = proj.id.clone();
                        let pid_drag_over = proj.id.clone();
                        let pid_drop = proj.id.clone();
                        let proj_name_drag = proj.name.clone();
                        let pid_empty_new = proj.id.clone();
                        let can_drag = !is_filtering && visible_projects_count > 1;
                        let available_workflows: Vec<(String, String)> = self
                            .service
                            .list_workflows_for_project(Some(&proj.id))
                            .into_iter()
                            .map(|w| (w.meta.id, w.meta.name))
                            .collect();
                        let menu_target = ProjectMenuTarget {
                            project_id: proj.id.clone(),
                            root_path: proj.root_path.clone(),
                            default_workflow_id: proj.default_workflow_id.clone(),
                            available_workflows,
                            can_move_top: !is_filtering && row_idx > 1,
                            can_move_up: !is_filtering && row_idx > 0,
                            can_move_down: !is_filtering && row_idx + 1 < visible_projects_count,
                        };
                        let menu_target_ctx = menu_target.clone();
                        let app_for_menu = weak_app.clone();
                        let app_for_sess = weak_app.clone();
                        let expanded = is_filtering || self.expanded_projects.contains(&proj.id);
                        let is_selected_proj =
                            self.selected_project_id.as_deref() == Some(&proj.id);
                        let proj_name_matches =
                            is_filtering && proj.name.to_lowercase().contains(&filter_query);
                        let raw_sessions = sessions_by_project.remove(&proj.id).unwrap_or_default();
                        let project_roles: std::collections::HashMap<String, aio_workbench::RoleDefinition> =
                            self.service
                                .list_roles_for_project(Some(&proj.id))
                                .into_iter()
                                .map(|r| (r.meta.id.clone(), r))
                                .collect();
                        let mut sub_sessions_by_parent: std::collections::HashMap<
                            String,
                            Vec<aio_workbench::SessionRecord>,
                        > = std::collections::HashMap::new();
                        let mut top_sessions: Vec<aio_workbench::SessionRecord> = Vec::new();
                        for s in raw_sessions {
                            if let Some(parent_id) = s.parent_iteration_session_id.clone() {
                                sub_sessions_by_parent
                                    .entry(parent_id)
                                    .or_default()
                                    .push(s);
                            } else {
                                top_sessions.push(s);
                            }
                        }
                        // Ensure orphan sub-sessions (whose parent was archived or deleted) stay visible.
                        let top_ids: std::collections::HashSet<String> =
                            top_sessions.iter().map(|s| s.id.clone()).collect();
                        let orphan_parents: Vec<String> = sub_sessions_by_parent
                            .keys()
                            .filter(|pid| !top_ids.contains(*pid))
                            .cloned()
                            .collect();
                        for pid in orphan_parents {
                            if let Some(orphans) = sub_sessions_by_parent.remove(&pid) {
                                top_sessions.extend(orphans);
                            }
                        }
                        let sessions: Vec<_> = if is_filtering && !proj_name_matches {
                            top_sessions
                                .into_iter()
                                .filter(|s| {
                                    let self_match = s.title.to_lowercase().contains(&filter_query)
                                        || s.worktree_branch.as_deref().is_some_and(|b| {
                                            b.to_lowercase().contains(&filter_query)
                                        });
                                    let child_match = sub_sessions_by_parent
                                        .get(&s.id)
                                        .is_some_and(|children| {
                                            children.iter().any(|c| {
                                                c.title.to_lowercase().contains(&filter_query)
                                            })
                                        });
                                    self_match || child_match
                                })
                                .collect()
                        } else {
                            top_sessions
                        };
                        let sess_count = sessions.len();

                        let proj_group = SharedString::from(format!("proj-row-{}", proj.id));
                        div()
                            .id(SharedString::from(format!("tree-proj-group-{}", proj.id)))
                            .py(px(2.0))
                            .rounded(px(RADIUS_SM))
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .when(can_drag, |group| {
                                group
                                    .drag_over::<DraggedProject>(move |style, drag, _, _| {
                                        if drag.project_id != pid_drag_over {
                                            let base = style
                                                .border_color(c(ACCENT_BLUE))
                                                .bg(c(ACCENT_BLUE_BG));
                                            // Swap 2px padding for 2px drop border so height never shifts.
                                            if drag.source_index > row_idx {
                                                base.pt_0().border_t_2()
                                            } else {
                                                base.pb_0().border_b_2()
                                            }
                                        } else {
                                            style
                                        }
                                    })
                                    .on_drop(cx.listener(
                                        move |this, drag: &DraggedProject, _, cx| {
                                            if drag.project_id != pid_drop {
                                                this.reorder_project(
                                                    drag.project_id.clone(),
                                                    pid_drop.clone(),
                                                    cx,
                                                );
                                            }
                                        },
                                    ))
                            })
                            .child(
                                // Quiet project group header (stays subordinate to sessions below)
                                div()
                                    .id(SharedString::from(format!("tree-proj-{}", proj.id)))
                                    .group(proj_group.clone())
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_1()
                                    .when(can_drag, |row| {
                                        row.on_drag(
                                            DraggedProject {
                                                project_id: pid_drag,
                                                name: proj_name_drag,
                                                source_index: row_idx,
                                            },
                                            |drag, _, _, cx| cx.new(|_| drag.clone()),
                                        )
                                    })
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
                                            this.selected_project_id =
                                                Some(menu_target_ctx.project_id.clone());
                                            this.sidebar_context_menu = Some(SidebarContextMenu {
                                                target: SidebarContextTarget::Project(
                                                    menu_target_ctx.clone(),
                                                ),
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
                                                    11.0,
                                                )
                                                .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                icon(IconName::FolderGit2, 12.5)
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(crate::theme::text_caption())
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(if is_selected_proj {
                                                        c(TEXT_SECONDARY)
                                                    } else {
                                                        c(TEXT_MUTED)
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
                                                    count_pill(sess_count, is_selected_proj)
                                                        .group_hover(proj_group.clone(), |s| {
                                                            s.opacity(0.0)
                                                        }),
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
                                                                menu_target.clone(),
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
                                    // Cleanly indented compact sessions matching Aether ADE nav rhythm
                                    div()
                                        .pl_2()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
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
                                            let sid_toggle = sess.id.clone();
                                            let pid_sess = sess.project_id.clone();
                                            let pid_sess_ctx = sess.project_id.clone();
                                            let is_pinned = sess.pinned;
                                            let is_archived = sess.archived;
                                            let sess_menu_target = SessionMenuTarget {
                                                session_id: sess.id.clone(),
                                                has_wt: sess.worktree_branch.is_some(),
                                                is_pinned,
                                                is_archived,
                                            };
                                            let sess_menu_target_ctx = sess_menu_target.clone();
                                            let app_sess = app_for_sess.clone();
                                            let wt_branch = sess.worktree_branch.clone();
                                            let role_tag = sess.role_id.as_deref().and_then(|rid| {
                                                project_roles.get(rid).map(|r| {
                                                    (
                                                        r.meta.name.clone(),
                                                        crate::views::settings::roles::role_badge_tone(
                                                            r.meta.color,
                                                        ),
                                                    )
                                                })
                                            });
                                            let iter_state = self.service.get_iteration(&sess.id);
                                            let iter_badge = iter_state.as_ref().map(|it| {
                                                let r_prefix = if it.round > 1 {
                                                    format!("R{} · ", it.round)
                                                } else {
                                                    String::new()
                                                };
                                                match it.status {
                                                    aio_workbench::IterationStatus::WaitingGate => {
                                                        (format!("{r_prefix}待确认"), BadgeTone::Amber)
                                                    }
                                                    aio_workbench::IterationStatus::Completed => {
                                                        (
                                                            if it.loop_enabled {
                                                                format!("{r_prefix}本轮完成")
                                                            } else {
                                                                format!("{r_prefix}已完成")
                                                            },
                                                            BadgeTone::Green,
                                                        )
                                                    }
                                                    aio_workbench::IterationStatus::Paused => {
                                                        (format!("{r_prefix}已暂停"), BadgeTone::Neutral)
                                                    }
                                                    aio_workbench::IterationStatus::Active => (
                                                        format!(
                                                            "{r_prefix}{}/{}",
                                                            (it.active_stage_index + 1)
                                                                .min(it.stages.len().max(1)),
                                                            it.stages.len()
                                                        ),
                                                        BadgeTone::Blue,
                                                    ),
                                                }
                                            });
                                            let sub_sessions = sub_sessions_by_parent
                                                .remove(&sess.id)
                                                .unwrap_or_default();
                                            let has_subs = !sub_sessions.is_empty();
                                            let subs_expanded = has_subs
                                                && (is_filtering
                                                    || !self
                                                        .collapsed_iteration_parents
                                                        .contains(&sess.id));
                                            let show_live_dot = !matches!(
                                                sess.status,
                                                aio_workbench::SessionStatus::Idle
                                            );
                                            let sess_group =
                                                SharedString::from(format!("sess-row-{}", sess.id));

                                            let parent_row = sidebar_selectable_row(
                                                SharedString::from(format!(
                                                    "tree-sess-{}",
                                                    sess.id
                                                )),
                                                selected,
                                            )
                                                .group(sess_group.clone())
                                                .min_h(px(34.0))
                                                .pl_3()
                                                .pr_2()
                                                .py_1p5()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_1p5()
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    this.selected_project_id =
                                                        Some(pid_sess.clone());
                                                    this.select_session(sid.clone(), cx);
                                                    this.flush_pending_main_composer_text(window, cx);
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
                                                                        SidebarContextTarget::Session(
                                                                            sess_menu_target_ctx
                                                                                .clone(),
                                                                        ),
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
                                                        .when(has_subs, |row| {
                                                            row.child(
                                                                div()
                                                                    .id(SharedString::from(
                                                                        format!(
                                                                            "iter-fold-{sid_toggle}"
                                                                        ),
                                                                    ))
                                                                    .w(px(14.0))
                                                                    .h(px(14.0))
                                                                    .flex_shrink_0()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .rounded_sm()
                                                                    .hover(|s| s.bg(c(BG_CARD)))
                                                                    .on_mouse_down(
                                                                        MouseButton::Left,
                                                                        |_, _, cx| {
                                                                            cx.stop_propagation();
                                                                        },
                                                                    )
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            cx.stop_propagation();
                                                                            if !this
                                                                                .collapsed_iteration_parents
                                                                                .remove(&sid_toggle)
                                                                            {
                                                                                this.collapsed_iteration_parents
                                                                                    .insert(
                                                                                        sid_toggle
                                                                                            .clone(),
                                                                                    );
                                                                            }
                                                                            cx.notify();
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        icon(
                                                                            if subs_expanded {
                                                                                IconName::ChevronDown
                                                                            } else {
                                                                                IconName::ChevronRight
                                                                            },
                                                                            11.0,
                                                                        )
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    ),
                                                            )
                                                        })
                                                        .child(
                                                            // Compact 14px Agent icon matching Aether ADE explorer icon scale
                                                            div()
                                                                .relative()
                                                                .w(px(14.0))
                                                                .h(px(14.0))
                                                                .flex_shrink_0()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .child(agent_icon(
                                                                    sess.agent_kind,
                                                                    14.0,
                                                                ))
                                                                .when(show_live_dot, |d| {
                                                                    d.child(
                                                                        div()
                                                                            .absolute()
                                                                            .bottom(px(-1.0))
                                                                            .right(px(-1.0))
                                                                            .w(px(5.5))
                                                                            .h(px(5.5))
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
                                                                .gap(px(1.0))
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
                                                                                    11.0,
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
                                                                                    crate::theme::text_nav(
                                                                                    ),
                                                                                )
                                                                                .line_height(
                                                                                    crate::theme::lh_nav(
                                                                                    ),
                                                                                )
                                                                                .font_weight(
                                                                                    if selected {
                                                                                        gpui::FontWeight::MEDIUM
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
                                                                        })
                                                                        .when_some(iter_badge, |d, (lbl, tone)| {
                                                                            d.child(badge(lbl, tone))
                                                                        })
                                                                        .when_some(role_tag, |d, (lbl, tone)| {
                                                                            d.child(badge(lbl, tone))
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
                                                                                crate::theme::text_micro(
                                                                                ),
                                                                            )
                                                                            .line_height(
                                                                                crate::theme::lh_micro(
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
                                                                                    10.5,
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
                                                                    sess_menu_target.clone(),
                                                                    app_sess.clone(),
                                                                    dismiss,
                                                                )
                                                            }),
                                                        ),
                                                );

                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.0))
                                                .child(parent_row)
                                                .when(subs_expanded, |col| {
                                                    col.child(
                                                        div()
                                                            .pl_4()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(1.0))
                                                            .children(sub_sessions.into_iter().map(
                                                                |sub| {
                                                                    let sub_selected = self
                                                                        .selected_session_id
                                                                        .as_deref()
                                                                        == Some(&sub.id);
                                                                    let sub_id = sub.id.clone();
                                                                    let sub_pid =
                                                                        sub.project_id.clone();
                                                                    let sub_live = !matches!(
                                                                        sub.status,
                                                                        aio_workbench::SessionStatus::Idle
                                                                    );
                                                                    let sub_role_dot = sub
                                                                        .role_id
                                                                        .as_deref()
                                                                        .and_then(|rid| {
                                                                            project_roles.get(rid)
                                                                        })
                                                                        .map(|r| {
                                                                            crate::views::settings::roles::role_color_token(
                                                                                r.meta.color,
                                                                            )
                                                                        })
                                                                        .unwrap_or(TEXT_MUTED);
                                                                    sidebar_selectable_row(
                                                                        SharedString::from(format!(
                                                                            "tree-sub-sess-{}",
                                                                            sub.id
                                                                        )),
                                                                        sub_selected,
                                                                    )
                                                                    .min_h(px(28.0))
                                                                    .px_2()
                                                                    .py_1()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1p5()
                                                                    .on_click(cx.listener(
                                                                        move |this, _, window, cx| {
                                                                            this.selected_project_id =
                                                                                Some(sub_pid.clone());
                                                                            this.select_session(
                                                                                sub_id.clone(),
                                                                                cx,
                                                                            );
                                                                            this.flush_pending_main_composer_text(
                                                                                window, cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .child(
                                                                        icon(
                                                                            IconName::CornerDownRight,
                                                                            11.0,
                                                                        )
                                                                        .flex_shrink_0()
                                                                        .text_color(c(TEXT_MUTED)),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .size(px(6.5))
                                                                            .rounded_full()
                                                                            .flex_shrink_0()
                                                                            .bg(if sub_live {
                                                                                status_color(
                                                                                    sub.status,
                                                                                )
                                                                            } else {
                                                                                c(sub_role_dot)
                                                                            }),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .truncate()
                                                                            .text_size(
                                                                                crate::theme::text_caption(),
                                                                            )
                                                                            .text_color(c(
                                                                                if sub_selected {
                                                                                    TEXT_PRIMARY
                                                                                } else {
                                                                                    TEXT_SECONDARY
                                                                                },
                                                                            ))
                                                                            .child(sub.title),
                                                                    )
                                                                },
                                                            )),
                                                    )
                                                })
                                        })),
                                )
                            })
                    })),
            )
            .when(archived_total > 0 || self.show_archived_sessions, |panel| {
                panel.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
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
                                .child("已归档")
                                .when(archived_total > 0, |d| {
                                    d.child(count_pill(archived_total, self.show_archived_sessions))
                                }),
                        ),
                )
            })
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
            SidebarContextTarget::Project(target) => {
                build_project_menu_panel("ctx-proj", target, weak_app, dismiss)
            }
            SidebarContextTarget::Session(target) => {
                build_session_menu_panel("ctx-sess", target, weak_app, dismiss)
            }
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

fn menu_action_handler(
    weak_app: &WeakEntity<AioApp>,
    dismiss: &DismissFn,
    action: impl Fn(&mut AioApp, &mut Window, &mut Context<AioApp>) + 'static,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static {
    let weak_app = weak_app.clone();
    let dismiss = dismiss.clone();
    move |_, window, cx| {
        dismiss(window, cx);
        if let Some(app) = weak_app.upgrade() {
            app.update(cx, |this, cx| action(this, window, cx));
        }
    }
}

fn build_project_menu_panel(
    prefix: &'static str,
    target: ProjectMenuTarget,
    weak_app: WeakEntity<AioApp>,
    dismiss: DismissFn,
) -> gpui::Div {
    let pid = target.project_id;
    let root_path = target.root_path;
    let default_wf = target.default_workflow_id;
    let workflows = target.available_workflows;

    let mut panel = menu_panel()
        .min_w(px(232.0))
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-new-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, window, cx| {
                        this.open_new_session_modal(pid.clone(), window, cx);
                    }
                }))
                .child(menu_label(IconName::Plus, TEXT_SECONDARY, "新建会话")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-code-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, window, cx| {
                        this.open_project_in_code(&pid, window, cx);
                    }
                }))
                .child(menu_label(IconName::FolderOpen, TEXT_SECONDARY, "打开工作区")),
        )
        .child(menu_divider())
        .child(crate::ui::menu_section_header("默认流程", None))
        .child(
            menu_item_row(
                SharedString::from(format!("{prefix}-wf-none-{pid}")),
                default_wf.is_none(),
            )
            .justify_between()
            .on_click(menu_action_handler(&weak_app, &dismiss, {
                let pid = pid.clone();
                move |this, _, cx| {
                    this.set_project_default_workflow_ui(pid.clone(), None, cx);
                }
            }))
            .child(menu_label(IconName::Circle, TEXT_MUTED, "无（轻量会话）"))
            .when(default_wf.is_none(), |r| {
                r.child(icon(IconName::Check, 12.0).text_color(c(ACCENT_BLUE)))
            }),
        );

    for (wf_id, wf_name) in workflows {
        let active = default_wf.as_deref() == Some(wf_id.as_str());
        let pid_c = pid.clone();
        let wf_c = wf_id.clone();
        panel = panel.child(
            menu_item_row(
                SharedString::from(format!("{prefix}-wf-{wf_id}-{pid}")),
                active,
            )
            .justify_between()
            .on_click(menu_action_handler(&weak_app, &dismiss, move |this, _, cx| {
                this.set_project_default_workflow_ui(pid_c.clone(), Some(wf_c.clone()), cx);
            }))
            .child(menu_label(
                IconName::ListTree,
                if active { ACCENT_BLUE } else { TEXT_SECONDARY },
                wf_name,
            ))
            .when(active, |r| {
                r.child(icon(IconName::Check, 12.0).text_color(c(ACCENT_BLUE)))
            }),
        );
    }

    panel
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-wf-manage-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, _, cx| {
                        this.open_workflows_settings(Some(pid.clone()), cx);
                    }
                }))
                .child(menu_label(IconName::Settings, TEXT_MUTED, "管理流程与角色…")),
        )
        .child(menu_divider())
        .when(target.can_move_up, |panel| {
            panel.child(
                menu_item_row(SharedString::from(format!("{prefix}-up-{pid}")), false)
                    .on_click(menu_action_handler(&weak_app, &dismiss, {
                        let pid = pid.clone();
                        move |this, _, cx| {
                            this.move_project(pid.clone(), true, cx);
                        }
                    }))
                    .child(menu_label(IconName::ArrowUp, TEXT_SECONDARY, "上移")),
            )
        })
        .when(target.can_move_down, |panel| {
            panel.child(
                menu_item_row(SharedString::from(format!("{prefix}-down-{pid}")), false)
                    .on_click(menu_action_handler(&weak_app, &dismiss, {
                        let pid = pid.clone();
                        move |this, _, cx| {
                            this.move_project(pid.clone(), false, cx);
                        }
                    }))
                    .child(menu_label(IconName::ArrowDown, TEXT_SECONDARY, "下移")),
            )
        })
        .when(target.can_move_top, |panel| {
            panel.child(
                menu_item_row(SharedString::from(format!("{prefix}-top-{pid}")), false)
                    .on_click(menu_action_handler(&weak_app, &dismiss, {
                        let pid = pid.clone();
                        move |this, _, cx| {
                            this.move_project_to_top(pid.clone(), cx);
                        }
                    }))
                    .child(menu_label(IconName::ArrowUp, TEXT_SECONDARY, "移至顶部")),
            )
        })
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-imp-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, _, cx| {
                        this.open_import_native_modal(pid.clone(), cx);
                    }
                }))
                .child(menu_label(IconName::Download, TEXT_SECONDARY, "导入历史对话")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-ren-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, window, cx| {
                        this.open_rename_project_modal(pid.clone(), window, cx);
                    }
                }))
                .child(menu_label(IconName::Pencil, TEXT_SECONDARY, "重命名项目")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-copy-{pid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let pid = pid.clone();
                    move |this, _, cx| {
                        this.copy_text_with_feedback(
                            format!("proj-{pid}"),
                            root_path.clone(),
                            Some("已复制项目路径"),
                            cx,
                        );
                    }
                }))
                .child(menu_label(IconName::Copy, TEXT_SECONDARY, "复制目录路径")),
        )
        .child(menu_divider())
        .child(
            menu_danger_row(SharedString::from(format!("{prefix}-del-{pid}")))
                .on_click(menu_action_handler(&weak_app, &dismiss, move |this, _, cx| {
                    this.open_confirm_delete_project(pid.clone(), cx);
                }))
                .child(menu_label(IconName::X, ACCENT_RED, "移除项目")),
        )
}

fn build_session_menu_panel(
    prefix: &'static str,
    target: SessionMenuTarget,
    weak_app: WeakEntity<AioApp>,
    dismiss: DismissFn,
) -> gpui::Div {
    let sid = target.session_id;
    let has_wt = target.has_wt;
    let is_pinned = target.is_pinned;
    let is_archived = target.is_archived;

    menu_panel()
        .min_w(px(216.0))
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-code-{sid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let sid = sid.clone();
                    move |this, window, cx| {
                        this.open_session_in_code(&sid, None, window, cx);
                    }
                }))
                .child(menu_label(IconName::FolderOpen, TEXT_SECONDARY, "打开工作区"))
                .when(has_wt, |d| d.child(badge("Worktree", BadgeTone::Amber))),
        )
        .child(menu_divider())
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-ren-{sid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let sid = sid.clone();
                    move |this, window, cx| {
                        this.open_rename_session_modal(sid.clone(), window, cx);
                    }
                }))
                .child(menu_label(IconName::Pencil, TEXT_SECONDARY, "重命名")),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-pin-{sid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let sid = sid.clone();
                    move |this, _, cx| {
                        this.toggle_pin_session(sid.clone(), cx);
                    }
                }))
                .child(menu_label(
                    IconName::Pin,
                    TEXT_SECONDARY,
                    if is_pinned { "取消置顶" } else { "置顶会话" },
                )),
        )
        .child(
            menu_item_row(SharedString::from(format!("{prefix}-arch-{sid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let sid = sid.clone();
                    move |this, _, cx| {
                        this.toggle_archive_session(sid.clone(), cx);
                    }
                }))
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
            menu_item_row(SharedString::from(format!("{prefix}-exp-{sid}")), false)
                .on_click(menu_action_handler(&weak_app, &dismiss, {
                    let sid = sid.clone();
                    move |this, _, cx| {
                        this.export_session(sid.clone(), cx);
                    }
                }))
                .child(menu_label(
                    IconName::FileDown,
                    TEXT_SECONDARY,
                    "导出 Markdown",
                )),
        )
        .child(menu_divider())
        .child(
            menu_danger_row(SharedString::from(format!("{prefix}-del-{sid}")))
                .on_click(menu_action_handler(&weak_app, &dismiss, move |this, _, cx| {
                    this.open_confirm_delete_session(sid.clone(), has_wt, cx);
                }))
                .child(menu_label(IconName::X, ACCENT_RED, "删除会话")),
        )
}
