//! Railway-inspired Visual Workflow Canvas + Right Property Inspector.
//!
//! Design language:
//! - Whisper-quiet dark/light dot-matrix canvas with true 2D camera panning (mouse wheel,
//!   trackpad 2D scroll, click-drag pan) and zero negative-overflow clipping.
//! - Calm architectural service-style stage cards (1px hairline border, clean 3-line hierarchy,
//!   monochrome/single-dot accents, Railway-style bottom status strip, zero clipped port dots).
//! - Smooth dashed cubic-bezier connectors (`PathBuilder::cubic_bezier_to` + `dash_array`) for
//!   forward links, explicit rework return loops, and the outer multi-round business Loop arch,
//!   with opaque `BG_CANVAS` pill masks so wires never slice through text.

use aio_workbench::{GateMode, RoleDefinition, RoleKind, RoleScope};
use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill, hsla,
    point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::Sizable as _;
use gpui_component::menu::PopupMenuItem;
use gpui_component::switch::Switch;

use super::roles::{role_color_token, role_mode_label};
use super::workflows::{WorkflowFormState, WorkflowLayoutDir, WorkflowSelection};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED_BG, ACCENT_RED_BORDER,
    ACCENT_RED_TEXT, BG_CANVAS, BG_CARD, BG_FLOAT, BG_HOVER, BG_INPUT, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, IconName, RADIUS_MD, SUBBAR_HEIGHT, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
    agent_icon, c, compact_button, compact_danger_button, compact_primary_button, icon,
    is_light_theme, matched_dropdown_menu, text_caption, text_micro, text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, card_shadow, icon_action_trigger, popover_shadow, segmented_item,
    segmented_track, select_trigger_button,
};
use crate::views::modals::form_input;

const H_NODE_W: f32 = 232.0;
const H_EDGE_W: f32 = 72.0;
const H_END_W: f32 = 186.0;
const CANVAS_PAD_X: f32 = 56.0;
const CANVAS_PAD_Y: f32 = 44.0;
const MIN_ZOOM: f32 = 0.55;
const MAX_ZOOM: f32 = 1.50;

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
            .child(div().size(px(7.0)).rounded_full().bg(c(self.dot_color)))
            .child(
                div()
                    .text_size(text_caption())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(TEXT_PRIMARY))
                    .child(format!("{:02} {}", self.index + 1, self.title)),
            )
    }
}

fn role_kind_icon(kind: RoleKind) -> IconName {
    match kind {
        RoleKind::Coordinator => IconName::Sparkles,
        RoleKind::Worker => IconName::Code,
        RoleKind::Reviewer => IconName::ShieldCheck,
    }
}

/// Only explicit `rework_target_stage_id` (with `max_reworks > 0`) renders a return curve on the
/// canvas, keeping the graph clean and intentional rather than cluttered with auto-generated lines.
fn explicit_rework_target(form: &WorkflowFormState, stage_idx: usize) -> Option<usize> {
    let st = form.stages.get(stage_idx)?;
    if st.max_reworks == 0 {
        return None;
    }
    let explicit_id = st.rework_target_stage_id.as_deref()?;
    let pos = form
        .stages
        .iter()
        .position(|s| s.id.eq_ignore_ascii_case(explicit_id))?;
    (pos <= stage_idx).then_some(pos)
}

