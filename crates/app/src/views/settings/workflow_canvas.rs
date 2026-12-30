//! Interactive Visual Workflow Canvas + Right Property Inspector for the Workflow Studio.
//!
//! Renders an n8n/Dify-style node-and-wire canvas with:
//! - Dot-grid background painted via `gpui::canvas` with smooth mouse-drag panning
//! - Horizontal (`横向`) & Vertical (`纵向`) layout toggle
//! - Clickable Orchestrator start node, Role-colored Stage nodes with input/output ports,
//!   vector arrow connectors with inline `+` insert buttons, and a green terminal delivery node
//! - Native drag-and-drop stage node reordering right on the canvas
//! - Context-sensitive Right Property Inspector for editing the selected Orchestrator or Stage.

use aio_workbench::{GateMode, RoleDefinition, RoleScope};
use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::menu::PopupMenuItem;
use gpui_component::switch::Switch;
use gpui_component::Sizable as _;

use super::roles::{role_badge_tone, role_color_token, role_mode_label};
use super::workflows::{WorkflowFormState, WorkflowLayoutDir, WorkflowSelection};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_AMBER_BORDER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN,
    ACCENT_GREEN_BG, ACCENT_GREEN_BORDER, ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT,
    BG_CANVAS, BG_CARD, BG_FLOAT, BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    RADIUS_SM, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, agent_icon, c,
    compact_button, compact_danger_button, compact_primary_button, icon, is_light_theme,
    matched_dropdown_menu, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, card_shadow, icon_action_trigger, popover_shadow, segmented_item,
    segmented_track, select_trigger_button,
};
use crate::views::modals::form_input;

#[derive(Clone)]
struct DraggedStageNode {
    index: usize,
    title: String,
    dot_color: u32,
}

impl gpui::Render for DraggedStageNode {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(c(BG_FLOAT))
            .border_1()
            .border_color(c(ACCENT_BLUE))
            .shadow(popover_shadow())
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .size(px(8.0))
                    .rounded_full()
                    .bg(c(self.dot_color)),
            )
            .child(
                div()
                    .text_size(text_caption())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("#{} {}", self.index + 1, self.title)),
            )
    }
}

/// Paints a crisp dot-grid background on the workflow canvas that shifts smoothly with `pan`.
fn render_dot_grid_background(pan: (f32, f32)) -> AnyElement {
    let dot_color = if is_light_theme() {
        gpui::hsla(220.0 / 360.0, 0.12, 0.68, 0.42)
    } else {
        gpui::hsla(220.0 / 360.0, 0.12, 0.42, 0.28)
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let spacing = 24.0_f32;
            let dot_sz = px(2.0);
            let ox = pan.0.rem_euclid(spacing);
            let oy = pan.1.rem_euclid(spacing);
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let mut y = oy;
            while y < h {
                let mut x = ox;
                while x < w {
                    window.paint_quad(fill(
                        gpui::Bounds::new(point(px(bx + x), px(by + y)), size(dot_sz, dot_sz)),
                        dot_color,
                    ));
                    x += spacing;
                }
                y += spacing;
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Paints a crisp vector arrow connector (horizontal or vertical) with an inline `+` insert trigger.
fn render_flow_edge(
    edge_id: SharedString,
    horizontal: bool,
    is_manual_gate: bool,
    insert_index: usize,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let line_color = if is_manual_gate {
        c(ACCENT_AMBER)
    } else if is_light_theme() {
        gpui::hsla(220.0 / 360.0, 0.10, 0.56, 0.85)
    } else {
        gpui::hsla(220.0 / 360.0, 0.12, 0.46, 0.85)
    };
    let edge_w = if horizontal { 64.0 } else { 44.0 };
    let edge_h = if horizontal { 44.0 } else { 56.0 };

    let wire = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let bw: f32 = bounds.size.width.into();
            let bh: f32 = bounds.size.height.into();

            let mut stroke = PathBuilder::stroke(px(1.8));
            let mut arrow = PathBuilder::fill();
            if horizontal {
                let cy = by + bh * 0.5;
                let x0 = bx;
                let x1 = bx + bw - 6.0;
                stroke.move_to(point(px(x0), px(cy)));
                stroke.line_to(point(px(x1), px(cy)));
                arrow.move_to(point(px(bx + bw), px(cy)));
                arrow.line_to(point(px(x1 - 2.0), px(cy - 4.5)));
                arrow.line_to(point(px(x1 - 2.0), px(cy + 4.5)));
                arrow.close();
            } else {
                let cx_mid = bx + bw * 0.5;
                let y0 = by;
                let y1 = by + bh - 6.0;
                stroke.move_to(point(px(cx_mid), px(y0)));
                stroke.line_to(point(px(cx_mid), px(y1)));
                arrow.move_to(point(px(cx_mid), px(by + bh)));
                arrow.line_to(point(px(cx_mid - 4.5), px(y1 - 2.0)));
                arrow.line_to(point(px(cx_mid + 4.5), px(y1 - 2.0)));
                arrow.close();
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, line_color);
            }
            if let Ok(head) = arrow.build() {
                window.paint_path(head, line_color);
            }
        },
    )
    .size_full();

    div()
        .relative()
        .flex_shrink_0()
        .w(px(edge_w))
        .h(px(edge_h))
        .flex()
        .items_center()
        .justify_center()
        .child(div().absolute().inset_0().child(wire))
        .child(
            div()
                .id(edge_id)
                .relative()
                .size(px(22.0))
                .rounded_full()
                .bg(c(if is_manual_gate {
                    ACCENT_AMBER_BG
                } else {
                    BG_PANEL
                }))
                .border_1()
                .border_color(c(if is_manual_gate {
                    ACCENT_AMBER_BORDER
                } else {
                    BORDER_STRONG
                }))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(c(ACCENT_BLUE_BG))
                        .border_color(c(ACCENT_BLUE))
                        .text_color(c(ACCENT_BLUE))
                })
                .tooltip(tip(if is_manual_gate {
                    "人工确认闸门 · 点击在此处插入新阶段"
                } else {
                    "点击在此处插入新阶段"
                }))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.insert_workflow_stage_at(insert_index, window, cx);
                }))
                .child(icon(IconName::Plus, 11.5).text_color(c(if is_manual_gate {
                    ACCENT_AMBER
                } else {
                    TEXT_SECONDARY
                }))),
        )
        .into_any_element()
}

