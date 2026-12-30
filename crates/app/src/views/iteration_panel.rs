//! Inspector → 迭代 (Session-Level Iteration Orchestration) panel.
//!
//! Displays the active session's multi-stage role pipeline, per-stage gate mode toggle
//! (`自动推进` / `人工确认`), resident sub-session quick-jump & dispatch buttons, clickable
//! deliverable artifact chips (opening directly in Inspector Preview), and the manual
//! approval/rejection gate bar whenever a stage pauses in `WaitingGate`.

use aio_workbench::{
    GateMode, IterationState, IterationStatus, StageStatus, iteration_template_by_id,
    list_iteration_artifacts,
};
use gpui::{
    Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};

use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG,
    ACCENT_BLUE_BORDER, ACCENT_GREEN, ACCENT_GREEN_BG, ACCENT_GREEN_BORDER, ACCENT_RED, BG_CARD,
    BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, c, compact_button, compact_danger_button, compact_primary_button,
    icon, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{BadgeTone, badge};
use crate::views::modals::form_input;
use crate::views::settings::roles::role_badge_tone;

impl AioApp {
    /// Resolves the orchestrator session ID for the currently selected session
    /// (either itself or its parent iteration session when viewing a sub-session).
    pub(crate) fn current_iteration_session_id(&self) -> Option<String> {
        let sid = self.selected_session_id.as_deref()?;
        if self.service.get_iteration(sid).is_some() {
            return Some(sid.to_owned());
        }
        let parent = self
            .service
            .session_record(sid)
            .and_then(|r| r.parent_iteration_session_id)?;
        self.service
            .get_iteration(&parent)
            .map(|_| parent)
    }

    pub(crate) fn render_iteration_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(iter_sid) = self.current_iteration_session_id() else {
            return self.render_iteration_empty_body(cx).into_any_element();
        };
        let Some(iter) = self.service.get_iteration(&iter_sid) else {
            return self.render_iteration_empty_body(cx).into_any_element();
        };
        let project_id = self
            .service
            .session_record(&iter_sid)
            .map(|r| r.project_id);
        let roles: std::collections::HashMap<String, aio_workbench::RoleDefinition> = self
            .service
            .list_roles_for_project(project_id.as_deref())
            .into_iter()
            .map(|r| (r.meta.id.clone(), r))
            .collect();
        let disk_artifacts = list_iteration_artifacts(std::path::Path::new(&iter.artifacts_dir));

        let (status_label, status_tone) = match iter.status {
            IterationStatus::Active => ("进行中", BadgeTone::Blue),
            IterationStatus::WaitingGate => ("待人工确认", BadgeTone::Amber),
            IterationStatus::Completed => ("已完成", BadgeTone::Green),
            IterationStatus::Paused => ("已暂停", BadgeTone::Neutral),
        };
        let template_name = self
            .service
            .resolve_workflow_for_project(project_id.as_deref(), &iter.template_id)
            .map(|w| w.meta.name)
            .or_else(|| {
                iteration_template_by_id(&iter.template_id).map(|t| t.name.to_owned())
            })
            .unwrap_or_else(|| iter.template_id.clone());
        let sid_disable = iter_sid.clone();
        let sid_next_round = iter_sid.clone();
        let sid_finish = iter_sid.clone();
        let show_next_round_card =
            iter.status == IterationStatus::Completed && iter.loop_enabled;
        let waiting_stage = (iter.status == IterationStatus::WaitingGate)
            .then(|| iter.stages.get(iter.active_stage_index).cloned())
            .flatten();