/// Whisper-quiet Railway-style dot matrix that moves and scales seamlessly with camera pan & zoom.
fn render_dot_grid_background(
    pan: (f32, f32),
    zoom: f32,
    viewport_origin: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
) -> AnyElement {
    let dot_color = if is_light_theme() {
        hsla(220.0 / 360.0, 0.10, 0.64, 0.24)
    } else {
        hsla(220.0 / 360.0, 0.10, 0.56, 0.11)
    };
    canvas(
        move |bounds, _, _| {
            viewport_origin.set((f32::from(bounds.origin.x), f32::from(bounds.origin.y)));
        },
        move |bounds, _, window, _| {
            let spacing = (22.0_f32 * zoom).clamp(12.0, 38.0);
            let dot_sz = px((1.5 * zoom).clamp(1.0, 2.5));
            let ox = (CANVAS_PAD_X + pan.0).rem_euclid(spacing);
            let oy = (CANVAS_PAD_Y + pan.1).rem_euclid(spacing);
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

/// Calm Railway-style dashed forward connector with an opaque `+` insert node on hover/rest.
fn render_flow_edge(
    edge_id: SharedString,
    horizontal: bool,
    zoom: f32,
    is_manual_gate: bool,
    insert_index: usize,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let wire_color = if is_manual_gate {
        hsla(38.0 / 360.0, 0.72, 0.56, 0.55)
    } else if is_light_theme() {
        hsla(220.0 / 360.0, 0.12, 0.52, 0.55)
    } else {
        hsla(220.0 / 360.0, 0.14, 0.58, 0.32)
    };
    let edge_w = if horizontal { H_EDGE_W * zoom } else { 44.0 * zoom };
    let edge_h = if horizontal { 44.0 * zoom } else { 58.0 * zoom };
    let btn_sz = (22.0 * zoom).clamp(16.0, 28.0);
    let dash = (4.0 * zoom).clamp(2.5, 6.0);

    let wire = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let bw: f32 = bounds.size.width.into();
            let bh: f32 = bounds.size.height.into();
            let head_len = (6.5 * zoom).clamp(4.5, 9.0);
            let head_half = (3.8 * zoom).clamp(2.6, 5.5);

            let mut stroke = PathBuilder::stroke(px((1.5 * zoom).clamp(1.1, 2.2)))
                .dash_array(&[px(dash), px(dash)]);
            let mut arrow = PathBuilder::fill();
            if horizontal {
                let cy = by + bh * 0.5;
                let x0 = bx + 2.0;
                let x1 = bx + bw - head_len;
                stroke.move_to(point(px(x0), px(cy)));
                stroke.line_to(point(px(x1), px(cy)));
                arrow.move_to(point(px(bx + bw - 1.0), px(cy)));
                arrow.line_to(point(px(x1 - 1.0), px(cy - head_half)));
                arrow.line_to(point(px(x1 - 1.0), px(cy + head_half)));
                arrow.close();
            } else {
                let cx_mid = bx + bw * 0.5;
                let y0 = by + 2.0;
                let y1 = by + bh - head_len;
                stroke.move_to(point(px(cx_mid), px(y0)));
                stroke.line_to(point(px(cx_mid), px(y1)));
                arrow.move_to(point(px(cx_mid), px(by + bh - 1.0)));
                arrow.line_to(point(px(cx_mid - head_half), px(y1 - 1.0)));
                arrow.line_to(point(px(cx_mid + head_half), px(y1 - 1.0)));
                arrow.close();
            }
            if let Ok(path) = stroke.build() {
                window.paint_path(path, wire_color);
            }
            if let Ok(head) = arrow.build() {
                window.paint_path(head, wire_color);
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
        // Opaque BG_CANVAS circle cleanly masks the dashed wire behind the `+` button
        .child(
            div()
                .id(edge_id)
                .relative()
                .size(px(btn_sz))
                .rounded_full()
                .bg(c(BG_CANVAS))
                .border_1()
                .border_color(c(if is_manual_gate {
                    BORDER_STRONG
                } else {
                    BORDER_SUBTLE
                }))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(c(BG_CARD))
                        .border_color(c(ACCENT_BLUE))
                        .text_color(c(ACCENT_BLUE))
                })
                .tooltip(tip(if is_manual_gate {
                    "人工确认闸门 · 点击在此处插入阶段"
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
                .child(icon(IconName::Plus, (11.0 * zoom).clamp(8.5, 14.0)).text_color(c(TEXT_MUTED))),
        )
        .into_any_element()
}

/// Smooth dashed cubic-bezier arch above the horizontal row representing the outer multi-round
/// business iteration Loop (`本轮验收` ──↺──▶ `编排者` or configured entry stage).
fn render_outer_loop_band(
    total_w: f32,
    entry_x: f32,
    end_x: f32,
    zoom: f32,
    entry_label: String,
    highlighted: bool,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let band_h = 74.0_f32 * zoom;
    let stroke_color = if highlighted {
        c(ACCENT_BLUE)
    } else if is_light_theme() {
        hsla(217.0 / 360.0, 0.70, 0.50, 0.45)
    } else {
        hsla(217.0 / 360.0, 0.78, 0.64, 0.36)
    };

    let arc_canvas = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let y_bot = by + band_h;
            let y_arch = by + 22.0 * zoom;
            let x_from = bx + end_x;
            let x_to = bx + entry_x;
            let r = (24.0_f32 * zoom).min((x_from - x_to).abs() * 0.25);

            let mut stroke = PathBuilder::stroke(px(
                (if highlighted { 1.8 } else { 1.4 } * zoom).clamp(1.1, 2.4),
            ))
            .dash_array(&[px(5.0 * zoom), px(4.0 * zoom)]);
            stroke.move_to(point(px(x_from), px(y_bot - 2.0)));
            stroke.line_to(point(px(x_from), px(y_arch + r)));
            stroke.cubic_bezier_to(
                point(px(x_from - r), px(y_arch)),
                point(px(x_from), px(y_arch + r * 0.35)),
                point(px(x_from - r * 0.35), px(y_arch)),
            );
            stroke.line_to(point(px(x_to + r), px(y_arch)));
            stroke.cubic_bezier_to(
                point(px(x_to), px(y_arch + r)),
                point(px(x_to + r * 0.35), px(y_arch)),
                point(px(x_to), px(y_arch + r * 0.35)),
            );
            stroke.line_to(point(px(x_to), px(y_bot - 8.0 * zoom)));

            let mut arrow = PathBuilder::fill();
            arrow.move_to(point(px(x_to), px(y_bot - 1.0)));
            arrow.line_to(point(px(x_to - 4.0 * zoom), px(y_bot - 9.0 * zoom)));
            arrow.line_to(point(px(x_to + 4.0 * zoom), px(y_bot - 9.0 * zoom)));
            arrow.close();

            if let Ok(path) = stroke.build() {
                window.paint_path(path, stroke_color);
            }
            if let Ok(head) = arrow.build() {
                window.paint_path(head, stroke_color);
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
                .absolute()
                .top(px(9.0 * zoom))
                .left(px(entry_x))
                .w(px((end_x - entry_x).max(160.0 * zoom)))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id("wf-canvas-outer-loop-pill")
                        .h(px((26.0 * zoom).clamp(20.0, 32.0)))
                        .px(px(12.0 * zoom))
                        .rounded_full()
                        .bg(c(BG_CANVAS))
                        .border_1()
                        .border_color(c(if highlighted {
                            ACCENT_BLUE
                        } else {
                            BORDER_STRONG
                        }))
                        .cursor_pointer()
                        .hover(|s| s.border_color(c(ACCENT_BLUE)).bg(c(BG_CARD)))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .text_size(px((11.0 * zoom).clamp(9.0, 14.0)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(if highlighted {
                            ACCENT_BLUE
                        } else {
                            TEXT_SECONDARY
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                f.selection = WorkflowSelection::Orchestrator;
                                cx.notify();
                            }
                        }))
                        .child(
                            icon(IconName::RefreshCw, (11.0 * zoom).clamp(9.0, 14.0))
                                .text_color(c(ACCENT_BLUE)),
                        )
                        .child(format!("迭代闭环 Loop → {entry_label}")),
                ),
        )
        .into_any_element()
}

struct ReworkArcSpec {
    from_idx: usize,
    from_x: f32,
    to_x: f32,
    label: String,
    lane: usize,
    highlighted: bool,
}

/// Renders refined, calm cubic-bezier dashed return curves beneath the horizontal stage row for
/// explicit quality-gate rework loops. Opaque `BG_CANVAS` pills cleanly mask the wire behind text.
fn render_rework_loops_band(
    total_w: f32,
    zoom: f32,
    arcs: Vec<ReworkArcSpec>,
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let lane_h = 46.0_f32 * zoom;
    let band_h = (arcs.len() as f32 * lane_h) + 22.0 * zoom;
    let muted_amber = if is_light_theme() {
        hsla(36.0 / 360.0, 0.62, 0.44, 0.46)
    } else {
        hsla(38.0 / 360.0, 0.65, 0.56, 0.34)
    };
    let active_amber = c(ACCENT_AMBER);
    let draw_specs: Vec<(f32, f32, usize, bool)> = arcs
        .iter()
        .map(|a| (a.from_x, a.to_x, a.lane, a.highlighted))
        .collect();

    let arcs_canvas = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            for &(from_x, to_x, lane, highlighted) in &draw_specs {
                let col = if highlighted {
                    active_amber
                } else {
                    muted_amber
                };
                let y_lane = by + 34.0 * zoom + (lane as f32 * lane_h);
                let x_from = bx + from_x;
                let x_to = bx + to_x;
                let mut stroke = PathBuilder::stroke(px(
                    (if highlighted { 1.75 } else { 1.35 } * zoom).clamp(1.0, 2.3),
                ))
                .dash_array(&[px(4.5 * zoom), px(4.0 * zoom)]);

                if (x_from - x_to).abs() < 4.0 {
                    let half = 42.0 * zoom;
                    let r = 14.0 * zoom;
                    stroke.move_to(point(px(x_from + half), px(by + 2.0)));
                    stroke.line_to(point(px(x_from + half), px(y_lane - r)));
                    stroke.cubic_bezier_to(
                        point(px(x_from + half - r), px(y_lane)),
                        point(px(x_from + half), px(y_lane - r * 0.35)),
                        point(px(x_from + half - r * 0.35), px(y_lane)),
                    );
                    stroke.line_to(point(px(x_from - half + r), px(y_lane)));
                    stroke.cubic_bezier_to(
                        point(px(x_from - half), px(y_lane - r)),
                        point(px(x_from - half + r * 0.35), px(y_lane)),
                        point(px(x_from - half), px(y_lane - r * 0.35)),
                    );
                    stroke.line_to(point(px(x_from - half), px(by + 8.0 * zoom)));

                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(point(px(x_from - half), px(by + 1.0)));
                    arrow.line_to(point(px(x_from - half - 3.8 * zoom), px(by + 8.5 * zoom)));
                    arrow.line_to(point(px(x_from - half + 3.8 * zoom), px(by + 8.5 * zoom)));
                    arrow.close();
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, col);
                    }
                    if let Ok(head) = arrow.build() {
                        window.paint_path(head, col);
                    }
                } else {
                    let offset = (lane as f32) * 14.0 * zoom;
                    let x_start = x_from + offset;
                    let x_end = x_to - offset;
                    let r = (18.0_f32 * zoom).min((x_start - x_end).abs() * 0.25);

                    stroke.move_to(point(px(x_start), px(by + 2.0)));
                    stroke.line_to(point(px(x_start), px(y_lane - r)));
                    stroke.cubic_bezier_to(
                        point(px(x_start - r), px(y_lane)),
                        point(px(x_start), px(y_lane - r * 0.35)),
                        point(px(x_start - r * 0.35), px(y_lane)),
                    );
                    stroke.line_to(point(px(x_end + r), px(y_lane)));
                    stroke.cubic_bezier_to(
                        point(px(x_end), px(y_lane - r)),
                        point(px(x_end + r * 0.35), px(y_lane)),
                        point(px(x_end), px(y_lane - r * 0.35)),
                    );
                    stroke.line_to(point(px(x_end), px(by + 8.0 * zoom)));

                    let mut arrow = PathBuilder::fill();
                    arrow.move_to(point(px(x_end), px(by + 1.0)));
                    arrow.line_to(point(px(x_end - 3.8 * zoom), px(by + 8.5 * zoom)));
                    arrow.line_to(point(px(x_end + 3.8 * zoom), px(by + 8.5 * zoom)));
                    arrow.close();
                    if let Ok(path) = stroke.build() {
                        window.paint_path(path, col);
                    }
                    if let Ok(head) = arrow.build() {
                        window.paint_path(head, col);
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
        let span_left = arc.to_x.min(arc.from_x);
        let span_w = (arc.from_x - arc.to_x).abs().max(150.0 * zoom);
        let top_y = 22.0 * zoom + (arc.lane as f32 * lane_h);
        let from_idx = arc.from_idx;
        let highlighted = arc.highlighted;
        container = container.child(
            div()
                .absolute()
                .top(px(top_y))
                .left(px(span_left))
                .w(px(span_w))
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(SharedString::from(format!("wf-rework-pill-{from_idx}")))
                        .h(px((24.0 * zoom).clamp(18.0, 30.0)))
                        .px(px(10.0 * zoom))
                        .rounded_full()
                        .bg(c(BG_CANVAS))
                        .border_1()
                        .border_color(c(if highlighted {
                            ACCENT_AMBER
                        } else {
                            BORDER_STRONG
                        }))
                        .cursor_pointer()
                        .hover(|s| s.border_color(c(ACCENT_AMBER)).bg(c(BG_CARD)))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px((11.0 * zoom).clamp(9.0, 14.0)))
                        .text_color(c(if highlighted {
                            ACCENT_AMBER
                        } else {
                            TEXT_SECONDARY
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                f.selection = WorkflowSelection::Stage(from_idx);
                                cx.notify();
                            }
                        }))
                        .child(
                            icon(IconName::Undo2, (10.5 * zoom).clamp(8.5, 13.5)).text_color(c(
                                if highlighted { ACCENT_AMBER } else { TEXT_MUTED },
                            )),
                        )
                        .child(arc.label),
                ),
        );
    }

    container.into_any_element()
}

impl AioApp {
    /// Railway-inspired Workflow Studio: full-bleed dot-grid canvas with smooth 2D pan/scroll
    /// on the left + clean docked Property Inspector on the right.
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
        let is_panned = form.pan_offset.0.abs() > 1.0
            || form.pan_offset.1.abs() > 1.0
            || (form.zoom - 1.0).abs() > 0.01;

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
                            .child(icon(IconName::ListTree, 14.0).text_color(c(TEXT_SECONDARY)))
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
                                                f.zoom = 1.0;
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
            // Split Main Stage: Railway Canvas (Left) + Property Inspector (Right)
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
        let z = form.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let zoom_pct = (z * 100.0).round() as i32;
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
        let scaled_node_w = H_NODE_W * z;
        let scaled_edge_w = H_EDGE_W * z;
        let scaled_stride = scaled_node_w + scaled_edge_w;
        let scaled_end_w = H_END_W * z;
        let node_width = if horizontal { scaled_node_w } else { 328.0 * z };
        let card_radius = px((12.0 * z).clamp(7.0, 16.0));
        let card_px = px(14.0 * z);
        let card_py = px(12.0 * z);
        let card_footer_py = px(8.0 * z);
        let icon_box_sz = px((30.0 * z).clamp(20.0, 42.0));
        let icon_sz = (14.0 * z).clamp(10.0, 20.0);
        let title_sz = px((13.0 * z).clamp(9.5, 18.0));
        let micro_sz = px((11.0 * z).clamp(8.5, 14.5));
        let dot_sz = px((6.0 * z).clamp(4.5, 8.5));

        // 1. Start / Orchestrator Service Card (Railway-style quiet architecture card)
        let orch_node = div()
            .id("wf-canvas-node-orch")
            .w(px(node_width))
            .flex_shrink_0()
            .rounded(card_radius)
            .bg(c(BG_CARD))
            .border_1()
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
            .child(
                div()
                    .px(card_px)
                    .py(card_py)
                    .flex()
                    .items_center()
                    .gap(px(10.0 * z))
                    .child(
                        div()
                            .size(icon_box_sz)
                            .rounded(px((8.0 * z).clamp(5.0, 12.0)))
                            .flex_shrink_0()
                            .bg(c(BG_INPUT))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(IconName::Sparkles, icon_sz).text_color(c(orch_color))),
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
                                    .truncate()
                                    .text_size(title_sz)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(wf_title),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(micro_sz)
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("编排者 · {orch_name}")),
                            ),
                    ),
            )
            .child(
                div()
                    .px(card_px)
                    .py(card_footer_py)
                    .border_t_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0 * z))
                            .child(div().size(dot_sz).rounded_full().bg(c(orch_color)))
                            .child(
                                div()
                                    .text_size(micro_sz)
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(if form.loop_enabled {
                                        "多轮 Loop 编排"
                                    } else {
                                        "单轮流程编排"
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .font_family("JetBrains Mono")
                            .text_size(micro_sz)
                            .text_color(c(TEXT_MUTED))
                            .child(format!("{} stages", form.stages.len())),
                    ),
            );

        // 2. Stage Cards + Dashed Connectors
        let mut graph_items: Vec<AnyElement> = Vec::new();
        graph_items.push(orch_node.into_any_element());
        graph_items.push(render_flow_edge(
            SharedString::from("wf-edge-insert-0"),
            horizontal,
            z,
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
            let role_icon = role
                .map(|r| role_kind_icon(r.meta.kind))
                .unwrap_or(IconName::Bot);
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

            let mut meta_parts = vec![role_name.clone()];
            if let Some(mode) = role.and_then(|r| r.meta.mode.as_deref()) {
                meta_parts.push(role_mode_label(mode).to_owned());
            }
            let meta_line = meta_parts.join(" · ");

            let stage_node = div()
                .id(SharedString::from(format!("wf-canvas-stage-{idx}")))
                .w(px(node_width))
                .flex_shrink_0()
                .rounded(card_radius)
                .bg(c(BG_CARD))
                .border_1()
                .border_color(c(if selected {
                    ACCENT_BLUE
                } else {
                    BORDER_STRONG
                }))
                .shadow(card_shadow())
                .cursor_pointer()
                .hover(|s| s.border_color(c(if selected { ACCENT_BLUE } else { TEXT_MUTED })))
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
                .child(
                    div()
                        .px(card_px)
                        .py(card_py)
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
                                .gap(px(10.0 * z))
                                .child(
                                    div()
                                        .size(icon_box_sz)
                                        .rounded(px((8.0 * z).clamp(5.0, 12.0)))
                                        .flex_shrink_0()
                                        .bg(c(BG_INPUT))
                                        .border_1()
                                        .border_color(c(BORDER_SUBTLE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(role_icon, icon_sz).text_color(c(role_color))),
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
                                                .truncate()
                                                .text_size(title_sz)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(c(TEXT_PRIMARY))
                                                .child(st_title),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .min_w_0()
                                                .when_some(
                                                    role.and_then(|r| r.meta.agent),
                                                    |row, a| {
                                                        row.child(agent_icon(
                                                            a,
                                                            (11.0 * z).clamp(8.5, 14.5),
                                                        ))
                                                    },
                                                )
                                                .child(
                                                    div()
                                                        .truncate()
                                                        .text_size(micro_sz)
                                                        .text_color(c(TEXT_MUTED))
                                                        .child(meta_line),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family("JetBrains Mono")
                                .text_size(micro_sz)
                                .text_color(c(TEXT_MUTED))
                                .child(format!("{:02}", idx + 1)),
                        ),
                )
                .child(
                    div()
                        .px(card_px)
                        .py(card_footer_py)
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0 * z))
                                .child(div().size(dot_sz).rounded_full().bg(c(if is_manual {
                                    ACCENT_AMBER
                                } else {
                                    ACCENT_GREEN
                                })))
                                .child(
                                    div()
                                        .text_size(micro_sz)
                                        .text_color(c(if is_manual {
                                            ACCENT_AMBER
                                        } else {
                                            TEXT_SECONDARY
                                        }))
                                        .child(if is_manual { "人工确认" } else { "自动推进" }),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_family("JetBrains Mono")
                                .text_size(micro_sz)
                                .text_color(c(TEXT_MUTED))
                                .child(if st_artifact.is_empty() {
                                    "auto.md".to_owned()
                                } else {
                                    st_artifact
                                }),
                        ),
                );

            graph_items.push(stage_node.into_any_element());
            graph_items.push(render_flow_edge(
                SharedString::from(format!("wf-edge-insert-{}", idx + 1)),
                horizontal,
                z,
                is_manual,
                idx + 1,
                cx,
            ));
        }

        // 3. Terminal Checkpoint / Loop Card
        let end_node = div()
            .id("wf-canvas-node-end")
            .w(px(if horizontal { scaled_end_w } else { 248.0 * z }))
            .flex_shrink_0()
            .rounded(card_radius)
            .bg(c(BG_CARD))
            .border_1()
            .border_color(c(if orch_selected {
                ACCENT_BLUE
            } else {
                BORDER_STRONG
            }))
            .shadow(card_shadow())
            .cursor_pointer()
            .hover(|s| s.border_color(c(ACCENT_GREEN)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    f.selection = WorkflowSelection::Orchestrator;
                    cx.notify();
                }
            }))
            .px(card_px)
            .py(card_py)
            .flex()
            .items_center()
            .gap(px(10.0 * z))
            .child(
                div()
                    .size(icon_box_sz)
                    .rounded(px((8.0 * z).clamp(5.0, 12.0)))
                    .flex_shrink_0()
                    .bg(c(BG_INPUT))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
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
                            icon_sz,
                        )
                        .text_color(c(ACCENT_GREEN)),
                    ),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(title_sz)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(TEXT_PRIMARY))
                            .child(if form.loop_enabled {
                                "本轮验收"
                            } else {
                                "交付完成"
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(micro_sz)
                            .text_color(c(TEXT_MUTED))
                            .child(if form.loop_enabled {
                                "进入下一轮 Loop"
                            } else {
                                "单轮结束"
                            }),
                    ),
            );
        graph_items.push(end_node.into_any_element());

        let n = form.stages.len();
        let total_w = (1 + n) as f32 * scaled_stride + scaled_end_w;

        let graph_flow = if horizontal {
            let end_x = (1 + n) as f32 * scaled_stride + scaled_end_w * 0.5;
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
                    (
                        scaled_node_w * 0.5 + (1 + entry_idx) as f32 * scaled_stride,
                        label,
                    )
                }
                None => (scaled_node_w * 0.5, "编排者 / 第 1 阶段".to_owned()),
            };

            let mut rework_arcs = Vec::new();
            for (idx, st) in form.stages.iter().enumerate() {
                if let Some(target_idx) = explicit_rework_target(form, idx) {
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
                        from_x: scaled_node_w * 0.5 + (1 + idx) as f32 * scaled_stride,
                        to_x: scaled_node_w * 0.5 + (1 + target_idx) as f32 * scaled_stride,
                        label: format!("打回 → {target_title} (≤{})", st.max_reworks),
                        lane,
                        highlighted: form.selection == WorkflowSelection::Stage(idx),
                    });
                }
            }

            div()
                .w(px(total_w))
                .flex()
                .flex_col()
                .items_start()
                .when(form.loop_enabled, |col| {
                    col.child(render_outer_loop_band(
                        total_w,
                        entry_x,
                        end_x,
                        z,
                        entry_label,
                        orch_selected,
                        cx,
                    ))
                })
                .child(div().flex().flex_row().items_center().children(graph_items))
                .when(!rework_arcs.is_empty(), |col| {
                    col.child(render_rework_loops_band(total_w, z, rework_arcs, cx))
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
                            .mt_4()
                            .px_3()
                            .py_1p5()
                            .rounded_full()
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_STRONG))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_size(micro_sz)
                            .text_color(c(TEXT_SECONDARY))
                            .child(icon(IconName::RefreshCw, 11.0).text_color(c(ACCENT_BLUE)))
                            .child(format!("迭代闭环 Loop：验收后回到「{entry_label}」开启下一轮")),
                    )
                })
        };

        let viewport_origin = std::rc::Rc::clone(&form.viewport_origin);

        // True Railway 2D Camera Canvas:
        // - Mouse wheel zooms smoothly anchored at the cursor (`55% .. 150%`)
        // - Drag empty canvas pans freely in 2D
        div()
            .id("wf-canvas-stage-viewport")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .overflow_hidden()
            .cursor_grab()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                let delta = ev.delta.pixel_delta(px(36.0));
                let dx = f32::from(delta.x);
                let dy = f32::from(delta.y);
                if dx.abs() < 0.01 && dy.abs() < 0.01 {
                    return;
                }
                cx.stop_propagation();
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    if dy.abs() >= dx.abs() && dy.abs() > 0.01 {
                        // Mouse wheel zooms smoothly anchored around the pointer position
                        // (proportional notches keep both discrete mouse wheels and trackpads silky)
                        let old_z = f.zoom;
                        let notches = (dy / 108.0).clamp(-1.5, 1.5);
                        let factor = 1.12_f32.powf(notches);
                        let new_z = (old_z * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                        if (new_z - old_z).abs() > 0.001 {
                            let (vx, vy) = f.viewport_origin.get();
                            let mx = f32::from(ev.position.x) - vx - CANVAS_PAD_X;
                            let my = f32::from(ev.position.y) - vy - CANVAS_PAD_Y;
                            let ratio = new_z / old_z;
                            f.pan_offset.0 =
                                (mx - (mx - f.pan_offset.0) * ratio).clamp(-2200.0, 800.0);
                            f.pan_offset.1 =
                                (my - (my - f.pan_offset.1) * ratio).clamp(-1600.0, 600.0);
                            f.zoom = new_z;
                            cx.notify();
                        }
                    } else if dx.abs() > 0.01 {
                        // Horizontal trackpad swipe pans horizontally
                        f.pan_offset.0 = (f.pan_offset.0 + dx).clamp(-2200.0, 800.0);
                        cx.notify();
                    }
                }
            }))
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
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if let Some(f) = this.extensions.workflow_studio.as_mut()
                    && let Some(((start_x, start_y), (base_x, base_y))) = f.pan_drag_origin
                {
                    if ev.dragging() {
                        let cur_x: f32 = ev.position.x.into();
                        let cur_y: f32 = ev.position.y.into();
                        f.pan_offset = (
                            (base_x + (cur_x - start_x)).clamp(-2200.0, 800.0),
                            (base_y + (cur_y - start_y)).clamp(-1600.0, 600.0),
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
            // Quiet dot-grid canvas layer + viewport origin tracker
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(render_dot_grid_background(pan, z, viewport_origin)),
            )
            // Positioned node graph layer
            .child(
                div()
                    .absolute()
                    .left(px(CANVAS_PAD_X + pan.0))
                    .top(px(CANVAS_PAD_Y + pan.1))
                    .child(graph_flow),
            )
            // Railway-style minimal floating bottom-left hint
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
                    .child("滚轮缩放画布 · 拖拽空白处平移 · 点击节点编辑 · 拖拽卡片调序"),
            )
            // Railway-style floating bottom-right Zoom & Reset control bar
            .child(
                div()
                    .absolute()
                    .bottom(px(14.0))
                    .right(px(14.0))
                    .p_1()
                    .rounded_lg()
                    .bg(c(BG_PANEL))
                    .border_1()
                    .border_color(c(BORDER_SUBTLE))
                    .shadow(card_shadow())
                    .flex()
                    .items_center()
                    .gap_1()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .id("wf-zoom-out-btn")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("缩小画布"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.zoom = (f.zoom - 0.1).clamp(MIN_ZOOM, MAX_ZOOM);
                                    cx.notify();
                                }
                            }))
                            .child(icon(IconName::Minus, 12.5).text_color(c(TEXT_SECONDARY))),
                    )
                    .child(
                        div()
                            .id("wf-zoom-reset-btn")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .font_family("JetBrains Mono")
                            .text_size(text_micro())
                            .text_color(c(TEXT_PRIMARY))
                            .tooltip(tip("点击复位到 100% 并回到起点"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.zoom = 1.0;
                                    f.pan_offset = (0.0, 0.0);
                                    cx.notify();
                                }
                            }))
                            .child(format!("{zoom_pct}%")),
                    )
                    .child(
                        div()
                            .id("wf-zoom-in-btn")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("放大画布"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.zoom = (f.zoom + 0.1).clamp(MIN_ZOOM, MAX_ZOOM);
                                    cx.notify();
                                }
                            }))
                            .child(icon(IconName::Plus, 12.5).text_color(c(TEXT_SECONDARY))),
                    ),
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
                        std::iter::once((None, "不绘制显式回退（按默认规则）".to_owned()))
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
                        .unwrap_or_else(|| "不绘制显式回退（按默认规则）".to_owned());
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
                                    .child(div().size(px(8.0)).rounded_full().bg(c(role_dot)))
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
                        Some("设置显式回退节点后会在画布下方绘制虚线回退曲线"),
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
            .w(px(328.0))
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