fn port_dot(color_tok: u32) -> gpui::Div {
    div()
        .size(px(9.0))
        .rounded_full()
        .bg(c(BG_PANEL))
        .border_2()
        .border_color(c(color_tok))
}

const H_NODE_W: f32 = 216.0;
const H_EDGE_W: f32 = 64.0;
const H_STRIDE: f32 = H_NODE_W + H_EDGE_W; // 280.0
const H_END_W: f32 = 168.0;

fn resolve_draft_rework_target(form: &WorkflowFormState, stage_idx: usize) -> Option<usize> {
    let st = form.stages.get(stage_idx)?;
    if st.max_reworks == 0 {
        return None;
    }
    if let Some(explicit_id) = st.rework_target_stage_id.as_deref()
        && let Some(pos) = form
            .stages
            .iter()
            .position(|s| s.id.eq_ignore_ascii_case(explicit_id))
        && pos <= stage_idx
    {
        return Some(pos);
    }
    if stage_idx == 0 {
        return None;
    }
    form.stages[..stage_idx]
        .iter()
        .rposition(|s| s.role_id == aio_workbench::BUILTIN_ROLE_IMPLEMENTER)
        .or(Some(stage_idx - 1))
}

/// Renders the outer business iteration Loop return arc above the horizontal node row
/// (`本轮验收 · 闭环点` ──↺──▶ `编排者` or configured `next_round_entry_stage_id`).
fn render_outer_loop_band(
    total_w: f32,
    entry_x: f32,
    end_x: f32,
    entry_label: String,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let band_h = 58.0_f32;
    let loop_color = c(ACCENT_BLUE);
    let mid_x = (entry_x + end_x) * 0.5;

    let arc_canvas = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let y_top = by + 20.0;
            let y_bot = by + band_h;
            let x_from = bx + end_x;
            let x_to = bx + entry_x;

            let mut stroke = PathBuilder::stroke(px(1.8));
            stroke.move_to(point(px(x_from), px(y_bot)));
            stroke.line_to(point(px(x_from), px(y_top + 10.0)));
            stroke.line_to(point(px(x_from - 10.0), px(y_top)));
            stroke.line_to(point(px(x_to + 10.0), px(y_top)));
            stroke.line_to(point(px(x_to), px(y_top + 10.0)));
            stroke.line_to(point(px(x_to), px(y_bot - 6.0)));

            let mut arrow = PathBuilder::fill();
            arrow.move_to(point(px(x_to), px(y_bot)));
            arrow.line_to(point(px(x_to - 4.5), px(y_bot - 8.0)));
            arrow.line_to(point(px(x_to + 4.5), px(y_bot - 8.0)));
            arrow.close();

            if let Ok(path) = stroke.build() {
                window.paint_path(path, loop_color);
            }
            if let Ok(head) = arrow.build() {
                window.paint_path(head, loop_color);
            }
        },
    )
    .size_full();

    div()
        .relative()
        .w(px(total_w))
        .h(px(band_h))
        .flex_shrink_0()
        .child(div().absolute().inset_0().child(arc_canvas))
        .child(
            div()
                .id("wf-canvas-outer-loop-pill")
                .absolute()
                .top(px(8.0))
                .left(px((mid_x - 118.0).max(8.0)))
                .h(px(24.0))
                .px_2p5()
                .rounded_full()
                .bg(c(ACCENT_BLUE_BG))
                .border_1()
                .border_color(c(ACCENT_BLUE))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1p5()
                .text_size(text_micro())
                .font_weight(FontWeight::MEDIUM)
                .text_color(c(ACCENT_BLUE))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        f.selection = WorkflowSelection::Orchestrator;
                        cx.notify();
                    }
                }))
                .child(icon(IconName::RefreshCw, 11.0).text_color(c(ACCENT_BLUE)))
                .child(format!("下一轮业务迭代闭环 → {entry_label}")),
        )
        .into_any_element()
}

struct ReworkArcSpec {
    from_idx: usize,
    from_x: f32,
    to_x: f32,
    label: String,
    lane: usize,
}

/// Renders explicit amber rework return arcs beneath the horizontal stage row so users
/// visually see every quality-gate feedback loop (e.g. 测试/评审 ──↩──▶ 工程开发).
fn render_rework_loops_band(
    total_w: f32,
    arcs: Vec<ReworkArcSpec>,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let lane_h = 38.0_f32;
    let band_h = (arcs.len() as f32 * lane_h) + 14.0;
    let amber = c(ACCENT_AMBER);
    let draw_specs: Vec<(f32, f32, usize)> = arcs
        .iter()
        .map(|a| (a.from_x, a.to_x, a.lane))
        .collect();

    let arcs_canvas = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            for &(from_x, to_x, lane) in &draw_specs {
                let y_lane = by + 26.0 + (lane as f32 * lane_h);
                let x_from = bx + from_x;
                let x_to = bx + to_x;
                let mut stroke = PathBuilder::stroke(px(1.6));
                if (x_from - x_to).abs() < 4.0 {
                    // Self-loop under a single stage
                    let half = 34.0;
                    stroke.move_to(point(px(x_from + half), px(by)));
                    stroke.line_to(point(px(x_from + half), px(y_lane - 8.0)));
                    stroke.line_to(point(px(x_from + half - 8.0), px(y_lane)));
                    stroke.line_to(point(px(x_from - half + 8.0), px(y_lane)));
                    stroke.line_to(point(px(x_from - half), px(y_lane - 8.0)));
                    stroke.line_to(point(px(x_from - half), px(by + 6.0)));

                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(point(px(x_from - half), px(by)));
                    arrow.line_to(point(px(x_from - half - 4.0), px(by + 7.5)));
                    arrow.line_to(point(px(x_from - half + 4.0), px(by + 7.5)));
                    arrow.close();
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, amber);
                    }
                    if let Ok(head) = arrow.build() {
                        window.paint_path(head, amber);
                    }
                } else {
                    // Multi-stage rework return arc (offset slightly per lane so arrows don't collide)
                    let x_start = x_from + (lane as f32 * 8.0);
                    let x_end = x_to - (lane as f32 * 8.0);
                    stroke.move_to(point(px(x_start), px(by)));
                    stroke.line_to(point(px(x_start), px(y_lane - 8.0)));
                    stroke.line_to(point(px(x_start - 8.0), px(y_lane)));
                    stroke.line_to(point(px(x_end + 8.0), px(y_lane)));
                    stroke.line_to(point(px(x_end), px(y_lane - 8.0)));
                    stroke.line_to(point(px(x_end), px(by + 6.0)));

                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(point(px(x_end), px(by)));
                    arrow.line_to(point(px(x_end - 4.0), px(by + 7.5)));
                    arrow.line_to(point(px(x_end + 4.0), px(by + 7.5)));
                    arrow.close();
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, amber);
                    }
                    if let Ok(head) = arrow.build() {
                        window.paint_path(head, amber);
                    }
                }
            }
        },
    )
    .size_full();

    let mut container = div()
        .relative()
        .w(px(total_w))
        .h(px(band_h))
        .flex_shrink_0()
        .child(div().absolute().inset_0().child(arcs_canvas));

    for arc in arcs {
        let mid_x = (arc.from_x + arc.to_x) * 0.5;
        let top_y = 15.0 + (arc.lane as f32 * lane_h);
        let from_idx = arc.from_idx;
        container = container.child(
            div()
                .id(SharedString::from(format!("wf-rework-pill-{from_idx}")))
                .absolute()
                .top(px(top_y))
                .left(px((mid_x - 84.0).max(8.0)))
                .h(px(22.0))
                .px_2()
                .rounded_full()
                .bg(c(ACCENT_AMBER_BG))
                .border_1()
                .border_color(c(ACCENT_AMBER_BORDER))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap_1()
                .text_size(text_micro())
                .text_color(c(ACCENT_AMBER))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        f.selection = WorkflowSelection::Stage(from_idx);
                        cx.notify();
                    }
                }))
                .child(icon(IconName::Undo2, 10.5).text_color(c(ACCENT_AMBER)))
                .child(arc.label),
        );
    }

    container.into_any_element()
}