        div()
            .flex_1()
            .min_h_0()
            .id("iteration-panel-scroll")
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .p_3p5()
                    .flex()
                    .flex_col()
                    .gap_3()
                    // Summary Card
            .child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .text_size(text_ui())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(template_name),
                                    )
                                    .child(badge(format!("第 {} 轮", iter.round), BadgeTone::Purple))
                                    .child(badge(status_label, status_tone)),
                            )
                            .child(
                                compact_button("iter-panel-disable")
                                    .px_2()
                                    .label("退出编排")
                                    .tooltip("退回普通会话模式（保留已生成的子会话与产物文件）")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.disable_iteration_for_session(
                                            sid_disable.clone(),
                                            cx,
                                        );
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .child(iter.goal.clone()),
                    ),
            )
            // Next-Round Business Iteration Loop Card (when current round finishes)
            .when(show_next_round_card, |col| {
                let next_round_num = iter.round + 1;
                col.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(c(ACCENT_GREEN_BG))
                        .border_1()
                        .border_color(c(ACCENT_GREEN_BORDER))
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(icon(IconName::RefreshCw, 13.5).text_color(c(ACCENT_GREEN)))
                                .child(
                                    div()
                                        .text_size(text_caption())
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c(ACCENT_GREEN))
                                        .child(format!(
                                            "第 {} 轮已完成 · 可进入第 {} 轮迭代闭环",
                                            iter.round, next_round_num
                                        )),
                                ),
                        )
                        .child(form_input(&self.iteration_next_round_input, false))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    compact_primary_button("iter-start-next-round")
                                        .px_3()
                                        .icon(IconName::RefreshCw)
                                        .label(format!("开启第 {next_round_num} 轮迭代"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.start_next_iteration_round_ui(
                                                sid_next_round.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    compact_button("iter-finish-loop")
                                        .px_2p5()
                                        .label("结束编排")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.disable_iteration_for_session(
                                                sid_finish.clone(),
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
            })
            // Prominent Manual Gate Confirmation Card
            .when_some(waiting_stage, |col, stage| {
                let sid_approve = iter_sid.clone();
                let sid_reject = iter_sid.clone();
                let sid_skip = iter_sid.clone();
                col.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(c(ACCENT_AMBER_BG))
                        .border_1()
                        .border_color(c(ACCENT_AMBER_BORDER))
                        .flex()
                        .flex_col()
                        .gap_2p5()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            icon(IconName::ShieldCheck, 14.0)
                                                .text_color(c(ACCENT_AMBER)),
                                        )
                                        .child(
                                            div()
                                                .text_size(text_caption())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(ACCENT_AMBER))
                                                .child(format!(
                                                    "人工确认闸门 · {}",
                                                    stage.title
                                                )),
                                        ),
                                )
                                .when(stage.rework_count > 0, |r| {
                                    r.child(badge(
                                        format!(
                                            "返工 {}/{}",
                                            stage.rework_count, stage.max_reworks
                                        ),
                                        BadgeTone::Amber,
                                    ))
                                }),
                        )
                        .when_some(stage.summary.clone(), |c_box, summary| {
                            c_box.child(
                                div()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(summary),
                            )
                        })
                        .child(form_input(&self.iteration_feedback_input, false))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap_1p5()
                                .child(
                                    compact_primary_button("iter-gate-approve")
                                        .px_3()
                                        .label("通过并推进")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.approve_current_iteration_gate(
                                                sid_approve.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    compact_danger_button("iter-gate-reject")
                                        .px_2p5()
                                        .label("打回修改")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.reject_current_iteration_gate(
                                                sid_reject.clone(),
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    compact_button("iter-gate-skip")
                                        .px_2p5()
                                        .label("跳过")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.skip_current_iteration_stage(
                                                sid_skip.clone(),
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                )
            })
            // Stage Pipeline Cards
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(iter.stages.iter().enumerate().map(|(idx, stage)| {
                        self.render_iteration_stage_card(
                            &iter,
                            idx,
                            stage,
                            roles.get(&stage.role_id),
                            cx,
                        )
                    })),
            )
            // Prior Completed Rounds History
            .when(!iter.round_history.is_empty(), |col| {
                col.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .child(format!("历史迭代轮次 ({})", iter.round_history.len())),
                        )
                        .children(iter.round_history.iter().rev().map(|hist| {
                            div()
                                .px_2p5()
                                .py_2()
                                .rounded(px(RADIUS_MD))
                                .bg(c(BG_INPUT))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(text_caption())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(format!("第 {} 轮 · {}", hist.round, hist.goal)),
                                        )
                                        .when(!hist.artifact_files.is_empty(), |r| {
                                            r.child(
                                                div()
                                                    .text_size(text_micro())
                                                    .text_color(c(TEXT_MUTED))
                                                    .child(format!("{} 份产物", hist.artifact_files.len())),
                                            )
                                        }),
                                )
                                .when_some(hist.summary.clone(), |c_box, sum| {
                                    c_box.child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(sum),
                                    )
                                })
                        })),
                )
            })
            // All Disk Artifacts Directory Card (if any extra files exist)
            .when(!disk_artifacts.is_empty(), |col| {
                let artifacts_dir = iter.artifacts_dir.clone();
                col.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_SECONDARY))
                                .child(format!("迭代交付物 ({})", disk_artifacts.len())),
                        )
                        .child(div().flex().flex_wrap().gap_1p5().children(
                            disk_artifacts.into_iter().enumerate().map(|(i, fname)| {
                                let full = format!(
                                    "{}/{fname}",
                                    artifacts_dir.trim_end_matches('/')
                                );
                                div()
                                    .id(SharedString::from(format!("iter-all-art-{i}")))
                                    .h(px(24.0))
                                    .px_2()
                                    .rounded(px(RADIUS_MD))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| {
                                        s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_preview(full.clone(), false, window, cx);
                                    }))
                                    .child(
                                        icon(IconName::FileText, 11.5)
                                            .text_color(c(ACCENT_BLUE)),
                                    )
                                    .child(fname)
                            }),
                        )),
                )
            }),
            )
            .into_any_element()
    }

    fn render_iteration_stage_card(
        &self,
        iter: &IterationState,
        idx: usize,
        stage: &aio_workbench::IterationStageState,
        role: Option<&aio_workbench::RoleDefinition>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_active =
            iter.status != IterationStatus::Completed && iter.active_stage_index == idx;
        let border_col = match stage.status {
            StageStatus::WaitingGate => ACCENT_AMBER_BORDER,
            StageStatus::Running => ACCENT_BLUE_BORDER,
            _ if is_active => BORDER_STRONG,
            _ => BORDER_SUBTLE,
        };
        let (st_label, st_tone) = match stage.status {
            StageStatus::Pending => ("待开始", BadgeTone::Neutral),
            StageStatus::Running => ("执行中", BadgeTone::Blue),
            StageStatus::WaitingGate => ("待确认", BadgeTone::Amber),
            StageStatus::Completed => ("已通过", BadgeTone::Green),
            StageStatus::ReworkRequested => ("需返工", BadgeTone::Red),
            StageStatus::Skipped => ("已跳过", BadgeTone::Neutral),
        };
        let role_name = role
            .map(|r| r.meta.name.clone())
            .unwrap_or_else(|| stage.role_id.clone());
        let role_tone = role
            .map(|r| role_badge_tone(r.meta.color))
            .unwrap_or(BadgeTone::Neutral);

        let next_gate = match stage.gate_mode {
            GateMode::AutoAdvance => GateMode::ManualGate,
            GateMode::ManualGate => GateMode::AutoAdvance,
        };
        let sid_gate = iter.session_id.clone();
        let sid_dispatch = iter.session_id.clone();
        let sid_open = iter.session_id.clone();
        let artifacts_dir = iter.artifacts_dir.clone();

        div()
            .p_3()
            .rounded_lg()
            .bg(c(BG_CARD))
            .border_1()
            .border_color(c(border_col))
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_wrap()
                            .child(
                                div()
                                    .size(px(18.0))
                                    .rounded_full()
                                    .flex_shrink_0()
                                    .bg(c(match stage.status {
                                        StageStatus::Completed => ACCENT_GREEN,
                                        StageStatus::Running => ACCENT_BLUE,
                                        StageStatus::WaitingGate => ACCENT_AMBER,
                                        StageStatus::ReworkRequested => ACCENT_RED,
                                        _ => BG_INPUT,
                                    }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(text_micro())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(match stage.status {
                                        StageStatus::Pending | StageStatus::Skipped => TEXT_MUTED,
                                        _ => BG_PANEL,
                                    }))
                                    .child(format!("{}", idx + 1)),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(stage.title.clone()),
                            )
                            .child(badge(role_name, role_tone))
                            .child(badge(st_label, st_tone))
                            .when(stage.rework_count > 0, |r| {
                                r.child(badge(
                                    format!("返工 {}/{}", stage.rework_count, stage.max_reworks),
                                    BadgeTone::Amber,
                                ))
                            })
                            .when_some(
                                iter.default_rework_target(idx)
                                    .filter(|_| stage.max_reworks > 0)
                                    .and_then(|ti| iter.stages.get(ti))
                                    .map(|t| t.title.clone()),
                                |r, target_title| {
                                    r.child(
                                        div()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("↩ 打回→{target_title}")),
                                    )
                                },
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("iter-stage-gate-{idx}")))
                            .h(px(22.0))
                            .px_2()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .bg(c(if stage.gate_mode == GateMode::ManualGate {
                                ACCENT_AMBER_BG
                            } else {
                                BG_INPUT
                            }))
                            .border_1()
                            .border_color(c(if stage.gate_mode == GateMode::ManualGate {
                                ACCENT_AMBER_BORDER
                            } else {
                                BORDER_SUBTLE
                            }))
                            .hover(|s| s.border_color(c(BORDER_STRONG)))
                            .tooltip(tip("点击切换该阶段通过后是自动推进还是暂停等待人工确认"))
                            .flex()
                            .items_center()
                            .text_size(text_micro())
                            .text_color(c(if stage.gate_mode == GateMode::ManualGate {
                                ACCENT_AMBER
                            } else {
                                TEXT_SECONDARY
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_iteration_stage_gate_ui(
                                    sid_gate.clone(),
                                    idx,
                                    next_gate,
                                    cx,
                                );
                            }))
                            .child(stage.gate_mode.label_zh()),
                    ),
            )
            .when_some(stage.summary.clone(), |col, summary| {
                col.child(
                    div()
                        .text_size(text_caption())
                        .text_color(c(TEXT_SECONDARY))
                        .child(summary),
                )
            })
            .when_some(stage.last_feedback.clone(), |col, fb| {
                col.child(
                    div()
                        .px_2p5()
                        .py_1p5()
                        .rounded(px(RADIUS_MD))
                        .bg(c(BG_INPUT))
                        .text_size(text_micro())
                        .text_color(c(ACCENT_AMBER))
                        .child(format!("反馈：{fb}")),
                )
            })
            .when(!stage.artifact_files.is_empty(), |col| {
                col.child(div().flex().flex_wrap().gap_1().children(
                    stage.artifact_files.iter().enumerate().map(|(ai, fname)| {
                        let full = format!("{}/{fname}", artifacts_dir.trim_end_matches('/'));
                        let label = fname.clone();
                        div()
                            .id(SharedString::from(format!("iter-s{idx}-art-{ai}")))
                            .h(px(22.0))
                            .px_2()
                            .rounded(px(RADIUS_MD))
                            .bg(c(ACCENT_BLUE_BG))
                            .border_1()
                            .border_color(c(ACCENT_BLUE_BORDER))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(text_micro())
                            .text_color(c(ACCENT_BLUE))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_preview(full.clone(), false, window, cx);
                            }))
                            .child(icon(IconName::FileText, 11.0).text_color(c(ACCENT_BLUE)))
                            .child(label)
                    }),
                ))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        compact_button(SharedString::from(format!("iter-s{idx}-dispatch")))
                            .px_2()
                            .label(if stage.sub_session_id.is_some() {
                                "重新派发"
                            } else {
                                "派发执行"
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dispatch_iteration_stage_ui(sid_dispatch.clone(), idx, cx);
                            })),
                    )
                    .child(
                        compact_button(SharedString::from(format!("iter-s{idx}-sub")))
                            .px_2()
                            .label(if stage.sub_session_id.is_some() {
                                "进入子会话"
                            } else {
                                "打开角色会话"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_iteration_stage_sub_session_ui(
                                    sid_open.clone(),
                                    idx,
                                    window,
                                    cx,
                                );
                            })),
                    ),
            )
    }

    fn render_iteration_empty_body(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sid = self.selected_session_id.clone();
        let project_id = sid
            .as_deref()
            .and_then(|id| self.service.session_record(id))
            .map(|r| r.project_id);
        let workflows = self.service.list_workflows_for_project(project_id.as_deref());
        div()
            .flex_1()
            .id("iteration-empty-scroll")
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(text_caption())
                    .text_color(c(TEXT_SECONDARY))
                    .child("当前会话尚未绑定协作流程。选择一套流程即可按阶段编排多角色协作："),
            )
            .when_some(sid, |col, session_id| {
                col.children(workflows.into_iter().map(|wf| {
                    let tid = wf.meta.id.clone();
                    let sid_c = session_id.clone();
                    div()
                        .id(SharedString::from(format!("iter-empty-tpl-{tid}")))
                        .p_3()
                        .rounded_lg()
                        .bg(c(BG_CARD))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .cursor_pointer()
                        .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.enable_iteration_for_session(sid_c.clone(), &tid, cx);
                        }))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child(wf.meta.name),
                        )
                        .when(!wf.meta.description.is_empty(), |c_box| {
                            c_box.child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(wf.meta.description),
                            )
                        })
                }))
            })
    }
}