impl AioApp {
    /// Full-canvas visual Workflow Studio: interactive dot-grid node graph on the left +
    /// context-sensitive Property Inspector on the right.
    pub(super) fn render_workflow_studio_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = self.extensions.workflow_studio.as_ref() else {
            return div().into_any_element();
        };
        let is_edit = form.original_id.is_some();
        let (pid_opt, _) = self.extensions_role_scope();
        let roles = self.service.list_roles_for_project(pid_opt.as_deref());
        let name_val = self
            .extensions
            .workflow_inputs
            .name_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        let title_text = if !name_val.is_empty() {
            name_val
        } else if let Some(id) = &form.original_id {
            id.clone()
        } else {
            "新建流程".to_owned()
        };
        let scope_badge = match form.target_scope {
            RoleScope::Global => ("全局", BadgeTone::Neutral),
            RoleScope::Project => ("项目覆盖", BadgeTone::Amber),
        };
        let error_msg = self.extensions.error.clone();
        let file_path = form.file_path.clone();
        let layout_dir = form.layout_dir;
        let is_panned = form.pan_offset.0.abs() > 1.0 || form.pan_offset.1.abs() > 1.0;

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top Studio Bar
            .child(
                div()
                    .h(px(SUBBAR_HEIGHT + 4.0))
                    .flex_shrink_0()
                    .px_4()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .bg(c(BG_PANEL))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                compact_button("wf-studio-back")
                                    .px_2()
                                    .icon(IconName::ArrowLeft)
                                    .label("流程列表")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.extensions.workflow_studio = None;
                                        this.extensions.error = None;
                                        cx.notify();
                                    })),
                            )
                            .child(div().w(px(1.0)).h(px(16.0)).bg(c(BORDER_SUBTLE)))
                            .child(icon(IconName::ListTree, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .max_w(px(180.0))
                                    .truncate()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(title_text),
                            )
                            .when_some(form.original_id.clone(), |row, id| {
                                row.child(
                                    div()
                                        .font_family("JetBrains Mono")
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(id),
                                )
                            })
                            .child(badge(scope_badge.0, scope_badge.1)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                segmented_track()
                                    .child(
                                        segmented_item(
                                            "wf-layout-h",
                                            layout_dir == WorkflowLayoutDir::Horizontal,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(f) = this.extensions.workflow_studio.as_mut()
                                            {
                                                f.layout_dir = WorkflowLayoutDir::Horizontal;
                                                f.pan_offset = (0.0, 0.0);
                                                cx.notify();
                                            }
                                        }))
                                        .child("横向画布"),
                                    )
                                    .child(
                                        segmented_item(
                                            "wf-layout-v",
                                            layout_dir == WorkflowLayoutDir::Vertical,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(f) = this.extensions.workflow_studio.as_mut()
                                            {
                                                f.layout_dir = WorkflowLayoutDir::Vertical;
                                                f.pan_offset = (0.0, 0.0);
                                                cx.notify();
                                            }
                                        }))
                                        .child("纵向画布"),
                                    ),
                            )
                            .when(is_panned, |row| {
                                row.child(
                                    compact_button("wf-canvas-recenter")
                                        .px_2()
                                        .icon(IconName::Focus)
                                        .label("复位视角")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(f) = this.extensions.workflow_studio.as_mut()
                                            {
                                                f.pan_offset = (0.0, 0.0);
                                                cx.notify();
                                            }
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                compact_button("wf-studio-add-stage-top")
                                    .px_2p5()
                                    .icon(IconName::Plus)
                                    .label("添加阶段")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let len = this
                                            .extensions
                                            .workflow_studio
                                            .as_ref()
                                            .map(|f| f.stages.len())
                                            .unwrap_or(0);
                                        this.insert_workflow_stage_at(len, window, cx);
                                    })),
                            )
                            .when_some(file_path, |row, p| {
                                row.child(
                                    icon_action_trigger("wf-studio-reveal", false)
                                        .tooltip(tip("在系统文件管理器中定位流程 JSON 文件"))
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.reveal_path(&p);
                                        }))
                                        .child(icon(IconName::FolderOpen, 13.5)),
                                )
                            })
                            .child(
                                compact_primary_button("wf-studio-save")
                                    .px_3()
                                    .icon(IconName::Save)
                                    .label(if is_edit { "保存流程" } else { "创建流程" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.submit_workflow_form(cx);
                                    })),
                            ),
                    ),
            )
            .when_some(error_msg, |col, err| {
                col.child(
                    div()
                        .flex_shrink_0()
                        .px_4()
                        .py_2()
                        .bg(c(ACCENT_RED_BG))
                        .border_b_1()
                        .border_color(c(ACCENT_RED_BORDER))
                        .text_size(text_caption())
                        .text_color(c(ACCENT_RED_TEXT))
                        .child(err),
                )
            })
            // Split Main Stage: Interactive Visual Canvas (Left) + Property Inspector (Right)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(self.render_workflow_canvas_viewport(form, &roles, cx))
                    .child(self.render_workflow_property_inspector(form, &roles, cx)),
            )
            .into_any_element()
    }

    fn render_workflow_canvas_viewport(
        &self,
        form: &WorkflowFormState,
        roles: &[RoleDefinition],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let horizontal = form.layout_dir == WorkflowLayoutDir::Horizontal;
        let pan = form.pan_offset;
        let orch_selected = form.selection == WorkflowSelection::Orchestrator;
        let orch_role = roles
            .iter()
            .find(|r| r.meta.id == form.orchestrator_role_id);
        let orch_color = orch_role
            .map(|r| role_color_token(r.meta.color))
            .unwrap_or(ACCENT_BLUE);
        let orch_name = orch_role
            .map(|r| r.meta.name.clone())
            .unwrap_or_else(|| form.orchestrator_role_id.clone());
        let wf_title = {
            let v = self
                .extensions
                .workflow_inputs
                .name_input
                .read(cx)
                .value()
                .trim()
                .to_owned();
            if v.is_empty() {
                "未命名流程".to_owned()
            } else {
                v
            }
        };
        let node_width = if horizontal { 216.0 } else { 324.0 };

        // 1. Start / Orchestrator Node
        let orch_node = div()
            .id("wf-canvas-node-orch")
            .relative()
            .w(px(node_width))
            .flex_shrink_0()
            .rounded_xl()
            .bg(c(BG_CARD))
            .border_2()
            .border_color(c(if orch_selected {
                ACCENT_BLUE
            } else {
                BORDER_STRONG
            }))
            .shadow(card_shadow())
            .cursor_pointer()
            .hover(|s| {
                s.border_color(c(if orch_selected {
                    ACCENT_BLUE
                } else {
                    TEXT_MUTED
                }))
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    f.selection = WorkflowSelection::Orchestrator;
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top role accent strip
            .child(div().w_full().h(px(3.5)).bg(c(orch_color)))
            .child(
                div()
                    .p_3p5()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(icon(IconName::Sparkles, 13.0).text_color(c(orch_color)))
                                    .child(
                                        div()
                                            .text_size(text_micro())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(orch_color))
                                            .child("起点 · 编排者"),
                                    ),
                            )
                            .child(badge(
                                format!("{} 阶段", form.stages.len()),
                                BadgeTone::Neutral,
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(text_ui())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(wf_title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .flex_wrap()
                            .child(badge(
                                orch_name,
                                orch_role
                                    .map(|r| role_badge_tone(r.meta.color))
                                    .unwrap_or(BadgeTone::Blue),
                            ))
                            .when_some(orch_role.and_then(|r| r.meta.agent), |row, a| {
                                row.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_size(text_micro())
                                        .text_color(c(TEXT_MUTED))
                                        .child(agent_icon(a, 11.5))
                                        .child(a.name()),
                                )
                            }),
                    ),
            )
            // Output connection port
            .child(
                div()
                    .absolute()
                    .when(horizontal, |d| d.right(px(-5.0)).top(px(54.0)))
                    .when(!horizontal, |d| d.bottom(px(-5.0)).left(px(node_width * 0.5 - 4.5)))
                    .child(port_dot(orch_color)),
            );

        // 2. Build node & edge chain
        let mut graph_items: Vec<AnyElement> = Vec::new();
        graph_items.push(orch_node.into_any_element());
        graph_items.push(render_flow_edge(
            SharedString::from("wf-edge-insert-0"),
            horizontal,
            false,
            0,
            cx,
        ));

        for (idx, st) in form.stages.iter().enumerate() {
            let selected = form.selection == WorkflowSelection::Stage(idx);
            let role = roles.iter().find(|r| r.meta.id == st.role_id);
            let role_color = role
                .map(|r| role_color_token(r.meta.color))
                .unwrap_or(ACCENT_BLUE);
            let role_name = role
                .map(|r| r.meta.name.clone())
                .unwrap_or_else(|| st.role_id.clone());
            let role_tone = role
                .map(|r| role_badge_tone(r.meta.color))
                .unwrap_or(BadgeTone::Blue);
            let st_title = {
                let raw = st.title_input.read(cx).value().trim().to_owned();
                if raw.is_empty() {
                    format!("阶段 {}", idx + 1)
                } else {
                    raw
                }
            };
            let st_artifact = st.artifact_input.read(cx).value().trim().to_owned();
            let is_manual = st.gate_mode == GateMode::ManualGate;
            let drag_title = st_title.clone();

            let stage_node = div()
                .id(SharedString::from(format!("wf-canvas-stage-{idx}")))
                .relative()
                .w(px(node_width))
                .flex_shrink_0()
                .rounded_xl()
                .bg(c(BG_CARD))
                .border_2()
                .border_color(c(if selected {
                    ACCENT_BLUE
                } else if is_manual {
                    ACCENT_AMBER_BORDER
                } else {
                    BORDER_STRONG
                }))
                .shadow(card_shadow())
                .cursor_pointer()
                .hover(|s| {
                    s.border_color(c(if selected { ACCENT_BLUE } else { TEXT_MUTED }))
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        f.selection = WorkflowSelection::Stage(idx);
                        cx.notify();
                    }
                }))
                .on_drag(
                    DraggedStageNode {
                        index: idx,
                        title: drag_title,
                        dot_color: role_color,
                    },
                    |drag, _, _, cx| cx.new(|_| drag.clone()),
                )
                .drag_over::<DraggedStageNode>(move |style, drag, _, _| {
                    if drag.index != idx {
                        style.border_color(c(ACCENT_BLUE)).bg(c(ACCENT_BLUE_BG))
                    } else {
                        style
                    }
                })
                .on_drop(cx.listener(move |this, drag: &DraggedStageNode, _, cx| {
                    if drag.index != idx {
                        this.move_workflow_stage(drag.index, idx, cx);
                    }
                }))
                .flex()
                .flex_col()
                .overflow_hidden()
                // Top Role Color Accent Bar
                .child(div().w_full().h(px(3.5)).bg(c(role_color)))
                .child(
                    div()
                        .p_3p5()
                        .flex()
                        .flex_col()
                        .gap_2()
                        // Row 1: Step # + Title + Gate Badge
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .px_1p5()
                                                .py(px(1.0))
                                                .rounded(px(RADIUS_SM))
                                                .bg(c(BG_INPUT))
                                                .font_family("JetBrains Mono")
                                                .text_size(text_micro())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(role_color))
                                                .child(format!("{:02}", idx + 1)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text_ui())
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(st_title),
                                        ),
                                )
                                .child(badge(
                                    if is_manual { "🔒 人工确认" } else { "自动推进" },
                                    if is_manual {
                                        BadgeTone::Amber
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                )),
                        )
                        // Row 2: Role + Agent/Mode
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .flex_wrap()
                                .child(badge(role_name, role_tone))
                                .when_some(role.and_then(|r| r.meta.agent), |row, a| {
                                    row.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(agent_icon(a, 11.5))
                                            .child(a.name()),
                                    )
                                })
                                .when_some(
                                    role.and_then(|r| r.meta.mode.as_deref()),
                                    |row, mode| {
                                        row.child(
                                            div()
                                                .text_size(text_micro())
                                                .text_color(c(TEXT_MUTED))
                                                .child(role_mode_label(mode)),
                                        )
                                    },
                                ),
                        )
                        // Row 3: Artifact + Rework Loop indicator
                        .child(
                            div()
                                .pt_1()
                                .border_t_1()
                                .border_color(c(BORDER_SUBTLE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(
                                            icon(IconName::FileText, 11.0)
                                                .flex_shrink_0()
                                                .text_color(c(TEXT_MUTED)),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .font_family("JetBrains Mono")
                                                .text_size(text_micro())
                                                .text_color(c(TEXT_SECONDARY))
                                                .child(if st_artifact.is_empty() {
                                                    "自动命名产物".to_owned()
                                                } else {
                                                    st_artifact
                                                }),
                                        ),
                                )
                                .when(st.max_reworks > 0, |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .text_size(text_micro())
                                            .text_color(c(TEXT_MUTED))
                                            .child(
                                                icon(IconName::Undo2, 10.5)
                                                    .text_color(c(TEXT_MUTED)),
                                            )
                                            .child(format!("≤{}", st.max_reworks)),
                                    )
                                }),
                        ),
                )
                // Input & Output Ports
                .child(
                    div()
                        .absolute()
                        .when(horizontal, |d| d.left(px(-5.0)).top(px(54.0)))
                        .when(!horizontal, |d| {
                            d.top(px(-5.0)).left(px(node_width * 0.5 - 4.5))
                        })
                        .child(port_dot(role_color)),
                )
                .child(
                    div()
                        .absolute()
                        .when(horizontal, |d| d.right(px(-5.0)).top(px(54.0)))
                        .when(!horizontal, |d| {
                            d.bottom(px(-5.0)).left(px(node_width * 0.5 - 4.5))
                        })
                        .child(port_dot(if is_manual { ACCENT_AMBER } else { role_color })),
                );

            graph_items.push(stage_node.into_any_element());
            graph_items.push(render_flow_edge(
                SharedString::from(format!("wf-edge-insert-{}", idx + 1)),
                horizontal,
                is_manual,
                idx + 1,
                cx,
            ));
        }

        // 3. Terminal Checkpoint / Loop Node
        let end_node = div()
            .id("wf-canvas-node-end")
            .relative()
            .w(px(if horizontal { H_END_W } else { 240.0 }))
            .flex_shrink_0()
            .px_3p5()
            .py_3()
            .rounded_xl()
            .bg(c(ACCENT_GREEN_BG))
            .border_1()
            .border_color(c(ACCENT_GREEN_BORDER))
            .cursor_pointer()
            .hover(|s| s.border_color(c(ACCENT_GREEN)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    f.selection = WorkflowSelection::Orchestrator;
                    cx.notify();
                }
            }))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .size(px(24.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(c(ACCENT_GREEN))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        icon(
                            if form.loop_enabled {
                                IconName::RefreshCw
                            } else {
                                IconName::Check
                            },
                            13.0,
                        )
                        .text_color(c(BG_PANEL)),
                    ),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .truncate()
                            .text_size(text_caption())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(ACCENT_GREEN))
                            .child(if form.loop_enabled {
                                "本轮验收 · 闭环"
                            } else {
                                "交付完成"
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child(if form.loop_enabled {
                                "可开启下一轮 Loop"
                            } else {
                                "单轮结束"
                            }),
                    ),
            );
        graph_items.push(end_node.into_any_element());

        let graph_flow = if horizontal {
            let n = form.stages.len();
            let total_w = (1 + n) as f32 * H_STRIDE + H_END_W;
            let end_x = (1 + n) as f32 * H_STRIDE + H_END_W * 0.5;
            let (entry_x, entry_label) = match form
                .next_round_entry_stage_id
                .as_deref()
                .and_then(|eid| form.stages.iter().position(|s| s.id == eid))
            {
                Some(entry_idx) => {
                    let t = form.stages[entry_idx]
                        .title_input
                        .read(cx)
                        .value()
                        .trim()
                        .to_owned();
                    let label = if t.is_empty() {
                        format!("阶段 {}", entry_idx + 1)
                    } else {
                        t
                    };
                    (H_NODE_W * 0.5 + (1 + entry_idx) as f32 * H_STRIDE, label)
                }
                None => (H_NODE_W * 0.5, "编排者 / 第 1 阶段".to_owned()),
            };

            let mut rework_arcs = Vec::new();
            for (idx, st) in form.stages.iter().enumerate() {
                if let Some(target_idx) = resolve_draft_rework_target(form, idx) {
                    let target_title = {
                        let v = form.stages[target_idx]
                            .title_input
                            .read(cx)
                            .value()
                            .trim()
                            .to_owned();
                        if v.is_empty() {
                            format!("阶段 {}", target_idx + 1)
                        } else {
                            v
                        }
                    };
                    let lane = rework_arcs.len();
                    rework_arcs.push(ReworkArcSpec {
                        from_idx: idx,
                        from_x: H_NODE_W * 0.5 + (1 + idx) as f32 * H_STRIDE,
                        to_x: H_NODE_W * 0.5 + (1 + target_idx) as f32 * H_STRIDE,
                        label: format!("打回 → {target_title} (≤{})", st.max_reworks),
                        lane,
                    });
                }
            }

            div()
                .flex()
                .flex_col()
                .items_start()
                .when(form.loop_enabled, |col| {
                    col.child(render_outer_loop_band(
                        total_w,
                        entry_x,
                        end_x,
                        entry_label,
                        cx,
                    ))
                })
                .child(div().flex().flex_row().items_center().children(graph_items))
                .when(!rework_arcs.is_empty(), |col| {
                    col.child(render_rework_loops_band(total_w, rework_arcs, cx))
                })
        } else {
            let entry_label = form
                .next_round_entry_stage_id
                .as_deref()
                .and_then(|eid| form.stages.iter().find(|s| s.id == eid))
                .map(|s| s.title_input.read(cx).value().trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "编排者 / 第 1 阶段".to_owned());
            div()
                .flex()
                .flex_col()
                .items_center()
                .children(graph_items)
                .when(form.loop_enabled, |col| {
                    col.child(
                        div()
                            .mt_3()
                            .px_3()
                            .py_1p5()
                            .rounded_full()
                            .bg(c(ACCENT_BLUE_BG))
                            .border_1()
                            .border_color(c(ACCENT_BLUE))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(text_micro())
                            .text_color(c(ACCENT_BLUE))
                            .child(icon(IconName::RefreshCw, 11.0).text_color(c(ACCENT_BLUE)))
                            .child(format!(
                                "闭环 Loop：验收后可携带反馈回到「{entry_label}」开启下一轮"
                            )),
                    )
                })
        };

        div()
            .id("wf-canvas-stage-viewport")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .overflow_hidden()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        let p: Point<Pixels> = ev.position;
                        let px_x: f32 = p.x.into();
                        let px_y: f32 = p.y.into();
                        f.pan_drag_origin = Some(((px_x, px_y), f.pan_offset));
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                if let Some(f) = this.extensions.workflow_studio.as_mut()
                    && let Some(((start_x, start_y), (base_x, base_y))) = f.pan_drag_origin
                {
                    if ev.dragging() {
                        let cur_x: f32 = ev.position.x.into();
                        let cur_y: f32 = ev.position.y.into();
                        f.pan_offset = (
                            (base_x + (cur_x - start_x)).clamp(-1600.0, 1600.0),
                            (base_y + (cur_y - start_y)).clamp(-1200.0, 1200.0),
                        );
                        cx.notify();
                    } else {
                        f.pan_drag_origin = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _, _| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        f.pan_drag_origin = None;
                    }
                }),
            )
            // Dot-grid canvas layer
            .child(div().absolute().inset_0().child(render_dot_grid_background(pan)))
            // Scrollable / pannable node graph layer
            .child(
                div()
                    .id("wf-canvas-scroll-layer")
                    .size_full()
                    .overflow_scroll()
                    .child(
                        div()
                            .min_w_full()
                            .min_h_full()
                            .p_10()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .relative()
                                    .left(px(pan.0))
                                    .top(px(pan.1))
                                    .child(graph_flow),
                            ),
                    ),
            )
            // Floating Bottom-Left Canvas Hint HUD
            .child(
                div()
                    .absolute()
                    .bottom(px(14.0))
                    .left(px(14.0))
                    .px_3()
                    .py_1p5()
                    .rounded_lg()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(card_shadow())
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(text_micro())
                    .text_color(c(TEXT_MUTED))
                    .child("拖拽空白处平移 · 点击节点编辑属性 · 拖拽阶段卡片调整顺序 · 点击连线 + 插入阶段"),
            )
            .into_any_element()
    }

    fn render_workflow_property_inspector(
        &self,
        form: &WorkflowFormState,
        roles: &[RoleDefinition],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_edit = form.original_id.is_some();

        let field = |label: &'static str, hint: Option<&'static str>, control: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .text_size(text_caption())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_PRIMARY))
                        .child(label),
                )
                .child(control)
                .when_some(hint, |col, h| {
                    col.child(div().text_size(text_micro()).text_color(c(TEXT_MUTED)).child(h))
                })
        };

        let body: AnyElement = match form.selection {
            WorkflowSelection::Orchestrator => {
                let cur_id = form.orchestrator_role_id.clone();
                let cur_role = roles.iter().find(|r| r.meta.id == cur_id);
                let trigger_label = cur_role
                    .map(|r| format!("{} ({})", r.meta.name, r.meta.id))
                    .unwrap_or_else(|| cur_id.clone());
                let trigger_dot = cur_role
                    .map(|r| role_color_token(r.meta.color))
                    .unwrap_or(ACCENT_BLUE);
                let role_items: Vec<(String, String)> = roles
                    .iter()
                    .map(|r| {
                        (
                            r.meta.id.clone(),
                            format!("{} · {} ({})", r.meta.name, r.meta.kind.label_zh(), r.meta.id),
                        )
                    })
                    .collect();
                let weak = cx.entity().downgrade();
                let orch_picker = matched_dropdown_menu(
                    select_trigger_button("wf-insp-orch-picker").w_full().child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .size(px(7.0))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(c(trigger_dot)),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(trigger_label),
                                    ),
                            )
                            .child(
                                icon(IconName::ChevronDown, 13.0)
                                    .flex_shrink_0()
                                    .text_color(c(TEXT_MUTED)),
                            ),
                    ),
                    true,
                    296.0,
                    move |mut menu, _, _| {
                        for (rid, lbl) in &role_items {
                            let rid_c = rid.clone();
                            let weak_c = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(lbl.clone())
                                    .checked(rid == &cur_id)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_c.update(cx, |app, cx| {
                                            if let Some(f) =
                                                app.extensions.workflow_studio.as_mut()
                                            {
                                                f.orchestrator_role_id = rid_c.clone();
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                        }
                        menu.max_h(px(280.0)).scrollable(true)
                    },
                )
                .into_any_element();

                let manual_count = form
                    .stages
                    .iter()
                    .filter(|s| s.gate_mode == GateMode::ManualGate)
                    .count();

                let loop_toggle = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_2p5()
                    .rounded_lg()
                    .bg(c(BG_CARD))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("多轮业务迭代闭环 (Loop)"),
                            )
                            .child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child("本轮验收后可携带反馈直接开启第 N+1 轮"),
                            ),
                    )
                    .child(
                        Switch::new("wf-insp-loop-switch")
                            .small()
                            .checked(form.loop_enabled)
                            .on_change(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.loop_enabled = *on;
                                    cx.notify();
                                }
                            })),
                    );

                let entry_stage_picker = {
                    let cur_entry = form.next_round_entry_stage_id.clone();
                    let stage_choices: Vec<(Option<String>, String)> =
                        std::iter::once((None, "起点（编排者 / 第 1 阶段）".to_owned()))
                            .chain(form.stages.iter().enumerate().map(|(i, s)| {
                                let t = s.title_input.read(cx).value().trim().to_owned();
                                let lbl = if t.is_empty() {
                                    format!("第 {} 阶段", i + 1)
                                } else {
                                    format!("第 {} 阶段 · {t}", i + 1)
                                };
                                (Some(s.id.clone()), lbl)
                            }))
                            .collect();
                    let trigger_lbl = stage_choices
                        .iter()
                        .find(|(id, _)| id == &cur_entry)
                        .map(|(_, l)| l.clone())
                        .unwrap_or_else(|| "起点（编排者 / 第 1 阶段）".to_owned());
                    let weak = cx.entity().downgrade();
                    matched_dropdown_menu(
                        select_trigger_button("wf-insp-entry-stage-picker")
                            .w_full()
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text_caption())
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(trigger_lbl),
                                    )
                                    .child(
                                        icon(IconName::ChevronDown, 13.0)
                                            .flex_shrink_0()
                                            .text_color(c(TEXT_MUTED)),
                                    ),
                            ),
                        true,
                        296.0,
                        move |mut menu, _, _| {
                            for (val, lbl) in &stage_choices {
                                let val_c = val.clone();
                                let weak_c = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(lbl.clone())
                                        .checked(val == &cur_entry)
                                        .on_click(move |_, _, cx| {
                                            let _ = weak_c.update(cx, |app, cx| {
                                                if let Some(f) =
                                                    app.extensions.workflow_studio.as_mut()
                                                {
                                                    f.next_round_entry_stage_id = val_c.clone();
                                                    cx.notify();
                                                }
                                            });
                                        }),
                                );
                            }
                            menu
                        },
                    )
                    .into_any_element()
                };

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Sparkles, 14.0).text_color(c(trigger_dot)))
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("流程与闭环配置"),
                            ),
                    )
                    .when(!is_edit, |col| {
                        col.child(field(
                            "流程 ID",
                            Some("小写字母、数字、下划线或连字符"),
                            form_input(&self.extensions.workflow_inputs.id_input, false)
                                .into_any_element(),
                        ))
                    })
                    .child(field(
                        "流程名称",
                        None,
                        form_input(&self.extensions.workflow_inputs.name_input, false)
                            .into_any_element(),
                    ))
                    .child(field(
                        "流程简介",
                        None,
                        form_input(&self.extensions.workflow_inputs.desc_input, false)
                            .into_any_element(),
                    ))
                    .child(field(
                        "编排者角色",
                        Some("新建绑定该流程的会话时，主会话自动以此角色启动并协调阶段"),
                        orch_picker,
                    ))
                    .child(loop_toggle)
                    .when(form.loop_enabled, |col| {
                        col.child(field(
                            "下一轮迭代入口",
                            Some("第 2 轮起自动回到指定节点，跳过前置阶段可加快小步快跑"),
                            entry_stage_picker,
                        ))
                    })
                    .child(
                        div()
                            .p_3()
                            .rounded_lg()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(text_micro())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child("流程概览"),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!(
                                        "共 {} 个阶段 · {} 处人工闸门 · {}",
                                        form.stages.len(),
                                        manual_count,
                                        if form.loop_enabled {
                                            "支持多轮 Loop"
                                        } else {
                                            "单轮交付"
                                        }
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            WorkflowSelection::Stage(idx) => {
                let Some(st) = form.stages.get(idx) else {
                    return div().into_any_element();
                };
                let stage_count = form.stages.len();
                let cur_role_id = st.role_id.clone();
                let cur_role = roles.iter().find(|r| r.meta.id == cur_role_id);
                let role_label = cur_role
                    .map(|r| format!("{} ({})", r.meta.name, r.meta.id))
                    .unwrap_or_else(|| cur_role_id.clone());
                let role_dot = cur_role
                    .map(|r| role_color_token(r.meta.color))
                    .unwrap_or(ACCENT_BLUE);
                let role_items: Vec<(String, String)> = roles
                    .iter()
                    .map(|r| {
                        (
                            r.meta.id.clone(),
                            format!("{} · {} ({})", r.meta.name, r.meta.kind.label_zh(), r.meta.id),
                        )
                    })
                    .collect();
                let weak = cx.entity().downgrade();
                let role_picker = matched_dropdown_menu(
                    select_trigger_button(SharedString::from(format!("wf-insp-role-{idx}")))
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .child(
                                            div()
                                                .size(px(7.0))
                                                .rounded_full()
                                                .flex_shrink_0()
                                                .bg(c(role_dot)),
                                        )
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(text_caption())
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(role_label),
                                        ),
                                )
                                .child(
                                    icon(IconName::ChevronDown, 13.0)
                                        .flex_shrink_0()
                                        .text_color(c(TEXT_MUTED)),
                                ),
                        ),
                    true,
                    296.0,
                    move |mut menu, _, _| {
                        for (rid, lbl) in &role_items {
                            let rid_c = rid.clone();
                            let weak_c = weak.clone();
                            menu = menu.item(
                                PopupMenuItem::new(lbl.clone())
                                    .checked(rid == &cur_role_id)
                                    .on_click(move |_, _, cx| {
                                        let _ = weak_c.update(cx, |app, cx| {
                                            if let Some(f) =
                                                app.extensions.workflow_studio.as_mut()
                                                && let Some(s) = f.stages.get_mut(idx)
                                            {
                                                s.role_id = rid_c.clone();
                                                cx.notify();
                                            }
                                        });
                                    }),
                            );
                        }
                        menu.max_h(px(280.0)).scrollable(true)
                    },
                )
                .into_any_element();

                let gate_control = segmented_track()
                    .w_full()
                    .child(
                        segmented_item(
                            SharedString::from(format!("wf-insp-gate-auto-{idx}")),
                            st.gate_mode == GateMode::AutoAdvance,
                        )
                        .flex_1()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.extensions.workflow_studio.as_mut()
                                && let Some(s) = f.stages.get_mut(idx)
                            {
                                s.gate_mode = GateMode::AutoAdvance;
                                cx.notify();
                            }
                        }))
                        .child("自动推进"),
                    )
                    .child(
                        segmented_item(
                            SharedString::from(format!("wf-insp-gate-manual-{idx}")),
                            st.gate_mode == GateMode::ManualGate,
                        )
                        .flex_1()
                        .justify_center()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.extensions.workflow_studio.as_mut()
                                && let Some(s) = f.stages.get_mut(idx)
                            {
                                s.gate_mode = GateMode::ManualGate;
                                cx.notify();
                            }
                        }))
                        .child("人工确认"),
                    )
                    .into_any_element();

                let rework_control = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        compact_button(SharedString::from(format!("wf-insp-rw-dec-{idx}")))
                            .w(px(28.0))
                            .px_0()
                            .label("-")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut()
                                    && let Some(s) = f.stages.get_mut(idx)
                                {
                                    s.max_reworks = s.max_reworks.saturating_sub(1);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div()
                            .w(px(36.0))
                            .text_center()
                            .font_family("JetBrains Mono")
                            .text_size(text_ui())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("{} 次", st.max_reworks)),
                    )
                    .child(
                        compact_button(SharedString::from(format!("wf-insp-rw-inc-{idx}")))
                            .w(px(28.0))
                            .px_0()
                            .label("+")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut()
                                    && let Some(s) = f.stages.get_mut(idx)
                                {
                                    s.max_reworks = (s.max_reworks + 1).min(5);
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element();

                let rework_target_picker = {
                    let cur_target = st.rework_target_stage_id.clone();
                    let target_choices: Vec<(Option<String>, String)> =
                        std::iter::once((None, "自动（最近开发 / 上一阶段）".to_owned()))
                            .chain(form.stages.iter().enumerate().take(idx + 1).map(|(i, s)| {
                                let t = s.title_input.read(cx).value().trim().to_owned();
                                let base = if t.is_empty() {
                                    format!("阶段 {}", i + 1)
                                } else {
                                    t
                                };
                                let lbl = if i == idx {
                                    format!("回到本阶段重做 · {base}")
                                } else {
                                    format!("第 {} 阶段 · {base}", i + 1)
                                };
                                (Some(s.id.clone()), lbl)
                            }))
                            .collect();
                    let trigger_lbl = target_choices
                        .iter()
                        .find(|(id, _)| id == &cur_target)
                        .map(|(_, l)| l.clone())
                        .unwrap_or_else(|| "自动（最近开发 / 上一阶段）".to_owned());
                    let weak = cx.entity().downgrade();
                    matched_dropdown_menu(
                        select_trigger_button(SharedString::from(format!(
                            "wf-insp-rw-target-{idx}"
                        )))
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_PRIMARY))
                                        .child(trigger_lbl),
                                )
                                .child(
                                    icon(IconName::ChevronDown, 13.0)
                                        .flex_shrink_0()
                                        .text_color(c(TEXT_MUTED)),
                                ),
                        ),
                        true,
                        296.0,
                        move |mut menu, _, _| {
                            for (val, lbl) in &target_choices {
                                let val_c = val.clone();
                                let weak_c = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(lbl.clone())
                                        .checked(val == &cur_target)
                                        .on_click(move |_, _, cx| {
                                            let _ = weak_c.update(cx, |app, cx| {
                                                if let Some(f) =
                                                    app.extensions.workflow_studio.as_mut()
                                                    && let Some(s) = f.stages.get_mut(idx)
                                                {
                                                    s.rework_target_stage_id = val_c.clone();
                                                    cx.notify();
                                                }
                                            });
                                        }),
                                );
                            }
                            menu
                        },
                    )
                    .into_any_element()
                };

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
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
                                    .gap_2()
                                    .child(
                                        div()
                                            .size(px(8.0))
                                            .rounded_full()
                                            .bg(c(role_dot)),
                                    )
                                    .child(
                                        div()
                                            .text_size(text_ui())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c(TEXT_PRIMARY))
                                            .child(format!("阶段 {:02} 属性", idx + 1)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(idx > 0, |r| {
                                        r.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("wf-insp-prev-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("前移阶段"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.move_workflow_stage(idx, idx - 1, cx);
                                            }))
                                            .child(icon(IconName::ArrowLeft, 12.5)),
                                        )
                                    })
                                    .when(idx + 1 < stage_count, |r| {
                                        r.child(
                                            icon_action_trigger(
                                                SharedString::from(format!("wf-insp-next-{idx}")),
                                                false,
                                            )
                                            .tooltip(tip("后移阶段"))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.move_workflow_stage(idx, idx + 1, cx);
                                            }))
                                            .child(icon(IconName::ArrowRight, 12.5)),
                                        )
                                    }),
                            ),
                    )
                    .child(field(
                        "阶段名称",
                        None,
                        form_input(&st.title_input, false).into_any_element(),
                    ))
                    .child(field(
                        "执行角色",
                        Some("该阶段会自动创建/复用绑定该角色的常驻子会话"),
                        role_picker,
                    ))
                    .child(field(
                        "完成闸门",
                        Some(if st.gate_mode == GateMode::ManualGate {
                            "阶段完成后暂停，等待你在右侧看板确认通过或打回"
                        } else {
                            "阶段通过后自动流转至下一阶段"
                        }),
                        gate_control,
                    ))
                    .child(field(
                        "打回回退目标（返工 Loop）",
                        Some("该阶段未通过或被人工打回时，自动回退到此节点重新执行"),
                        rework_target_picker,
                    ))
                    .child(field(
                        "最大返工次数",
                        Some("超过上限后自动暂停交由人工裁决，防止死循环"),
                        rework_control,
                    ))
                    .child(field(
                        "默认交付物文件名",
                        Some("保存在独立迭代产物目录，不污染项目 Git 仓库"),
                        form_input(&st.artifact_input, false).into_any_element(),
                    ))
                    .when(stage_count > 1, |col| {
                        col.child(
                            div()
                                .pt_3()
                                .border_t_1()
                                .border_color(c(BORDER_SUBTLE))
                                .child(
                                    compact_danger_button(SharedString::from(format!(
                                        "wf-insp-del-{idx}"
                                    )))
                                    .w_full()
                                    .icon(IconName::Trash)
                                    .label("删除此阶段")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_workflow_stage(idx, cx);
                                    })),
                                ),
                        )
                    })
                    .into_any_element()
            }
        };

        div()
            .w(px(336.0))
            .flex_shrink_0()
            .h_full()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("wf-inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().w_full().p_4().child(body)),
            )
            .into_any_element()
    }
}
