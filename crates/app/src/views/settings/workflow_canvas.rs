//! Railway-inspired Interactive 2D Workflow Canvas + Right Property Inspector.
//!
//! Interaction & visual design:
//! - True world-space 2D coordinate system (`world <-> viewport` transform shared by pan,
//!   cursor-anchored mouse wheel zoom, free node dragging, magnetic port wire-dragging, and
//!   one-click auto-layout / fit-to-view).
//! - Drag empty canvas (or middle-click) to pan; scroll wheel to zoom smoothly anchored at the
//!   pointer (`45% ~ 160%`).
//! - Drag any card body freely across the 2D canvas with all cubic-bezier connectors dynamically
//!   following in real time; click a card to inspect/edit its properties on the right.
//! - Drag directly from a stage's bottom/right port handle to an earlier/current stage to wire a
//!   rework return Loop, or drag from `本轮验收`'s top/right port handle to `编排者`/any stage to
//!   wire the outer multi-round business Loop; click `×` on any Loop pill to disconnect inline.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;

use aio_workbench::{GateMode, RoleDefinition, RoleKind, RoleScope};
use gpui::{
    AnyElement, Context, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, canvas, div, fill, hsla, point,
    prelude::FluentBuilder as _, px, size,
};
use gpui_component::Sizable as _;
use gpui_component::menu::PopupMenuItem;
use gpui_component::switch::Switch;

use super::roles::{role_color_token, role_mode_label};
use super::workflows::{
    CANVAS_KEY_END, CANVAS_KEY_ORCHESTRATOR, CanvasInteraction, CanvasNodeId, WireDragOp,
    WorkflowFormState, WorkflowLayoutDir, WorkflowSelection, WorkflowStageDraft, set_forward_link,
    traverse_linked_stage_indices,
};
use crate::app_view::AioApp;
use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_GREEN, ACCENT_RED,
    ACCENT_RED_BG, ACCENT_RED_BORDER, ACCENT_RED_TEXT, BG_CANVAS, BG_CARD, BG_FLOAT, BG_HOVER,
    BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, SUBBAR_HEIGHT,
    TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, agent_icon, c, compact_button, compact_danger_button,
    compact_primary_button, icon, is_light_theme, matched_dropdown_menu, text_caption, text_micro,
    text_ui, tip,
};
use crate::ui::{
    BadgeTone, badge, card_shadow, icon_action_trigger, popover_shadow, segmented_item,
    segmented_track, select_trigger_button,
};
use crate::views::modals::form_input;

const NODE_W: f32 = 232.0;
const NODE_H: f32 = 118.0;
const END_W: f32 = 210.0;
const END_H: f32 = 80.0;
const H_STRIDE: f32 = 304.0;
const V_STRIDE: f32 = 180.0;
const MIN_ZOOM: f32 = 0.45;
const MAX_ZOOM: f32 = 1.60;
const DRAG_THRESHOLD_PX: f32 = 4.0;
const SNAP_PAD_WORLD: f32 = 20.0;

#[derive(Debug, Clone)]
struct NodeRect {
    id: CanvasNodeId,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl NodeRect {
    fn left_port(&self) -> (f32, f32) {
        (self.x, self.y + self.h * 0.5)
    }
    fn right_port(&self) -> (f32, f32) {
        (self.x + self.w, self.y + self.h * 0.5)
    }
    fn top_port(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y)
    }
    fn bottom_port(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h)
    }
    fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    fn contains_padded(&self, wx: f32, wy: f32, pad: f32) -> bool {
        wx >= self.x - pad
            && wx <= self.x + self.w + pad
            && wy >= self.y - pad
            && wy <= self.y + self.h + pad
    }
}

fn role_kind_icon(kind: RoleKind) -> IconName {
    match kind {
        RoleKind::Coordinator => IconName::Sparkles,
        RoleKind::Worker => IconName::Code,
        RoleKind::Reviewer => IconName::ShieldCheck,
    }
}

/// Computes crisp default world-space node coordinates for either Horizontal or Vertical layout,
/// following explicit `forward_links` order first and placing any currently unlinked draft stages
/// cleanly beside the main chain.
pub(super) fn compute_auto_layout_positions(
    stages: &[WorkflowStageDraft],
    forward_links: &[(String, String)],
    dir: WorkflowLayoutDir,
    out: &mut BTreeMap<String, (f32, f32)>,
) {
    out.clear();
    let (linked, _) = traverse_linked_stage_indices(stages, forward_links);
    let mut unlinked: Vec<usize> = (0..stages.len())
        .filter(|i| !linked.contains(i))
        .collect();
    // If Orchestrator isn't linked yet, still arrange all stages cleanly in a row/column
    let main_order: Vec<usize> = if linked.is_empty() {
        std::mem::take(&mut unlinked)
    } else {
        linked
    };

    match dir {
        WorkflowLayoutDir::Horizontal => {
            let y0 = 112.0_f32;
            out.insert(CANVAS_KEY_ORCHESTRATOR.to_owned(), (24.0, y0));
            for (slot, &idx) in main_order.iter().enumerate() {
                out.insert(
                    stages[idx].id.clone(),
                    (24.0 + (slot + 1) as f32 * H_STRIDE, y0),
                );
            }
            out.insert(
                CANVAS_KEY_END.to_owned(),
                (
                    24.0 + (main_order.len() + 1) as f32 * H_STRIDE,
                    y0 + (NODE_H - END_H) * 0.5,
                ),
            );
            for (k, &idx) in unlinked.iter().enumerate() {
                out.insert(
                    stages[idx].id.clone(),
                    (24.0 + (k + 1) as f32 * H_STRIDE, y0 + 216.0),
                );
            }
        }
        WorkflowLayoutDir::Vertical => {
            let x0 = 180.0_f32;
            out.insert(CANVAS_KEY_ORCHESTRATOR.to_owned(), (x0, 76.0));
            for (slot, &idx) in main_order.iter().enumerate() {
                out.insert(
                    stages[idx].id.clone(),
                    (x0, 76.0 + (slot + 1) as f32 * V_STRIDE),
                );
            }
            out.insert(
                CANVAS_KEY_END.to_owned(),
                (
                    x0 + (NODE_W - END_W) * 0.5,
                    76.0 + (main_order.len() + 1) as f32 * V_STRIDE,
                ),
            );
            for (k, &idx) in unlinked.iter().enumerate() {
                out.insert(
                    stages[idx].id.clone(),
                    (x0 + 320.0, 76.0 + (k + 1) as f32 * V_STRIDE),
                );
            }
        }
    }
}

fn node_key(form: &WorkflowFormState, id: CanvasNodeId) -> Option<String> {
    match id {
        CanvasNodeId::Orchestrator => Some(CANVAS_KEY_ORCHESTRATOR.to_owned()),
        CanvasNodeId::Stage(idx) => form.stages.get(idx).map(|s| s.id.clone()),
        CanvasNodeId::End => Some(CANVAS_KEY_END.to_owned()),
    }
}

fn key_to_node_id(stages: &[WorkflowStageDraft], key: &str) -> Option<CanvasNodeId> {
    if key == CANVAS_KEY_ORCHESTRATOR {
        Some(CanvasNodeId::Orchestrator)
    } else if key == CANVAS_KEY_END {
        Some(CanvasNodeId::End)
    } else {
        stages
            .iter()
            .position(|s| s.id == key)
            .map(CanvasNodeId::Stage)
    }
}

/// Returns true if `candidate_idx` is `from_idx` itself OR already upstream of `from_idx` along
/// `forward_links` (used to distinguish rework Loop vs forward connection).
fn is_upstream_or_self(
    stages: &[WorkflowStageDraft],
    forward_links: &[(String, String)],
    candidate_idx: usize,
    from_idx: usize,
) -> bool {
    if candidate_idx == from_idx {
        return true;
    }
    let Some(cand_id) = stages.get(candidate_idx).map(|s| s.id.as_str()) else {
        return false;
    };
    let Some(from_id) = stages.get(from_idx).map(|s| s.id.as_str()) else {
        return false;
    };
    let mut cur = cand_id;
    let mut visited = std::collections::HashSet::new();
    while visited.insert(cur) {
        if let Some((_, next)) = forward_links.iter().find(|(s, _)| s == cur) {
            if next == from_id {
                return true;
            }
            cur = next.as_str();
        } else {
            break;
        }
    }
    false
}

fn collect_node_rects(form: &WorkflowFormState) -> Vec<NodeRect> {
    let mut fallback = BTreeMap::new();
    compute_auto_layout_positions(
        &form.stages,
        &form.forward_links,
        form.layout_dir,
        &mut fallback,
    );

    let mut rects = Vec::with_capacity(form.stages.len() + 2);
    let orch_pos = form
        .node_positions
        .get(CANVAS_KEY_ORCHESTRATOR)
        .or_else(|| fallback.get(CANVAS_KEY_ORCHESTRATOR))
        .copied()
        .unwrap_or((24.0, 112.0));
    rects.push(NodeRect {
        id: CanvasNodeId::Orchestrator,
        x: orch_pos.0,
        y: orch_pos.1,
        w: NODE_W,
        h: NODE_H,
    });
    for (idx, st) in form.stages.iter().enumerate() {
        let pos = form
            .node_positions
            .get(&st.id)
            .or_else(|| fallback.get(&st.id))
            .copied()
            .unwrap_or((24.0 + (idx + 1) as f32 * H_STRIDE, 112.0));
        rects.push(NodeRect {
            id: CanvasNodeId::Stage(idx),
            x: pos.0,
            y: pos.1,
            w: NODE_W,
            h: NODE_H,
        });
    }
    let end_pos = form
        .node_positions
        .get(CANVAS_KEY_END)
        .or_else(|| fallback.get(CANVAS_KEY_END))
        .copied()
        .unwrap_or((24.0 + (form.stages.len() + 1) as f32 * H_STRIDE, 127.0));
    rects.push(NodeRect {
        id: CanvasNodeId::End,
        x: end_pos.0,
        y: end_pos.1,
        w: END_W,
        h: END_H,
    });
    rects
}

fn find_rect(rects: &[NodeRect], id: CanvasNodeId) -> Option<&NodeRect> {
    rects.iter().find(|r| r.id == id)
}

fn screen_to_world(
    screen_x: f32,
    screen_y: f32,
    viewport_origin: (f32, f32),
    pan: (f32, f32),
    zoom: f32,
) -> (f32, f32) {
    let z = zoom.max(0.1);
    (
        (screen_x - viewport_origin.0 - pan.0) / z,
        (screen_y - viewport_origin.1 - pan.1) / z,
    )
}

fn world_to_vp(wx: f32, wy: f32, pan: (f32, f32), zoom: f32) -> (f32, f32) {
    (pan.0 + wx * zoom, pan.1 + wy * zoom)
}

/// Validates whether dropping a wire for `op` onto `target` is allowed.
/// `fixed_node` is the fixed endpoint of a forward link when retargeting/rebasing it.
fn is_valid_wire_target(
    op: WireDragOp,
    target: CanvasNodeId,
    fixed_node: Option<CanvasNodeId>,
) -> bool {
    match op {
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Orchestrator,
            ..
        } => matches!(target, CanvasNodeId::Stage(_)),
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(_),
            loop_handle: true,
        } => matches!(target, CanvasNodeId::Stage(_)),
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(_),
            loop_handle: false,
        } => matches!(target, CanvasNodeId::Stage(_) | CanvasNodeId::End),
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::End,
            ..
        } => matches!(target, CanvasNodeId::Orchestrator | CanvasNodeId::Stage(_)),
        WireDragOp::RetargetRework { .. } | WireDragOp::RebaseRework { .. } => {
            matches!(target, CanvasNodeId::Stage(_))
        }
        WireDragOp::RetargetOuterLoop => {
            matches!(target, CanvasNodeId::Orchestrator | CanvasNodeId::Stage(_))
        }
        WireDragOp::RetargetForward { .. } => match fixed_node {
            Some(CanvasNodeId::Orchestrator) => matches!(target, CanvasNodeId::Stage(_)),
            Some(src) => target != src && matches!(target, CanvasNodeId::Stage(_) | CanvasNodeId::End),
            None => matches!(target, CanvasNodeId::Stage(_) | CanvasNodeId::End),
        },
        WireDragOp::RebaseForward { .. } => match fixed_node {
            Some(CanvasNodeId::End) => matches!(target, CanvasNodeId::Stage(_)),
            Some(dst) => {
                target != dst
                    && matches!(target, CanvasNodeId::Orchestrator | CanvasNodeId::Stage(_))
            }
            None => matches!(target, CanvasNodeId::Orchestrator | CanvasNodeId::Stage(_)),
        },
    }
}

/// Resolves the fixed endpoint node for `RetargetForward` / `RebaseForward`.
fn forward_fixed_node(form: &WorkflowFormState, op: WireDragOp) -> Option<CanvasNodeId> {
    match op {
        WireDragOp::RetargetForward { link_idx } => form
            .forward_links
            .get(link_idx)
            .and_then(|(src, _)| key_to_node_id(&form.stages, src)),
        WireDragOp::RebaseForward { link_idx } => form
            .forward_links
            .get(link_idx)
            .and_then(|(_, dst)| key_to_node_id(&form.stages, dst)),
        _ => None,
    }
}

/// Whether `op` is visually styled as an amber Rework Loop wire vs blue Forward/Outer wire.
fn wire_op_is_amber(
    op: WireDragOp,
    hovered_target: Option<CanvasNodeId>,
    stages: &[WorkflowStageDraft],
    forward_links: &[(String, String)],
) -> bool {
    match op {
        WireDragOp::RetargetRework { .. } | WireDragOp::RebaseRework { .. } => true,
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(_),
            loop_handle: true,
        } => true,
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(i),
            loop_handle: false,
        } => matches!(
            hovered_target,
            Some(CanvasNodeId::Stage(t)) if is_upstream_or_self(stages, forward_links, t, i)
        ),
        _ => false,
    }
}

/// Whether releasing `op` onto empty canvas disconnects/deletes the existing wire (standard React
/// Flow / Blender "drag endpoint off to disconnect" gesture — now works for EVERY edge type!).
fn wire_op_disconnects_on_blank(op: WireDragOp) -> bool {
    matches!(
        op,
        WireDragOp::RetargetRework { .. }
            | WireDragOp::RebaseRework { .. }
            | WireDragOp::RetargetOuterLoop
            | WireDragOp::RetargetForward { .. }
            | WireDragOp::RebaseForward { .. }
    )
}

/// Hit-tests nodes in world space (exact hit first, then generous magnetic snap halo).
fn hit_test_node(rects: &[NodeRect], wx: f32, wy: f32) -> Option<CanvasNodeId> {
    if let Some(exact) = rects.iter().find(|r| r.contains_padded(wx, wy, 0.0)) {
        return Some(exact.id);
    }
    rects
        .iter()
        .filter(|r| r.contains_padded(wx, wy, SNAP_PAD_WORLD))
        .min_by(|a, b| {
            let (ax, ay) = a.center();
            let (bx, by) = b.center();
            let da = (ax - wx).powi(2) + (ay - wy).powi(2);
            let db = (bx - wx).powi(2) + (by - wy).powi(2);
            da.total_cmp(&db)
        })
        .map(|r| r.id)
}

/// Determines whether the current node arrangement is predominantly vertical (either via
/// `WorkflowLayoutDir::Vertical` or manual vertical stacking) so loop corridors route cleanly
/// along the left & right flanks instead of passing behind cards.
fn is_vertical_canvas(rects: &[NodeRect], layout_dir: WorkflowLayoutDir) -> bool {
    if rects.len() < 2 {
        return layout_dir == WorkflowLayoutDir::Vertical;
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for r in rects {
        min_x = min_x.min(r.x);
        min_y = min_y.min(r.y);
        max_x = max_x.max(r.x + r.w);
        max_y = max_y.max(r.y + r.h);
    }
    let span_w = (max_x - min_x).max(1.0);
    let span_h = (max_y - min_y).max(1.0);
    if layout_dir == WorkflowLayoutDir::Vertical {
        span_h >= span_w * 0.85
    } else {
        span_h > span_w * 1.15
    }
}

/// Computes camera `(zoom, pan_offset)` that frames all nodes + loop arches comfortably inside
/// `(viewport_w, viewport_h)`.
fn compute_fit_camera(
    rects: &[NodeRect],
    vertical: bool,
    has_outer_loop: bool,
    rework_lanes: usize,
    viewport_size: (f32, f32),
) -> (f32, (f32, f32)) {
    if rects.is_empty() {
        return (1.0, (40.0, 40.0));
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for r in rects {
        min_x = min_x.min(r.x);
        min_y = min_y.min(r.y);
        max_x = max_x.max(r.x + r.w);
        max_y = max_y.max(r.y + r.h);
    }
    if vertical {
        if has_outer_loop {
            max_x += 270.0;
        }
        if rework_lanes > 0 {
            min_x -= 240.0 + (rework_lanes.saturating_sub(1) as f32) * 56.0;
        }
    } else {
        if has_outer_loop {
            min_y -= 74.0;
        }
        if rework_lanes > 0 {
            max_y += (rework_lanes as f32) * 46.0 + 36.0;
        }
    }
    let content_w = (max_x - min_x).max(200.0);
    let content_h = (max_y - min_y).max(140.0);
    let vw = viewport_size.0.max(320.0);
    let vh = viewport_size.1.max(240.0);
    let pad_x = 56.0_f32;
    let pad_y = 56.0_f32;
    let zoom = ((vw - pad_x * 2.0) / content_w)
        .min((vh - pad_y * 2.0) / content_h)
        .clamp(MIN_ZOOM, 1.05);
    let pan_x = (vw - content_w * zoom) * 0.5 - min_x * zoom;
    let pan_y = (vh - content_h * zoom) * 0.5 - min_y * zoom;
    (zoom, (pan_x, pan_y))
}

/// Only explicit `rework_target_stage_id` (with `max_reworks > 0`) renders a return curve on the
/// canvas, keeping the graph clean and intentional rather than cluttered with auto-generated lines.
fn explicit_rework_target(form: &WorkflowFormState, stage_idx: usize) -> Option<usize> {
    let st = form.stages.get(stage_idx)?;
    if st.max_reworks == 0 {
        return None;
    }
    let explicit_id = st.rework_target_stage_id.as_deref()?;
    form.stages
        .iter()
        .position(|s| s.id.eq_ignore_ascii_case(explicit_id))
}

/// Minimum Euclidean distance from point `(px, py)` to line segment `(ax, ay)-(bx, by)`.
fn point_to_segment_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-6 {
        return (px - ax).hypot(py - ay);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = ax + t * dx;
    let proj_y = ay + t * dy;
    (px - proj_x).hypot(py - proj_y)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LoopAxis {
    /// Horizontal layout: exits vertically to `y_corridor`, spans horizontally, returns vertically.
    HorizontalSpan { y_corridor: f32 },
    /// Vertical layout: exits horizontally to `x_corridor`, spans vertically, returns horizontally.
    VerticalSpan { x_corridor: f32 },
}

/// Hit-tests a 3-segment orthogonal loop path in either horizontal or vertical corridor orientation.
fn hit_test_loop_axis(
    px: f32,
    py: f32,
    from_pt: (f32, f32),
    to_pt: (f32, f32),
    axis: LoopAxis,
    tolerance: f32,
) -> bool {
    let (c1, c2) = match axis {
        LoopAxis::HorizontalSpan { y_corridor } => ((from_pt.0, y_corridor), (to_pt.0, y_corridor)),
        LoopAxis::VerticalSpan { x_corridor } => ((x_corridor, from_pt.1), (x_corridor, to_pt.1)),
    };
    point_to_segment_dist(px, py, from_pt.0, from_pt.1, c1.0, c1.1) <= tolerance
        || point_to_segment_dist(px, py, c1.0, c1.1, c2.0, c2.1) <= tolerance
        || point_to_segment_dist(px, py, c2.0, c2.1, to_pt.0, to_pt.1) <= tolerance
}

/// Hit-tests a cubic Bezier curve by sampling 16 linear segments within `tolerance` pixels.
fn hit_test_cubic_bezier(
    px: f32,
    py: f32,
    p0: (f32, f32),
    c0: (f32, f32),
    c1: (f32, f32),
    p1: (f32, f32),
    tolerance: f32,
) -> bool {
    let steps = 16usize;
    let mut prev = p0;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let cur = cubic_bezier_pt(p0, c0, c1, p1, t);
        if point_to_segment_dist(px, py, prev.0, prev.1, cur.0, cur.1) <= tolerance {
            return true;
        }
        prev = cur;
    }
    false
}

/// Evaluates a cubic Bezier curve at parameter `t in [0, 1]`.
fn cubic_bezier_pt(
    p0: (f32, f32),
    c0: (f32, f32),
    c1: (f32, f32),
    p1: (f32, f32),
    t: f32,
) -> (f32, f32) {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    let x = uuu * p0.0 + 3.0 * uu * t * c0.0 + 3.0 * u * tt * c1.0 + ttt * p1.0;
    let y = uuu * p0.1 + 3.0 * uu * t * c0.1 + 3.0 * u * tt * c1.1 + ttt * p1.1;
    (x, y)
}

/// Builds a filled directional arrowhead triangle at `tip_pt` pointing along unit vector `(ux, uy)`.
fn build_arrowhead(tip_pt: (f32, f32), dir: (f32, f32), len: f32, half_w: f32) -> PathBuilder {
    let norm = (dir.0 * dir.0 + dir.1 * dir.1).sqrt().max(0.001);
    let ux = dir.0 / norm;
    let uy = dir.1 / norm;
    let px_n = -uy;
    let py_n = ux;
    let base_x = tip_pt.0 - ux * len;
    let base_y = tip_pt.1 - uy * len;
    let mut arrow = PathBuilder::fill();
    arrow.move_to(point(px(tip_pt.0), px(tip_pt.1)));
    arrow.line_to(point(
        px(base_x + px_n * half_w),
        px(base_y + py_n * half_w),
    ));
    arrow.line_to(point(
        px(base_x - px_n * half_w),
        px(base_y - py_n * half_w),
    ));
    arrow.close();
    arrow
}

/// Whisper-quiet Railway-style dot matrix that tracks camera pan & zoom and records real viewport
/// bounds for exact screen-to-world mouse mapping.
fn render_dot_grid_background(
    pan: (f32, f32),
    zoom: f32,
    viewport_bounds: Rc<Cell<(f32, f32, f32, f32)>>,
) -> AnyElement {
    let dot_color = if is_light_theme() {
        hsla(220.0 / 360.0, 0.10, 0.64, 0.24)
    } else {
        hsla(220.0 / 360.0, 0.10, 0.56, 0.11)
    };
    canvas(
        move |bounds, _, _| {
            viewport_bounds.set((
                f32::from(bounds.origin.x),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
            ));
        },
        move |bounds, _, window, _| {
            let spacing = (22.0_f32 * zoom).clamp(11.0, 38.0);
            let dot_sz = px((1.5 * zoom).clamp(1.0, 2.5));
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

#[derive(Clone)]
struct ForwardEdgeSpec {
    p0: (f32, f32),
    c0: (f32, f32),
    c1: (f32, f32),
    p1: (f32, f32),
    src_world_pt: (f32, f32),
    dst_world_pt: (f32, f32),
    mid_vp: (f32, f32),
    arrow_dir: (f32, f32),
    is_manual_gate: bool,
    insert_index: usize,
    selected: bool,
    hidden_while_reconnecting: bool,
}

#[derive(Clone)]
struct ReworkCurveSpec {
    from_idx: usize,
    target_idx: usize,
    from_pt: (f32, f32),
    to_pt: (f32, f32),
    from_world_pt: (f32, f32),
    to_world_pt: (f32, f32),
    axis: LoopAxis,
    pill_vp: (f32, f32),
    label: String,
    highlighted: bool,
    selected_edge: bool,
    hidden_while_reconnecting: bool,
}

#[derive(Clone)]
struct OuterLoopSpec {
    from_pt: (f32, f32),
    to_pt: (f32, f32),
    from_world_pt: (f32, f32),
    to_world_pt: (f32, f32),
    axis: LoopAxis,
    pill_vp: (f32, f32),
    label: String,
    highlighted: bool,
    selected_edge: bool,
    hidden_while_reconnecting: bool,
}

/// Computes forward pipe cubic-bezier specs directly from explicit `form.forward_links`.
fn build_forward_edges(
    form: &WorkflowFormState,
    rects: &[NodeRect],
    pan: (f32, f32),
    zoom: f32,
) -> Vec<ForwardEdgeSpec> {
    let reconnecting_fwd = match &form.interaction {
        Some(CanvasInteraction::ConnectingWire {
            op: WireDragOp::RetargetForward { link_idx } | WireDragOp::RebaseForward { link_idx },
            ..
        }) => Some(*link_idx),
        _ => None,
    };
    let mut out = Vec::with_capacity(form.forward_links.len());
    for (link_idx, (src_key, dst_key)) in form.forward_links.iter().enumerate() {
        let Some(src_id) = key_to_node_id(&form.stages, src_key) else {
            continue;
        };
        let Some(dst_id) = key_to_node_id(&form.stages, dst_key) else {
            continue;
        };
        let Some(src) = find_rect(rects, src_id) else {
            continue;
        };
        let Some(dst) = find_rect(rects, dst_id) else {
            continue;
        };
        let (scx, scy) = src.center();
        let (dcx, dcy) = dst.center();
        let vertical_pair = (dcy - scy) > 48.0 && (dcx - scx).abs() < src.w * 0.72;
        let (p0_w, c0_w, c1_w, p1_w, arrow_dir) = if vertical_pair {
            let p0 = src.bottom_port();
            let p1 = dst.top_port();
            let dy = ((p1.1 - p0.1).abs() * 0.48).clamp(26.0, 120.0);
            (p0, (p0.0, p0.1 + dy), (p1.0, p1.1 - dy), p1, (0.0, 1.0))
        } else {
            let p0 = src.right_port();
            let p1 = dst.left_port();
            let dx = ((p1.0 - p0.0).abs() * 0.46).clamp(44.0, 150.0);
            (p0, (p0.0 + dx, p0.1), (p1.0 - dx, p1.1), p1, (1.0, 0.0))
        };
        let p0 = world_to_vp(p0_w.0, p0_w.1, pan, zoom);
        let c0 = world_to_vp(c0_w.0, c0_w.1, pan, zoom);
        let c1 = world_to_vp(c1_w.0, c1_w.1, pan, zoom);
        let p1 = world_to_vp(p1_w.0, p1_w.1, pan, zoom);
        let mid_vp = cubic_bezier_pt(p0, c0, c1, p1, 0.5);
        let is_manual_gate = matches!(src_id, CanvasNodeId::Stage(si) if form
            .stages
            .get(si)
            .is_some_and(|s| s.gate_mode == GateMode::ManualGate));
        out.push(ForwardEdgeSpec {
            p0,
            c0,
            c1,
            p1,
            src_world_pt: p0_w,
            dst_world_pt: p1_w,
            mid_vp,
            arrow_dir,
            is_manual_gate,
            insert_index: link_idx,
            selected: form.selection == WorkflowSelection::ForwardEdge(link_idx),
            hidden_while_reconnecting: reconnecting_fwd == Some(link_idx),
        });
    }
    out
}

/// Computes all explicit rework return Loop curves directly from live 2D node rects.
/// Routes beneath cards in horizontal layouts and along staggered left corridors in vertical layouts.
fn build_rework_curves(
    form: &WorkflowFormState,
    rects: &[NodeRect],
    vertical: bool,
    pan: (f32, f32),
    zoom: f32,
    cx: &Context<AioApp>,
) -> Vec<ReworkCurveSpec> {
    let mut out = Vec::new();
    let max_bottom_w = rects
        .iter()
        .map(|r| r.y + r.h)
        .fold(f32::NEG_INFINITY, f32::max);
    let min_left_w = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);

    for (idx, st) in form.stages.iter().enumerate() {
        let Some(target_idx) = explicit_rework_target(form, idx) else {
            continue;
        };
        let Some(src) = find_rect(rects, CanvasNodeId::Stage(idx)) else {
            continue;
        };
        let Some(dst) = find_rect(rects, CanvasNodeId::Stage(target_idx)) else {
            continue;
        };
        let lane = out.len();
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
        let self_loop = idx == target_idx;
        let selected_edge = form.selection == WorkflowSelection::ReworkEdge(idx);

        let (from_pt, to_pt, from_world_pt, to_world_pt, axis, pill_vp) = if vertical {
            let offset = if self_loop {
                0.0
            } else {
                (lane as f32) * 10.0
            };
            let mut from_w = if self_loop {
                (src.x, src.y + src.h * 0.72)
            } else {
                (src.left_port().0, src.left_port().1 + offset)
            };
            let mut to_w = if self_loop {
                (dst.x, dst.y + dst.h * 0.28)
            } else {
                (dst.left_port().0, dst.left_port().1 - offset)
            };
            if (from_w.1 - to_w.1).abs() < 12.0 {
                from_w.1 += 14.0;
                to_w.1 -= 14.0;
            }
            let x_lane_w = min_left_w - 124.0 - (lane as f32) * 48.0;
            let fp = world_to_vp(from_w.0, from_w.1, pan, zoom);
            let tp = world_to_vp(to_w.0, to_w.1, pan, zoom);
            let (x_lane, _) = world_to_vp(x_lane_w, 0.0, pan, zoom);
            let pill = (x_lane, (fp.1 + tp.1) * 0.5);
            (
                fp,
                tp,
                from_w,
                to_w,
                LoopAxis::VerticalSpan { x_corridor: x_lane },
                pill,
            )
        } else {
            let offset = if self_loop {
                0.0
            } else {
                (lane as f32) * 12.0
            };
            let mut from_w = if self_loop {
                (src.x + src.w * 0.68, src.y + src.h)
            } else {
                (src.bottom_port().0 + offset, src.bottom_port().1)
            };
            let mut to_w = if self_loop {
                (dst.x + dst.w * 0.32, dst.y + dst.h)
            } else {
                (dst.bottom_port().0 - offset, dst.bottom_port().1)
            };
            if (from_w.0 - to_w.0).abs() < 12.0 {
                from_w.0 += 16.0;
                to_w.0 -= 16.0;
            }
            let y_lane_w = max_bottom_w + 40.0 + (lane as f32) * 44.0;
            let fp = world_to_vp(from_w.0, from_w.1, pan, zoom);
            let tp = world_to_vp(to_w.0, to_w.1, pan, zoom);
            let (_, y_lane) = world_to_vp(0.0, y_lane_w, pan, zoom);
            let pill = ((fp.0 + tp.0) * 0.5, y_lane);
            (
                fp,
                tp,
                from_w,
                to_w,
                LoopAxis::HorizontalSpan { y_corridor: y_lane },
                pill,
            )
        };

        let hidden_while_reconnecting = matches!(
            form.interaction,
            Some(CanvasInteraction::ConnectingWire {
                op: WireDragOp::RetargetRework { from_idx }
                    | WireDragOp::RebaseRework {
                        old_from_idx: from_idx,
                        ..
                    },
                ..
            }) if from_idx == idx
        );

        out.push(ReworkCurveSpec {
            from_idx: idx,
            target_idx,
            from_pt,
            to_pt,
            from_world_pt,
            to_world_pt,
            axis,
            pill_vp,
            label: format!("打回 → {target_title} (≤{})", st.max_reworks),
            highlighted: selected_edge || form.selection == WorkflowSelection::Stage(idx),
            selected_edge,
            hidden_while_reconnecting,
        });
    }
    out
}

/// Computes the outer multi-round Loop arch directly from live 2D node rects.
/// Routes above cards in horizontal layouts and along the right corridor in vertical layouts.
fn build_outer_loop(
    form: &WorkflowFormState,
    rects: &[NodeRect],
    vertical: bool,
    pan: (f32, f32),
    zoom: f32,
    cx: &Context<AioApp>,
) -> Option<OuterLoopSpec> {
    if !form.loop_enabled {
        return None;
    }
    let end_rect = find_rect(rects, CanvasNodeId::End)?;
    let (target_id, entry_label) = match form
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
            let lbl = if t.is_empty() {
                format!("阶段 {}", entry_idx + 1)
            } else {
                t
            };
            (CanvasNodeId::Stage(entry_idx), lbl)
        }
        None => (CanvasNodeId::Orchestrator, "编排者 / 第 1 阶段".to_owned()),
    };
    let target_rect = find_rect(rects, target_id)?;
    let selected_edge = form.selection == WorkflowSelection::OuterLoopEdge;

    let (from_pt, to_pt, from_world_pt, to_world_pt, axis, pill_vp) = if vertical {
        let max_right_w = rects
            .iter()
            .map(|r| r.x + r.w)
            .fold(f32::NEG_INFINITY, f32::max);
        let x_corridor_w = max_right_w + 132.0;
        let from_w = end_rect.right_port();
        let to_w = target_rect.right_port();
        let fp = world_to_vp(from_w.0, from_w.1, pan, zoom);
        let tp = world_to_vp(to_w.0, to_w.1, pan, zoom);
        let (x_corr, _) = world_to_vp(x_corridor_w, 0.0, pan, zoom);
        let pill = (x_corr, (fp.1 + tp.1) * 0.5);
        (
            fp,
            tp,
            from_w,
            to_w,
            LoopAxis::VerticalSpan { x_corridor: x_corr },
            pill,
        )
    } else {
        let min_top_w = rects.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
        let y_arch_w = min_top_w - 54.0;
        let mut from_w = end_rect.top_port();
        let mut to_w = target_rect.top_port();
        if (from_w.0 - to_w.0).abs() < 12.0 {
            from_w.0 += 16.0;
            to_w.0 -= 16.0;
        }
        let fp = world_to_vp(from_w.0, from_w.1, pan, zoom);
        let tp = world_to_vp(to_w.0, to_w.1, pan, zoom);
        let (_, y_arch) = world_to_vp(0.0, y_arch_w, pan, zoom);
        let pill = ((fp.0 + tp.0) * 0.5, y_arch);
        (
            fp,
            tp,
            from_w,
            to_w,
            LoopAxis::HorizontalSpan { y_corridor: y_arch },
            pill,
        )
    };

    let hidden_while_reconnecting = matches!(
        form.interaction,
        Some(CanvasInteraction::ConnectingWire {
            op: WireDragOp::RetargetOuterLoop,
            ..
        })
    );

    Some(OuterLoopSpec {
        from_pt,
        to_pt,
        from_world_pt,
        to_world_pt,
        axis,
        pill_vp,
        label: format!("迭代闭环 Loop → {entry_label}"),
        highlighted: selected_edge || form.selection == WorkflowSelection::Orchestrator,
        selected_edge,
        hidden_while_reconnecting,
    })
}

/// Paints a smooth rounded-corner dashed orthogonal loop path (supports both horizontal top/bottom
/// arches and vertical left/right side corridors) plus a directional arrowhead into `to_pt`.
#[allow(clippy::too_many_arguments)]
fn paint_orthogonal_loop(
    window: &mut gpui::Window,
    origin: (f32, f32),
    from_vp: (f32, f32),
    to_vp: (f32, f32),
    axis: LoopAxis,
    stroke_w: f32,
    dash: f32,
    gap: f32,
    head_len: f32,
    head_half: f32,
    zoom: f32,
    color: Hsla,
) {
    let (bx, by) = origin;
    let x_from = bx + from_vp.0;
    let y_from = by + from_vp.1;
    let x_to = bx + to_vp.0;
    let y_to = by + to_vp.1;

    let mut stroke = PathBuilder::stroke(px(stroke_w)).dash_array(&[px(dash), px(gap)]);
    let arrow = match axis {
        LoopAxis::HorizontalSpan { y_corridor } => {
            let y_c = by + y_corridor;
            // out_sign: +1 means corridor is below cards, -1 means corridor is above cards
            let out_sign = if y_c >= y_from { 1.0_f32 } else { -1.0_f32 };
            let span_sign = if x_to >= x_from { 1.0_f32 } else { -1.0_f32 };
            let r = (20.0 * zoom)
                .min((x_to - x_from).abs() * 0.38)
                .min((y_c - y_from).abs().max(8.0) * 0.5)
                .min((y_c - y_to).abs().max(8.0) * 0.5);

            stroke.move_to(point(px(x_from), px(y_from + out_sign * 2.0)));
            stroke.line_to(point(px(x_from), px(y_c - out_sign * r)));
            stroke.cubic_bezier_to(
                point(px(x_from + span_sign * r), px(y_c)),
                point(px(x_from), px(y_c - out_sign * r * 0.35)),
                point(px(x_from + span_sign * r * 0.35), px(y_c)),
            );
            stroke.line_to(point(px(x_to - span_sign * r), px(y_c)));
            stroke.cubic_bezier_to(
                point(px(x_to), px(y_c - out_sign * r)),
                point(px(x_to - span_sign * r * 0.35), px(y_c)),
                point(px(x_to), px(y_c - out_sign * r * 0.35)),
            );
            stroke.line_to(point(px(x_to), px(y_to + out_sign * head_len * 0.9)));
            build_arrowhead(
                (x_to, y_to + out_sign * 1.0),
                (0.0, -out_sign),
                head_len,
                head_half,
            )
        }
        LoopAxis::VerticalSpan { x_corridor } => {
            let x_c = bx + x_corridor;
            // out_sign: +1 means right corridor, -1 means left corridor
            let out_sign = if x_c >= x_from { 1.0_f32 } else { -1.0_f32 };
            let span_sign = if y_to >= y_from { 1.0_f32 } else { -1.0_f32 };
            let r = (20.0 * zoom)
                .min((y_to - y_from).abs() * 0.38)
                .min((x_c - x_from).abs().max(8.0) * 0.5)
                .min((x_c - x_to).abs().max(8.0) * 0.5);

            stroke.move_to(point(px(x_from + out_sign * 2.0), px(y_from)));
            stroke.line_to(point(px(x_c - out_sign * r), px(y_from)));
            stroke.cubic_bezier_to(
                point(px(x_c), px(y_from + span_sign * r)),
                point(px(x_c - out_sign * r * 0.35), px(y_from)),
                point(px(x_c), px(y_from + span_sign * r * 0.35)),
            );
            stroke.line_to(point(px(x_c), px(y_to - span_sign * r)));
            stroke.cubic_bezier_to(
                point(px(x_c - out_sign * r), px(y_to)),
                point(px(x_c), px(y_to - span_sign * r * 0.35)),
                point(px(x_c - out_sign * r * 0.35), px(y_to)),
            );
            stroke.line_to(point(px(x_to + out_sign * head_len * 0.9), px(y_to)));
            build_arrowhead(
                (x_to + out_sign * 1.0, y_to),
                (-out_sign, 0.0),
                head_len,
                head_half,
            )
        }
    };

    if let Ok(path) = stroke.build() {
        window.paint_path(path, color);
    }
    if let Ok(head) = arrow.build() {
        window.paint_path(head, color);
    }
}

/// Paints ALL static & dynamic edges (forward pipes, rework curves, outer Loop arch) in one
/// unified full-viewport vector layer behind the node cards.
fn render_edges_vector_layer(
    forward_edges: Vec<ForwardEdgeSpec>,
    rework_curves: Vec<ReworkCurveSpec>,
    outer_loop: Option<OuterLoopSpec>,
    zoom: f32,
) -> AnyElement {
    let default_pipe_color = if is_light_theme() {
        hsla(220.0 / 360.0, 0.12, 0.50, 0.56)
    } else {
        hsla(220.0 / 360.0, 0.14, 0.60, 0.36)
    };
    let manual_pipe_color = hsla(38.0 / 360.0, 0.72, 0.56, 0.56);
    let muted_amber = if is_light_theme() {
        hsla(36.0 / 360.0, 0.62, 0.44, 0.50)
    } else {
        hsla(38.0 / 360.0, 0.65, 0.56, 0.38)
    };
    let active_amber = c(ACCENT_AMBER);
    let muted_blue = if is_light_theme() {
        hsla(217.0 / 360.0, 0.70, 0.50, 0.48)
    } else {
        hsla(217.0 / 360.0, 0.78, 0.64, 0.40)
    };
    let active_blue = c(ACCENT_BLUE);

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let dash = (4.5 * zoom).clamp(2.5, 7.0);
            let gap = (4.0 * zoom).clamp(2.5, 6.5);
            let head_len = (7.0 * zoom).clamp(4.5, 10.0);
            let head_half = (4.0 * zoom).clamp(2.6, 5.8);

            // 1. Forward pipeline bezier connectors
            for edge in &forward_edges {
                if edge.hidden_while_reconnecting {
                    continue;
                }
                let col = if edge.selected {
                    active_blue
                } else if edge.is_manual_gate {
                    manual_pipe_color
                } else {
                    default_pipe_color
                };
                let p0 = (bx + edge.p0.0, by + edge.p0.1);
                let c0 = (bx + edge.c0.0, by + edge.c0.1);
                let c1 = (bx + edge.c1.0, by + edge.c1.1);
                let p1 = (bx + edge.p1.0, by + edge.p1.1);
                let p1_trim = (
                    p1.0 - edge.arrow_dir.0 * (head_len * 0.8),
                    p1.1 - edge.arrow_dir.1 * (head_len * 0.8),
                );
                let mut stroke = PathBuilder::stroke(px(
                    (if edge.selected { 2.4 } else { 1.5 } * zoom).clamp(1.1, 3.0),
                ))
                .dash_array(&[px(dash), px(gap)]);
                stroke.move_to(point(px(p0.0), px(p0.1)));
                stroke.cubic_bezier_to(
                    point(px(p1_trim.0), px(p1_trim.1)),
                    point(px(c0.0), px(c0.1)),
                    point(px(c1.0), px(c1.1)),
                );
                if let Ok(path) = stroke.build() {
                    window.paint_path(path, col);
                }
                if let Ok(head) = build_arrowhead(p1, edge.arrow_dir, head_len, head_half).build() {
                    window.paint_path(head, col);
                }
            }

            // 2. Rework return Loop curves (bottom in horizontal layout, left corridors in vertical layout)
            for arc in &rework_curves {
                if arc.hidden_while_reconnecting {
                    continue;
                }
                let col = if arc.highlighted {
                    active_amber
                } else {
                    muted_amber
                };
                let stroke_w = (if arc.selected_edge {
                    2.5
                } else if arc.highlighted {
                    1.85
                } else {
                    1.4
                } * zoom)
                    .clamp(1.1, 3.2);
                paint_orthogonal_loop(
                    window,
                    (bx, by),
                    arc.from_pt,
                    arc.to_pt,
                    arc.axis,
                    stroke_w,
                    dash,
                    gap,
                    head_len,
                    head_half,
                    zoom,
                    col,
                );
            }

            // 3. Outer multi-round business Loop arch (top in horizontal layout, right corridor in vertical layout)
            if let Some(outer) = &outer_loop
                && !outer.hidden_while_reconnecting
            {
                let col = if outer.highlighted {
                    active_blue
                } else {
                    muted_blue
                };
                let stroke_w = (if outer.selected_edge {
                    2.5
                } else if outer.highlighted {
                    1.9
                } else {
                    1.45
                } * zoom)
                    .clamp(1.1, 3.2);
                paint_orthogonal_loop(
                    window,
                    (bx, by),
                    outer.from_pt,
                    outer.to_pt,
                    outer.axis,
                    stroke_w,
                    dash * 1.1,
                    gap,
                    head_len,
                    head_half,
                    zoom,
                    col,
                );
            }
        },
    )
    .size_full()
    .into_any_element()
}

/// Topmost live rubber-band connection wire drawn while creating or reconnecting any edge.
#[allow(clippy::too_many_arguments)]
fn render_live_wire_overlay(
    op: WireDragOp,
    vertical: bool,
    p0_vp: (f32, f32),
    p1_vp: (f32, f32),
    is_amber: bool,
    valid_hover: Option<bool>,
    zoom: f32,
) -> AnyElement {
    let wire_color: Hsla = match valid_hover {
        Some(false) => c(ACCENT_RED),
        _ if is_amber => c(ACCENT_AMBER),
        _ => c(ACCENT_BLUE),
    };
    let is_outer = matches!(
        op,
        WireDragOp::RetargetOuterLoop
            | WireDragOp::ConnectFrom {
                from: CanvasNodeId::End,
                ..
            }
    );
    let is_forward_style = matches!(
        op,
        WireDragOp::RetargetForward { .. }
            | WireDragOp::RebaseForward { .. }
            | WireDragOp::ConnectFrom {
                from: CanvasNodeId::Orchestrator,
                ..
            }
    ) || matches!(
        op,
        WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(_),
            loop_handle: false,
        }
    ) && !is_amber;
    let is_rebase = matches!(
        op,
        WireDragOp::RebaseRework { .. } | WireDragOp::RebaseForward { .. }
    );

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let bx: f32 = bounds.origin.x.into();
            let by: f32 = bounds.origin.y.into();
            let p0 = (bx + p0_vp.0, by + p0_vp.1);
            let p1 = (bx + p1_vp.0, by + p1_vp.1);
            let dist = ((p1.0 - p0.0).powi(2) + (p1.1 - p0.1).powi(2)).sqrt();
            let bend = (dist * 0.38).clamp(42.0 * zoom, 150.0 * zoom);
            let (c0, c1) = if is_forward_style {
                if vertical {
                    ((p0.0, p0.1 + bend), (p1.0, p1.1 - bend * 0.8))
                } else {
                    ((p0.0 + bend, p0.1), (p1.0 - bend * 0.8, p1.1))
                }
            } else {
                match (vertical, is_outer) {
                    (true, true) => ((p0.0 + bend, p0.1), (p1.0 + bend * 0.8, p1.1)),
                    (true, false) => ((p0.0 - bend, p0.1), (p1.0 - bend * 0.8, p1.1)),
                    (false, true) => ((p0.0, p0.1 - bend), (p1.0, p1.1 - bend * 0.8)),
                    (false, false) => ((p0.0, p0.1 + bend), (p1.0, p1.1 + bend * 0.8)),
                }
            };
            let mut stroke = PathBuilder::stroke(px((2.3 * zoom).clamp(1.7, 3.0)))
                .dash_array(&[px(6.0 * zoom), px(4.0 * zoom)]);
            stroke.move_to(point(px(p0.0), px(p0.1)));
            stroke.cubic_bezier_to(
                point(px(p1.0), px(p1.1)),
                point(px(c0.0), px(c0.1)),
                point(px(c1.0), px(c1.1)),
            );
            if let Ok(path) = stroke.build() {
                window.paint_path(path, wire_color);
            }
            // Arrow points at `p0` when rebasing source tail, otherwise at `p1`.
            let (tip_pt, tangent) = if is_rebase {
                (p0, (p0.0 - c0.0, p0.1 - c0.1))
            } else {
                (p1, (p1.0 - c1.0, p1.1 - c1.1))
            };
            if let Ok(head) = build_arrowhead(
                tip_pt,
                if tangent.0.abs() + tangent.1.abs() > 1.0 {
                    tangent
                } else if is_rebase {
                    (p0.0 - p1.0, p0.1 - p1.1)
                } else {
                    (p1.0 - p0.0, p1.1 - p0.1)
                },
                (9.0 * zoom).clamp(6.5, 12.0),
                (5.0 * zoom).clamp(3.6, 7.0),
            )
            .build()
            {
                window.paint_path(head, wire_color);
            }
        },
    )
    .size_full()
    .into_any_element()
}

struct PortHandleSpec {
    port_id: SharedString,
    left_px: f32,
    top_px: f32,
    zoom: f32,
    accent_color: u32,
    filled: bool,
    pulsing: bool,
    tooltip_text: &'static str,
    drag_op: Option<(WireDragOp, (f32, f32))>,
}

/// Interactive circular connection port sitting cleanly straddling a card's edge (with generous
/// invisible hit target so grabbing a port feels effortless like Railway / ReactFlow).
fn render_port_handle(spec: PortHandleSpec, cx: &mut Context<AioApp>) -> AnyElement {
    let hit_r = 12.0_f32;
    let vis_sz = if spec.pulsing {
        (12.5 * spec.zoom).clamp(9.5, 15.5)
    } else {
        (9.5 * spec.zoom).clamp(7.5, 12.5)
    };
    let draggable = spec.drag_op.is_some();
    let accent_color = spec.accent_color;

    div()
        .id(spec.port_id)
        .absolute()
        .left(px(spec.left_px - hit_r))
        .top(px(spec.top_px - hit_r))
        .size(px(hit_r * 2.0))
        .flex()
        .items_center()
        .justify_center()
        .when(draggable, |el| el.cursor_crosshair())
        .tooltip(tip(spec.tooltip_text))
        .when_some(spec.drag_op, |el, (op, world_pt)| {
            el.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        window.focus(&f.canvas_focus, cx);
                        f.interaction = Some(CanvasInteraction::ConnectingWire {
                            op,
                            anchor_world_pt: world_pt,
                            cursor_world_pt: world_pt,
                            hovered_target: None,
                        });
                        cx.notify();
                    }
                }),
            )
        })
        .child(
            div()
                .size(px(vis_sz))
                .rounded_full()
                .bg(c(if spec.filled || spec.pulsing {
                    accent_color
                } else {
                    BG_CANVAS
                }))
                .border_2()
                .border_color(c(if spec.filled || spec.pulsing {
                    accent_color
                } else {
                    BORDER_STRONG
                }))
                .when(draggable, |dot| {
                    dot.hover(move |s| s.bg(c(accent_color)).border_color(c(accent_color)))
                }),
        )
        .into_any_element()
}

/// Draggable circular reconnect handle rendered at the endpoints of a selected edge (exact React
/// Flow / Figma FigJam edge-reconnection affordance).
#[allow(clippy::too_many_arguments)]
fn render_edge_endpoint_handle(
    handle_id: SharedString,
    vp_pt: (f32, f32),
    zoom: f32,
    accent_color: u32,
    tooltip_text: &'static str,
    op: WireDragOp,
    anchor_world_pt: (f32, f32),
    start_cursor_world_pt: (f32, f32),
    cx: &mut Context<AioApp>,
) -> AnyElement {
    let hit_r = 13.0_f32;
    let vis_sz = (12.5 * zoom).clamp(10.0, 16.0);
    div()
        .id(handle_id)
        .absolute()
        .left(px(vp_pt.0 - hit_r))
        .top(px(vp_pt.1 - hit_r))
        .size(px(hit_r * 2.0))
        .cursor_grab()
        .flex()
        .items_center()
        .justify_center()
        .tooltip(tip(tooltip_text))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    window.focus(&f.canvas_focus, cx);
                    f.interaction = Some(CanvasInteraction::ConnectingWire {
                        op,
                        anchor_world_pt,
                        cursor_world_pt: start_cursor_world_pt,
                        hovered_target: None,
                    });
                    cx.notify();
                }
            }),
        )
        .child(
            div()
                .size(px(vis_sz))
                .rounded_full()
                .bg(c(BG_CANVAS))
                .border_2()
                .border_color(c(accent_color))
                .shadow(popover_shadow())
                .hover(move |s| s.bg(c(accent_color))),
        )
        .into_any_element()
}

impl AioApp {
    /// Railway-inspired Workflow Studio: full-bleed interactive 2D node-and-wire canvas on the
    /// left + clean docked Property Inspector on the right.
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
                                        .tooltip(tip("自动整理为横向流程图并居中适配"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.auto_arrange_workflow_canvas(
                                                WorkflowLayoutDir::Horizontal,
                                                cx,
                                            );
                                        }))
                                        .child("整理横向"),
                                    )
                                    .child(
                                        segmented_item(
                                            "wf-layout-v",
                                            layout_dir == WorkflowLayoutDir::Vertical,
                                        )
                                        .tooltip(tip("自动整理为纵向流程图并居中适配"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.auto_arrange_workflow_canvas(
                                                WorkflowLayoutDir::Vertical,
                                                cx,
                                            );
                                        }))
                                        .child("整理纵向"),
                                    ),
                            )
                            .child(
                                compact_button("wf-canvas-fit-top")
                                    .px_2()
                                    .icon(IconName::Focus)
                                    .label("适应画布")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fit_workflow_canvas_view(cx);
                                    })),
                            ),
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
                                        this.insert_workflow_stage_on_link(None, window, cx);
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
            // Split Main Stage: Railway 2D Canvas (Left) + Property Inspector (Right)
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

    fn auto_arrange_workflow_canvas(
        &mut self,
        dir: WorkflowLayoutDir,
        cx: &mut Context<Self>,
    ) {
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            f.layout_dir = dir;
            compute_auto_layout_positions(&f.stages, &f.forward_links, dir, &mut f.node_positions);
        }
        self.fit_workflow_canvas_view(cx);
    }

    fn fit_workflow_canvas_view(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.extensions.workflow_studio.as_mut() {
            let rects = collect_node_rects(f);
            let vertical = is_vertical_canvas(&rects, f.layout_dir);
            let rework_lanes = (0..f.stages.len())
                .filter(|&i| explicit_rework_target(f, i).is_some())
                .count();
            let (_, _, vw, vh) = f.viewport_bounds.get();
            let (zoom, pan) =
                compute_fit_camera(&rects, vertical, f.loop_enabled, rework_lanes, (vw, vh));
            f.zoom = zoom;
            f.pan_offset = pan;
            cx.notify();
        }
    }

    fn delete_selected_canvas_item(&mut self, cx: &mut Context<Self>) {
        let Some(selection) = self
            .extensions
            .workflow_studio
            .as_ref()
            .map(|f| f.selection)
        else {
            return;
        };
        match selection {
            WorkflowSelection::Stage(idx) => {
                let len = self
                    .extensions
                    .workflow_studio
                    .as_ref()
                    .map(|f| f.stages.len())
                    .unwrap_or(0);
                if len <= 1 {
                    self.show_toast("流程至少保留 1 个阶段，无法删除最后一个阶段", cx);
                    return;
                }
                self.remove_workflow_stage(idx, cx);
                self.show_toast("已删除阶段节点", cx);
            }
            WorkflowSelection::ReworkEdge(from_idx) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(st) = f.stages.get_mut(from_idx)
                {
                    st.rework_target_stage_id = None;
                    f.selection = WorkflowSelection::Stage(from_idx);
                }
                self.show_toast("已断开打回回路连线", cx);
                cx.notify();
            }
            WorkflowSelection::OuterLoopEdge => {
                if let Some(f) = self.extensions.workflow_studio.as_mut() {
                    f.loop_enabled = false;
                    f.selection = WorkflowSelection::Orchestrator;
                }
                self.show_toast("已断开多轮闭环 Loop 连线", cx);
                cx.notify();
            }
            WorkflowSelection::ForwardEdge(link_idx) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && link_idx < f.forward_links.len()
                {
                    f.forward_links.remove(link_idx);
                    f.selection = WorkflowSelection::Orchestrator;
                    self.show_toast("已删除连线", cx);
                    cx.notify();
                }
            }
            WorkflowSelection::Orchestrator => {
                self.show_toast("编排者为流程起点，不能删除", cx);
            }
        }
    }

    fn finish_canvas_interaction(&mut self, cx: &mut Context<Self>) {
        let Some(interaction) = self
            .extensions
            .workflow_studio
            .as_mut()
            .and_then(|f| f.interaction.take())
        else {
            return;
        };
        match interaction {
            CanvasInteraction::Panning {
                start_mouse,
                moved,
                ..
            } => {
                // Plain click (without dragging) on canvas hit-tests ALL wires (rework loops,
                // outer loop, and forward pipes) so clicking ANY curve selects it for reconnection
                // or Delete/Backspace. Clicking pure empty space returns focus to Orchestrator.
                if !moved
                    && let Some(f_ref) = self.extensions.workflow_studio.as_ref()
                {
                    let (vx, vy, _, _) = f_ref.viewport_bounds.get();
                    let vp_x = start_mouse.0 - vx;
                    let vp_y = start_mouse.1 - vy;
                    let z = f_ref.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
                    let rects = collect_node_rects(f_ref);
                    let vertical = is_vertical_canvas(&rects, f_ref.layout_dir);
                    let forward_edges = build_forward_edges(f_ref, &rects, f_ref.pan_offset, z);
                    let rework_curves =
                        build_rework_curves(f_ref, &rects, vertical, f_ref.pan_offset, z, cx);
                    let outer_loop =
                        build_outer_loop(f_ref, &rects, vertical, f_ref.pan_offset, z, cx);
                    let hit_rework = rework_curves
                        .iter()
                        .find(|arc| {
                            hit_test_loop_axis(vp_x, vp_y, arc.from_pt, arc.to_pt, arc.axis, 11.0)
                        })
                        .map(|arc| arc.from_idx);
                    let hit_outer = outer_loop.as_ref().is_some_and(|outer| {
                        hit_test_loop_axis(vp_x, vp_y, outer.from_pt, outer.to_pt, outer.axis, 11.0)
                    });
                    let hit_forward = forward_edges
                        .iter()
                        .find(|e| {
                            hit_test_cubic_bezier(vp_x, vp_y, e.p0, e.c0, e.c1, e.p1, 10.0)
                        })
                        .map(|e| e.insert_index);
                    if let Some(f) = self.extensions.workflow_studio.as_mut() {
                        if let Some(from_idx) = hit_rework {
                            f.selection = WorkflowSelection::ReworkEdge(from_idx);
                        } else if hit_outer {
                            f.selection = WorkflowSelection::OuterLoopEdge;
                        } else if let Some(edge_idx) = hit_forward {
                            f.selection = WorkflowSelection::ForwardEdge(edge_idx);
                        } else {
                            f.selection = WorkflowSelection::Orchestrator;
                        }
                    }
                }
            }
            CanvasInteraction::DraggingNode { node, moved, .. } => {
                let _ = moved;
                if let Some(f) = self.extensions.workflow_studio.as_mut() {
                    f.selection = match node {
                        CanvasNodeId::Orchestrator | CanvasNodeId::End => {
                            WorkflowSelection::Orchestrator
                        }
                        CanvasNodeId::Stage(idx) => WorkflowSelection::Stage(idx),
                    };
                }
            }
            CanvasInteraction::ConnectingWire {
                op,
                hovered_target,
                ..
            } => {
                self.apply_wire_drag_result(op, hovered_target, cx);
            }
        }
        cx.notify();
    }

    /// Commits a completed wire connection, edge endpoint reconnection, or blank-space disconnect.
    fn apply_wire_drag_result(
        &mut self,
        op: WireDragOp,
        hovered_target: Option<CanvasNodeId>,
        cx: &mut Context<Self>,
    ) {
        // React Flow / Blender gesture: dragging ANY existing edge endpoint off into empty canvas
        // cleanly deletes/disconnects that edge!
        let Some(target) = hovered_target else {
            if wire_op_disconnects_on_blank(op) {
                match op {
                    WireDragOp::RetargetForward { link_idx }
                    | WireDragOp::RebaseForward { link_idx } => {
                        if let Some(f) = self.extensions.workflow_studio.as_mut()
                            && link_idx < f.forward_links.len()
                        {
                            f.forward_links.remove(link_idx);
                            f.selection = WorkflowSelection::Orchestrator;
                        }
                        self.show_toast("已断开连线", cx);
                    }
                    WireDragOp::RetargetRework { from_idx }
                    | WireDragOp::RebaseRework {
                        old_from_idx: from_idx,
                        ..
                    } => {
                        if let Some(f) = self.extensions.workflow_studio.as_mut()
                            && let Some(st) = f.stages.get_mut(from_idx)
                        {
                            st.rework_target_stage_id = None;
                            f.selection = WorkflowSelection::Stage(from_idx);
                        }
                        self.show_toast("已断开打回回路连线", cx);
                    }
                    WireDragOp::RetargetOuterLoop => {
                        if let Some(f) = self.extensions.workflow_studio.as_mut() {
                            f.loop_enabled = false;
                            f.selection = WorkflowSelection::Orchestrator;
                        }
                        self.show_toast("已断开多轮闭环 Loop", cx);
                    }
                    _ => {}
                }
            }
            return;
        };

        let fixed_node = self
            .extensions
            .workflow_studio
            .as_ref()
            .and_then(|f| forward_fixed_node(f, op));
        if !is_valid_wire_target(op, target, fixed_node) {
            return;
        }

        match (op, target) {
            // 1. Retarget existing forward link arrowhead: (src -> new_dst)
            (WireDragOp::RetargetForward { link_idx }, new_dst) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && link_idx < f.forward_links.len()
                    && let Some(dst_key) = node_key(f, new_dst)
                {
                    let (src_key, _) = f.forward_links.remove(link_idx);
                    set_forward_link(&mut f.forward_links, src_key, dst_key);
                    let sel = f.forward_links.len().saturating_sub(1);
                    f.selection = WorkflowSelection::ForwardEdge(sel);
                }
                self.show_toast("已切换连线目标节点", cx);
            }
            // 2. Rebase existing forward link tail: (new_src -> dst)
            (WireDragOp::RebaseForward { link_idx }, new_src) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && link_idx < f.forward_links.len()
                    && let Some(src_key) = node_key(f, new_src)
                {
                    let (_, dst_key) = f.forward_links.remove(link_idx);
                    set_forward_link(&mut f.forward_links, src_key, dst_key);
                    let sel = f.forward_links.len().saturating_sub(1);
                    f.selection = WorkflowSelection::ForwardEdge(sel);
                }
                self.show_toast("已切换连线起点节点", cx);
            }
            // 3. Orchestrator output -> Stage(k)
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::Orchestrator,
                    ..
                },
                CanvasNodeId::Stage(k),
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(dst_key) = f.stages.get(k).map(|s| s.id.clone())
                {
                    set_forward_link(
                        &mut f.forward_links,
                        CANVAS_KEY_ORCHESTRATOR.to_owned(),
                        dst_key,
                    );
                    let sel = f.forward_links.len().saturating_sub(1);
                    f.selection = WorkflowSelection::ForwardEdge(sel);
                }
                self.show_toast("已连接编排者起点", cx);
            }
            // 4. Stage(i) main output -> End
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::Stage(i),
                    loop_handle: false,
                },
                CanvasNodeId::End,
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(src_key) = f.stages.get(i).map(|s| s.id.clone())
                {
                    set_forward_link(&mut f.forward_links, src_key, CANVAS_KEY_END.to_owned());
                    let sel = f.forward_links.len().saturating_sub(1);
                    f.selection = WorkflowSelection::ForwardEdge(sel);
                }
                self.show_toast("已连向终点「本轮验收」", cx);
            }
            // 5. Stage(i) main output -> Stage(j):
            //    If j is already upstream of i (or self), create Rework Loop; otherwise create real forward link!
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::Stage(i),
                    loop_handle: false,
                },
                CanvasNodeId::Stage(j),
            ) => {
                let is_back = self
                    .extensions
                    .workflow_studio
                    .as_ref()
                    .is_some_and(|f| is_upstream_or_self(&f.stages, &f.forward_links, j, i));
                if is_back {
                    if let Some(f) = self.extensions.workflow_studio.as_mut()
                        && let Some(target_id) = f.stages.get(j).map(|s| s.id.clone())
                        && let Some(st) = f.stages.get_mut(i)
                    {
                        st.rework_target_stage_id = Some(target_id);
                        if st.max_reworks == 0 {
                            st.max_reworks = 2;
                        }
                        f.selection = WorkflowSelection::ReworkEdge(i);
                    }
                    self.show_toast("已建立打回回路", cx);
                } else {
                    if let Some(f) = self.extensions.workflow_studio.as_mut()
                        && let Some(src_key) = f.stages.get(i).map(|s| s.id.clone())
                        && let Some(dst_key) = f.stages.get(j).map(|s| s.id.clone())
                    {
                        set_forward_link(&mut f.forward_links, src_key, dst_key);
                        let sel = f.forward_links.len().saturating_sub(1);
                        f.selection = WorkflowSelection::ForwardEdge(sel);
                    }
                    self.show_toast("已建立节点连线", cx);
                }
            }
            // 6. Dedicated Rework Loop handle or RetargetRework -> Stage(j)
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::Stage(i),
                    loop_handle: true,
                }
                | WireDragOp::RetargetRework { from_idx: i },
                CanvasNodeId::Stage(j),
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(target_id) = f.stages.get(j).map(|s| s.id.clone())
                    && let Some(st) = f.stages.get_mut(i)
                {
                    st.rework_target_stage_id = Some(target_id);
                    if st.max_reworks == 0 {
                        st.max_reworks = 2;
                    }
                    f.selection = WorkflowSelection::ReworkEdge(i);
                }
                self.show_toast("已连接/切换打回回路目标", cx);
            }
            // 7. RebaseRework: move source tail of an existing rework wire to Stage(new_from)
            (
                WireDragOp::RebaseRework {
                    old_from_idx,
                    fixed_target_idx,
                },
                CanvasNodeId::Stage(new_from),
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(target_id) = f.stages.get(fixed_target_idx).map(|s| s.id.clone())
                {
                    if old_from_idx != new_from
                        && let Some(old_st) = f.stages.get_mut(old_from_idx)
                    {
                        old_st.rework_target_stage_id = None;
                    }
                    if let Some(new_st) = f.stages.get_mut(new_from) {
                        new_st.rework_target_stage_id = Some(target_id);
                        if new_st.max_reworks == 0 {
                            new_st.max_reworks = 2;
                        }
                    }
                    f.selection = WorkflowSelection::ReworkEdge(new_from);
                }
                self.show_toast("已切换打回回路起点", cx);
            }
            // 8. Outer Loop connect/retarget -> Orchestrator or Stage(k)
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::End,
                    ..
                }
                | WireDragOp::RetargetOuterLoop,
                CanvasNodeId::Orchestrator,
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut() {
                    f.loop_enabled = true;
                    f.next_round_entry_stage_id = None;
                    f.selection = WorkflowSelection::OuterLoopEdge;
                }
                self.show_toast("已将下一轮 Loop 入口切换为编排者 / 第 1 阶段", cx);
            }
            (
                WireDragOp::ConnectFrom {
                    from: CanvasNodeId::End,
                    ..
                }
                | WireDragOp::RetargetOuterLoop,
                CanvasNodeId::Stage(k),
            ) => {
                if let Some(f) = self.extensions.workflow_studio.as_mut()
                    && let Some(target_id) = f.stages.get(k).map(|s| s.id.clone())
                {
                    f.loop_enabled = true;
                    f.next_round_entry_stage_id = Some(target_id);
                    f.selection = WorkflowSelection::OuterLoopEdge;
                }
                self.show_toast("已切换下一轮 Loop 入口节点", cx);
            }
            _ => {}
        }
    }

    fn render_workflow_canvas_viewport(
        &self,
        form: &WorkflowFormState,
        roles: &[RoleDefinition],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = form.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let zoom_pct = (z * 100.0).round() as i32;
        let pan = form.pan_offset;
        let rects = collect_node_rects(form);
        let vertical = is_vertical_canvas(&rects, form.layout_dir);
        let forward_edges = build_forward_edges(form, &rects, pan, z);
        let rework_curves = build_rework_curves(form, &rects, vertical, pan, z, cx);
        let outer_loop = build_outer_loop(form, &rects, vertical, pan, z, cx);

        let active_wire = match &form.interaction {
            Some(CanvasInteraction::ConnectingWire {
                op,
                anchor_world_pt,
                cursor_world_pt,
                hovered_target,
            }) => Some((*op, *anchor_world_pt, *cursor_world_pt, *hovered_target)),
            _ => None,
        };
        let is_panning = matches!(form.interaction, Some(CanvasInteraction::Panning { .. }));

        let card_radius = px((12.0 * z).clamp(7.0, 16.0));
        let card_px = px(13.0 * z);
        let card_py = px(9.0 * z);
        let card_footer_py = px(6.5 * z);
        let icon_box_sz = px((28.0 * z).clamp(16.0, 40.0));
        let icon_sz = (13.5 * z).clamp(8.5, 19.0);
        let title_sz = px((13.0 * z).clamp(7.0, 19.0));
        let title_lh = px((17.5 * z).clamp(9.5, 25.0));
        let micro_sz = px((10.8 * z).clamp(6.5, 15.0));
        let micro_lh = px((14.5 * z).clamp(8.5, 20.0));
        let dot_sz = px((6.0 * z).clamp(4.0, 8.5));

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

        // Helper closure to compute target-highlight state when a wire is being dragged
        let active_fixed_node = active_wire.and_then(|(op, _, _, _)| forward_fixed_node(form, op));
        let wire_target_state = |node_id: CanvasNodeId| -> (bool, bool, bool) {
            // returns (is_eligible_target, is_hovered_valid, is_hovered_invalid)
            let Some((op, _, _, hov)) = active_wire else {
                return (false, false, false);
            };
            let eligible = is_valid_wire_target(op, node_id, active_fixed_node);
            let is_hov = hov == Some(node_id);
            (eligible, is_hov && eligible, is_hov && !eligible)
        };
        let (linked_order, _) = traverse_linked_stage_indices(&form.stages, &form.forward_links);

        let mut node_elements: Vec<AnyElement> = Vec::with_capacity(rects.len());

        // 1. Orchestrator Node Card + Ports
        if let Some(r) = find_rect(&rects, CanvasNodeId::Orchestrator) {
            let (vp_x, vp_y) = world_to_vp(r.x, r.y, pan, z);
            let vw = r.w * z;
            let vh = r.h * z;
            let (eligible, hov_valid, hov_invalid) = wire_target_state(CanvasNodeId::Orchestrator);
            let border_col = if hov_valid || orch_selected || eligible {
                ACCENT_BLUE
            } else if hov_invalid {
                ACCENT_RED
            } else {
                BORDER_STRONG
            };
            let bg_col = if hov_valid {
                ACCENT_BLUE_BG
            } else if hov_invalid {
                ACCENT_RED_BG
            } else {
                BG_CARD
            };
            let start_world = (r.x, r.y);
            let has_outer_to_orch =
                form.loop_enabled && form.next_round_entry_stage_id.is_none();

            node_elements.push(
                div()
                    .id("wf-canvas-node-orch")
                    .absolute()
                    .left(px(vp_x))
                    .top(px(vp_y))
                    .w(px(vw))
                    .h(px(vh))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                window.focus(&f.canvas_focus, cx);
                                f.interaction = Some(CanvasInteraction::DraggingNode {
                                    node: CanvasNodeId::Orchestrator,
                                    start_mouse: (
                                        f32::from(ev.position.x),
                                        f32::from(ev.position.y),
                                    ),
                                    start_world_pos: start_world,
                                    moved: false,
                                });
                                cx.notify();
                            }
                        }),
                    )
                    // Inner card surface
                    .child(
                        div()
                            .size_full()
                            .rounded(card_radius)
                            .bg(c(bg_col))
                            .border_1()
                            .border_color(c(border_col))
                            .shadow(card_shadow())
                            .overflow_hidden()
                            .hover(|s| {
                                s.border_color(c(if orch_selected || hov_valid {
                                    ACCENT_BLUE
                                } else {
                                    TEXT_MUTED
                                }))
                            })
                            .flex()
                            .flex_col()
                            .justify_between()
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
                                            .child(
                                                icon(IconName::Sparkles, icon_sz)
                                                    .text_color(c(orch_color)),
                                            ),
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
                                                    .line_height(title_lh)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(c(TEXT_PRIMARY))
                                                    .child(wf_title),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(micro_sz)
                                                    .line_height(micro_lh)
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
                                            .child(
                                                div().size(dot_sz).rounded_full().bg(c(orch_color)),
                                            )
                                            .child(
                                                div()
                                                    .text_size(micro_sz)
                                                    .line_height(micro_lh)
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
                                            .line_height(micro_lh)
                                            .text_color(c(TEXT_MUTED))
                                            .child(format!("{} stages", form.stages.len())),
                                    ),
                            ),
                    )
                    // Outer Loop target port (top in horizontal layout, right in vertical layout)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from("wf-port-orch-loop-in"),
                            left_px: if vertical { vw } else { vw * 0.5 },
                            top_px: if vertical { vh * 0.5 } else { 0.0 },
                            zoom: z,
                            accent_color: ACCENT_BLUE,
                            filled: has_outer_to_orch,
                            pulsing: hov_valid || eligible,
                            tooltip_text: "多轮闭环 Loop 入口（可从「本轮验收」拖线连入）",
                            drag_op: None,
                        },
                        cx,
                    ))
                    // Forward output port (draggable! drag onto any stage to set Stage 1)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from("wf-port-orch-out"),
                            left_px: if vertical { vw * 0.5 } else { vw },
                            top_px: if vertical { vh } else { vh * 0.5 },
                            zoom: z,
                            accent_color: ACCENT_BLUE,
                            filled: false,
                            pulsing: false,
                            tooltip_text: "按住拖线到任意阶段，将其设为第 1 阶段",
                            drag_op: Some((
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::Orchestrator,
                                    loop_handle: false,
                                },
                                if vertical {
                                    r.bottom_port()
                                } else {
                                    r.right_port()
                                },
                            )),
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        // 2. Stage Node Cards + Interactive Ports
        for (idx, st) in form.stages.iter().enumerate() {
            let Some(r) = find_rect(&rects, CanvasNodeId::Stage(idx)) else {
                continue;
            };
            let (vp_x, vp_y) = world_to_vp(r.x, r.y, pan, z);
            let vw = r.w * z;
            let vh = r.h * z;
            let selected = form.selection == WorkflowSelection::Stage(idx);
            let role = roles.iter().find(|role| role.meta.id == st.role_id);
            let role_color = role
                .map(|role| role_color_token(role.meta.color))
                .unwrap_or(ACCENT_BLUE);
            let role_name = role
                .map(|role| role.meta.name.clone())
                .unwrap_or_else(|| st.role_id.clone());
            let role_icon = role
                .map(|role| role_kind_icon(role.meta.kind))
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
            let has_rework_out = explicit_rework_target(form, idx).is_some();
            let has_outer_in = form.loop_enabled
                && form.next_round_entry_stage_id.as_deref() == Some(st.id.as_str());
            let (eligible, hov_valid, hov_invalid) =
                wire_target_state(CanvasNodeId::Stage(idx));
            let active_wire_amber = active_wire.is_some_and(|(op, _, _, hov)| {
                wire_op_is_amber(op, hov, &form.stages, &form.forward_links)
            });
            let active_wire_color = if active_wire_amber {
                ACCENT_AMBER
            } else {
                ACCENT_BLUE
            };
            let active_wire_bg = if active_wire_amber {
                ACCENT_AMBER_BG
            } else {
                ACCENT_BLUE_BG
            };
            let border_col = if hov_valid {
                active_wire_color
            } else if hov_invalid {
                ACCENT_RED
            } else if selected {
                ACCENT_BLUE
            } else if eligible {
                active_wire_color
            } else {
                BORDER_STRONG
            };
            let bg_col = if hov_valid {
                active_wire_bg
            } else if hov_invalid {
                ACCENT_RED_BG
            } else {
                BG_CARD
            };

            let mut meta_parts = vec![role_name];
            if let Some(mode) = role.and_then(|role| role.meta.mode.as_deref()) {
                meta_parts.push(role_mode_label(mode).to_owned());
            }
            let meta_line = meta_parts.join(" · ");
            let start_world = (r.x, r.y);
            let left_world = r.left_port();
            let bottom_world = r.bottom_port();
            let right_world = r.right_port();

            let is_outer_drag = matches!(
                active_wire,
                Some((
                    WireDragOp::RetargetOuterLoop
                        | WireDragOp::ConnectFrom {
                            from: CanvasNodeId::End,
                            ..
                        },
                    _,
                    _,
                    _
                ))
            );
            let is_rework_drag = active_wire_amber;
            let chain_rank = linked_order.iter().position(|&si| si == idx);

            node_elements.push(
                div()
                    .id(SharedString::from(format!("wf-canvas-stage-{idx}")))
                    .absolute()
                    .left(px(vp_x))
                    .top(px(vp_y))
                    .w(px(vw))
                    .h(px(vh))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                window.focus(&f.canvas_focus, cx);
                                f.interaction = Some(CanvasInteraction::DraggingNode {
                                    node: CanvasNodeId::Stage(idx),
                                    start_mouse: (
                                        f32::from(ev.position.x),
                                        f32::from(ev.position.y),
                                    ),
                                    start_world_pos: start_world,
                                    moved: false,
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .size_full()
                            .rounded(card_radius)
                            .bg(c(bg_col))
                            .border_1()
                            .border_color(c(border_col))
                            .shadow(card_shadow())
                            .overflow_hidden()
                            .hover(|s| {
                                s.border_color(c(if selected || hov_valid {
                                    border_col
                                } else {
                                    TEXT_MUTED
                                }))
                            })
                            .flex()
                            .flex_col()
                            .justify_between()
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
                                                    .child(
                                                        icon(role_icon, icon_sz)
                                                            .text_color(c(role_color)),
                                                    ),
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
                                                            .line_height(title_lh)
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
                                                                        (11.0 * z)
                                                                            .clamp(7.5, 14.5),
                                                                    ))
                                                                },
                                                            )
                                                            .child(
                                                                div()
                                                                    .truncate()
                                                                    .text_size(micro_sz)
                                                                    .line_height(micro_lh)
                                                                    .text_color(c(TEXT_MUTED))
                                                                    .child(meta_line),
                                                            ),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .font_family("JetBrains Mono")
                                                    .text_size(micro_sz)
                                                    .text_color(c(if chain_rank.is_some() {
                                                        TEXT_MUTED
                                                    } else {
                                                        ACCENT_AMBER
                                                    }))
                                                    .child(match chain_rank {
                                                        Some(r) => format!("{:02}", r + 1),
                                                        None => "未连线".to_owned(),
                                                    }),
                                            )
                                            .when(selected && form.stages.len() > 1, |row| {
                                                row.child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "wf-card-del-{idx}"
                                                        )))
                                                        .size(px((18.0 * z).clamp(15.0, 22.0)))
                                                        .rounded(px(RADIUS_MD))
                                                        .cursor_pointer()
                                                        .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .tooltip(tip("删除此阶段 (Delete)"))
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            |_, _, cx| cx.stop_propagation(),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                this.remove_workflow_stage(idx, cx);
                                                                this.show_toast(
                                                                    "已删除阶段节点",
                                                                    cx,
                                                                );
                                                            },
                                                        ))
                                                        .child(
                                                            icon(
                                                                IconName::Trash,
                                                                (10.5 * z).clamp(8.5, 13.0),
                                                            )
                                                            .text_color(c(ACCENT_RED_TEXT)),
                                                        ),
                                                )
                                            }),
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
                                            .child(div().size(dot_sz).rounded_full().bg(c(
                                                if is_manual {
                                                    ACCENT_AMBER
                                                } else {
                                                    ACCENT_GREEN
                                                },
                                            )))
                                            .child(
                                                div()
                                                    .text_size(micro_sz)
                                                    .line_height(micro_lh)
                                                    .text_color(c(if is_manual {
                                                        ACCENT_AMBER
                                                    } else {
                                                        TEXT_SECONDARY
                                                    }))
                                                    .child(if is_manual {
                                                        "人工确认"
                                                    } else {
                                                        "自动推进"
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family("JetBrains Mono")
                                            .text_size(micro_sz)
                                            .line_height(micro_lh)
                                            .text_color(c(TEXT_MUTED))
                                            .child(if st_artifact.is_empty() {
                                                "auto.md".to_owned()
                                            } else {
                                                st_artifact
                                            }),
                                    ),
                            ),
                    )
                    // Left port (forward input in horizontal; rework loop handle in vertical)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from(format!("wf-port-st-left-{idx}")),
                            left_px: 0.0,
                            top_px: vh * 0.5,
                            zoom: z,
                            accent_color: if vertical { ACCENT_AMBER } else { active_wire_color },
                            filled: vertical && has_rework_out,
                            pulsing: if vertical {
                                is_rework_drag && (eligible || hov_valid)
                            } else {
                                !is_rework_drag && !is_outer_drag && (eligible || hov_valid)
                            },
                            tooltip_text: if vertical {
                                "打回回路端口：按住拖线连向前置或当前阶段"
                            } else {
                                "阶段输入端口"
                            },
                            drag_op: vertical.then_some((
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::Stage(idx),
                                    loop_handle: true,
                                },
                                left_world,
                            )),
                        },
                        cx,
                    ))
                    // Top port (forward input in vertical; Outer Loop entry target in horizontal)
                    .when(vertical || has_outer_in || is_outer_drag, |el| {
                        el.child(render_port_handle(
                            PortHandleSpec {
                                port_id: SharedString::from(format!("wf-port-st-top-{idx}")),
                                left_px: vw * 0.5,
                                top_px: 0.0,
                                zoom: z,
                                accent_color: ACCENT_BLUE,
                                filled: !vertical && has_outer_in,
                                pulsing: if vertical {
                                    !is_rework_drag && !is_outer_drag && (eligible || hov_valid)
                                } else {
                                    is_outer_drag && (eligible || hov_valid)
                                },
                                tooltip_text: if vertical {
                                    "阶段输入端口"
                                } else {
                                    "下一轮 Loop 入口端口"
                                },
                                drag_op: None,
                            },
                            cx,
                        ))
                    })
                    // Right port (forward/rework output in horizontal; Outer Loop target / drag in vertical)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from(format!("wf-port-st-right-{idx}")),
                            left_px: vw,
                            top_px: vh * 0.5,
                            zoom: z,
                            accent_color: ACCENT_BLUE,
                            filled: vertical && has_outer_in,
                            pulsing: vertical && is_outer_drag && (eligible || hov_valid),
                            tooltip_text: "按住拖线连接到任意节点（向后切换顺序，向前建立打回 Loop）",
                            drag_op: Some((
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::Stage(idx),
                                    loop_handle: false,
                                },
                                right_world,
                            )),
                        },
                        cx,
                    ))
                    // Bottom port (dedicated rework handle in horizontal; forward/rework output in vertical)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from(format!("wf-port-st-bot-{idx}")),
                            left_px: vw * 0.5,
                            top_px: vh,
                            zoom: z,
                            accent_color: if vertical { ACCENT_BLUE } else { ACCENT_AMBER },
                            filled: !vertical && has_rework_out,
                            pulsing: !vertical && is_rework_drag && (eligible || hov_valid),
                            tooltip_text: if vertical {
                                "按住拖线连接到任意节点（向下切换顺序，向上建立打回 Loop）"
                            } else {
                                "打回回路端口：按住拖线连向前置或当前阶段"
                            },
                            drag_op: Some((
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::Stage(idx),
                                    loop_handle: !vertical,
                                },
                                bottom_world,
                            )),
                        },
                        cx,
                    ))
                    // Floating Railway/Dify-style quick node toolbar when selected
                    .when(selected && form.interaction.is_none(), |el| {
                        let stage_count = form.stages.len();
                        el.child(
                            div()
                                .id(SharedString::from(format!("wf-node-toolbar-{idx}")))
                                .absolute()
                                .top(px(-34.0))
                                .left(px(0.0))
                                .w(px(vw))
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .p_0p5()
                                        .rounded_md()
                                        .bg(c(BG_FLOAT))
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                        .shadow(popover_shadow())
                                        .flex()
                                        .items_center()
                                        .gap_0p5()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation();
                                        })
                                        .when(idx > 0, |bar| {
                                            bar.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "wf-ntb-prev-{idx}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(RADIUS_MD))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .tooltip(tip("前移执行顺序"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.move_workflow_stage(idx, idx - 1, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::ArrowLeft, 11.5)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                        })
                                        .when(idx + 1 < stage_count, |bar| {
                                            bar.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "wf-ntb-next-{idx}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(RADIUS_MD))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(BG_HOVER)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .tooltip(tip("后移执行顺序"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.move_workflow_stage(idx, idx + 1, cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::ArrowRight, 11.5)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(SharedString::from(format!("wf-ntb-dup-{idx}")))
                                                .size(px(22.0))
                                                .rounded(px(RADIUS_MD))
                                                .cursor_pointer()
                                                .hover(|s| s.bg(c(BG_HOVER)))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .tooltip(tip("复制此阶段"))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.duplicate_workflow_stage(
                                                            idx, window, cx,
                                                        );
                                                    },
                                                ))
                                                .child(
                                                    icon(IconName::Copy, 11.0)
                                                        .text_color(c(TEXT_SECONDARY)),
                                                ),
                                        )
                                        .when(stage_count > 1, |bar| {
                                            bar.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "wf-ntb-del-{idx}"
                                                    )))
                                                    .size(px(22.0))
                                                    .rounded(px(RADIUS_MD))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .tooltip(tip("删除此阶段 (Delete)"))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.remove_workflow_stage(idx, cx);
                                                        this.show_toast("已删除阶段节点", cx);
                                                    }))
                                                    .child(
                                                        icon(IconName::Trash, 11.0)
                                                            .text_color(c(ACCENT_RED_TEXT)),
                                                    ),
                                            )
                                        }),
                                ),
                        )
                    })
                    .into_any_element(),
            );
        }

        // 3. End / Terminal Checkpoint Card + Loop Output Ports
        if let Some(r) = find_rect(&rects, CanvasNodeId::End) {
            let (vp_x, vp_y) = world_to_vp(r.x, r.y, pan, z);
            let vw = r.w * z;
            let vh = r.h * z;
            let start_world = (r.x, r.y);
            let top_world = r.top_port();
            let right_world = r.right_port();

            node_elements.push(
                div()
                    .id("wf-canvas-node-end")
                    .absolute()
                    .left(px(vp_x))
                    .top(px(vp_y))
                    .w(px(vw))
                    .h(px(vh))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                window.focus(&f.canvas_focus, cx);
                                f.interaction = Some(CanvasInteraction::DraggingNode {
                                    node: CanvasNodeId::End,
                                    start_mouse: (
                                        f32::from(ev.position.x),
                                        f32::from(ev.position.y),
                                    ),
                                    start_world_pos: start_world,
                                    moved: false,
                                });
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .size_full()
                            .rounded(card_radius)
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(if orch_selected {
                                ACCENT_BLUE
                            } else {
                                BORDER_STRONG
                            }))
                            .shadow(card_shadow())
                            .overflow_hidden()
                            .hover(|s| s.border_color(c(ACCENT_GREEN)))
                            .px(card_px)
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
                                            .line_height(title_lh)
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
                                            .line_height(micro_lh)
                                            .text_color(c(TEXT_MUTED))
                                            .child(if form.loop_enabled {
                                                "拖端口改 Loop 入口"
                                            } else {
                                                "拖端口开启 Loop"
                                            }),
                                    ),
                            ),
                    )
                    // Forward input port (left in horizontal; top in vertical)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from("wf-port-end-in"),
                            left_px: if vertical { vw * 0.5 } else { 0.0 },
                            top_px: if vertical { 0.0 } else { vh * 0.5 },
                            zoom: z,
                            accent_color: ACCENT_GREEN,
                            filled: false,
                            pulsing: wire_target_state(CanvasNodeId::End).0,
                            tooltip_text: "验收输入端口",
                            drag_op: None,
                        },
                        cx,
                    ))
                    // Top Loop output port (horizontal primary Loop handle)
                    .when(!vertical, |el| {
                        el.child(render_port_handle(
                            PortHandleSpec {
                                port_id: SharedString::from("wf-port-end-top"),
                                left_px: vw * 0.5,
                                top_px: 0.0,
                                zoom: z,
                                accent_color: ACCENT_BLUE,
                                filled: form.loop_enabled,
                                pulsing: false,
                                tooltip_text: "按住拖线到「编排者」或任意阶段，连接多轮迭代 Loop",
                                drag_op: Some((
                                    WireDragOp::ConnectFrom {
                                        from: CanvasNodeId::End,
                                        loop_handle: true,
                                    },
                                    top_world,
                                )),
                            },
                            cx,
                        ))
                    })
                    // Right Loop output port (primary Loop handle in vertical; extra handle in horizontal)
                    .child(render_port_handle(
                        PortHandleSpec {
                            port_id: SharedString::from("wf-port-end-right"),
                            left_px: vw,
                            top_px: vh * 0.5,
                            zoom: z,
                            accent_color: ACCENT_BLUE,
                            filled: vertical && form.loop_enabled,
                            pulsing: false,
                            tooltip_text: "按住拖线到「编排者」或任意阶段，连接多轮迭代 Loop",
                            drag_op: Some((
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::End,
                                    loop_handle: true,
                                },
                                right_world,
                            )),
                        },
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        // 4. Interactive Edge Overlays: `+` Insert Buttons on Forward Pipes + Opaque Loop Pills with inline `×` Disconnect
        let mut edge_overlay_elements: Vec<AnyElement> = Vec::new();
        let plus_sz = (22.0 * z).clamp(16.0, 26.0);
        for edge in &forward_edges {
            let ins_idx = edge.insert_index;
            let is_manual = edge.is_manual_gate;
            edge_overlay_elements.push(
                div()
                    .id(SharedString::from(format!("wf-edge-insert-{ins_idx}")))
                    .absolute()
                    .left(px(edge.mid_vp.0 - plus_sz * 0.5))
                    .top(px(edge.mid_vp.1 - plus_sz * 0.5))
                    .size(px(plus_sz))
                    .rounded_full()
                    .bg(c(BG_CANVAS))
                    .border_1()
                    .border_color(c(if is_manual {
                        BORDER_STRONG
                    } else {
                        BORDER_SUBTLE
                    }))
                    .cursor_pointer()
                    .hover(|s| s.bg(c(BG_CARD)).border_color(c(ACCENT_BLUE)))
                    .tooltip(tip(if is_manual {
                        "人工确认闸门 · 点击在此处插入新阶段"
                    } else {
                        "点击在此处插入新阶段"
                    }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.insert_workflow_stage_on_link(Some(ins_idx), window, cx);
                    }))
                    .child(
                        icon(IconName::Plus, (10.5 * z).clamp(8.0, 13.5))
                            .text_color(c(TEXT_MUTED)),
                    )
                    .into_any_element(),
            );
        }

        let pill_h = (24.0 * z).clamp(18.0, 30.0);
        for arc in &rework_curves {
            let from_idx = arc.from_idx;
            let highlighted = arc.highlighted;
            let selected_edge = arc.selected_edge;
            let label = arc.label.clone();
            edge_overlay_elements.push(
                div()
                    .absolute()
                    .left(px(arc.pill_vp.0 - 110.0 * z))
                    .top(px(arc.pill_vp.1 - pill_h * 0.5))
                    .w(px(220.0 * z))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("wf-rework-pill-{from_idx}")))
                            .h(px(pill_h))
                            .pl(px(9.0 * z))
                            .pr(px(5.0 * z))
                            .rounded_full()
                            .bg(c(if selected_edge {
                                ACCENT_AMBER_BG
                            } else {
                                BG_CANVAS
                            }))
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
                            .text_size(px((11.0 * z).clamp(8.5, 13.5)))
                            .text_color(c(if highlighted {
                                ACCENT_AMBER
                            } else {
                                TEXT_SECONDARY
                            }))
                            .tooltip(tip("点击选中此连线（按 Delete / Backspace 可删除）"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    window.focus(&f.canvas_focus, cx);
                                    f.selection = WorkflowSelection::ReworkEdge(from_idx);
                                    cx.notify();
                                }
                            }))
                            .child(
                                icon(IconName::Undo2, (10.5 * z).clamp(8.0, 13.0)).text_color(c(
                                    if highlighted { ACCENT_AMBER } else { TEXT_MUTED },
                                )),
                            )
                            .child(label)
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "wf-rework-disconnect-{from_idx}"
                                    )))
                                    .ml_0p5()
                                    .size(px((16.0 * z).clamp(13.0, 20.0)))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip("断开此打回连线"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(f) = this.extensions.workflow_studio.as_mut()
                                            && let Some(st) = f.stages.get_mut(from_idx)
                                        {
                                            st.rework_target_stage_id = None;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        icon(IconName::X, (9.5 * z).clamp(7.5, 12.0))
                                            .text_color(c(TEXT_MUTED)),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if let Some(outer) = &outer_loop {
            let highlighted = outer.highlighted;
            let selected_edge = outer.selected_edge;
            let label = outer.label.clone();
            edge_overlay_elements.push(
                div()
                    .absolute()
                    .left(px(outer.pill_vp.0 - 140.0 * z))
                    .top(px(outer.pill_vp.1 - pill_h * 0.5))
                    .w(px(280.0 * z))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("wf-canvas-outer-loop-pill")
                            .h(px(pill_h))
                            .pl(px(10.0 * z))
                            .pr(px(5.0 * z))
                            .rounded_full()
                            .bg(c(if selected_edge {
                                ACCENT_BLUE_BG
                            } else {
                                BG_CANVAS
                            }))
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
                            .gap_1()
                            .text_size(px((11.0 * z).clamp(8.5, 13.5)))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(if highlighted {
                                ACCENT_BLUE
                            } else {
                                TEXT_SECONDARY
                            }))
                            .tooltip(tip("点击选中此闭环连线（按 Delete / Backspace 可断开）"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    window.focus(&f.canvas_focus, cx);
                                    f.selection = WorkflowSelection::OuterLoopEdge;
                                    cx.notify();
                                }
                            }))
                            .child(
                                icon(IconName::RefreshCw, (10.5 * z).clamp(8.0, 13.0))
                                    .text_color(c(ACCENT_BLUE)),
                            )
                            .child(label)
                            .child(
                                div()
                                    .id("wf-outer-loop-disconnect")
                                    .ml_0p5()
                                    .size(px((16.0 * z).clamp(13.0, 20.0)))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(ACCENT_RED_BG)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(tip("关闭多轮闭环 Loop"))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                            f.loop_enabled = false;
                                            cx.notify();
                                        }
                                    }))
                                    .child(
                                        icon(IconName::X, (9.5 * z).clamp(7.5, 12.0))
                                            .text_color(c(TEXT_MUTED)),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // 4.5. Draggable Edge Reconnect Endpoint Handles on the currently selected edge
        // (rendered ABOVE node cards so users can always grab an edge's arrowhead/tail and move
        // it directly to another node — standard React Flow / Figma FigJam edge reconnection).
        let mut edge_reconnect_handles: Vec<AnyElement> = Vec::new();
        if active_wire.is_none() {
            match form.selection {
                WorkflowSelection::ReworkEdge(sel_idx) => {
                    if let Some(arc) = rework_curves.iter().find(|a| a.from_idx == sel_idx) {
                        edge_reconnect_handles.push(render_edge_endpoint_handle(
                            SharedString::from(format!("wf-rw-retarget-{sel_idx}")),
                            arc.to_pt,
                            z,
                            ACCENT_AMBER,
                            "按住拖到其他前置/当前节点切换打回目标（拖到空白处松开断开）",
                            WireDragOp::RetargetRework { from_idx: sel_idx },
                            arc.from_world_pt,
                            arc.to_world_pt,
                            cx,
                        ));
                        edge_reconnect_handles.push(render_edge_endpoint_handle(
                            SharedString::from(format!("wf-rw-rebase-{sel_idx}")),
                            arc.from_pt,
                            z,
                            ACCENT_AMBER,
                            "按住拖到其他后续/当前节点切换打回起点（拖到空白处松开断开）",
                            WireDragOp::RebaseRework {
                                old_from_idx: sel_idx,
                                fixed_target_idx: arc.target_idx,
                            },
                            arc.to_world_pt,
                            arc.from_world_pt,
                            cx,
                        ));
                    }
                }
                WorkflowSelection::OuterLoopEdge => {
                    if let Some(outer) = &outer_loop {
                        edge_reconnect_handles.push(render_edge_endpoint_handle(
                            SharedString::from("wf-outer-retarget"),
                            outer.to_pt,
                            z,
                            ACCENT_BLUE,
                            "按住拖到「编排者」或任意阶段切换下一轮 Loop 入口（拖到空白处松开关闭）",
                            WireDragOp::RetargetOuterLoop,
                            outer.from_world_pt,
                            outer.to_world_pt,
                            cx,
                        ));
                    }
                }
                WorkflowSelection::ForwardEdge(link_idx) => {
                    if let Some(edge) = forward_edges.iter().find(|e| e.insert_index == link_idx) {
                        edge_reconnect_handles.push(render_edge_endpoint_handle(
                            SharedString::from(format!("wf-fwd-retarget-{link_idx}")),
                            edge.p1,
                            z,
                            ACCENT_BLUE,
                            "按住拖到其他节点切换终点（拖到空白处松开删除连线）",
                            WireDragOp::RetargetForward { link_idx },
                            edge.src_world_pt,
                            edge.dst_world_pt,
                            cx,
                        ));
                        edge_reconnect_handles.push(render_edge_endpoint_handle(
                            SharedString::from(format!("wf-fwd-rebase-{link_idx}")),
                            edge.p0,
                            z,
                            ACCENT_BLUE,
                            "按住拖到其他节点切换起点（拖到空白处松开删除连线）",
                            WireDragOp::RebaseForward { link_idx },
                            edge.dst_world_pt,
                            edge.src_world_pt,
                            cx,
                        ));
                    }
                }
                _ => {}
            }
        }

        // 5. Live Wire Dragging Overlay + Floating Status Pill near cursor
        let live_wire_layer: Option<AnyElement> =
            active_wire.map(|(op, anchor_w, cur_w, hov_target)| {
                let p0_vp = world_to_vp(anchor_w.0, anchor_w.1, pan, z);
                let valid_hover =
                    hov_target.map(|t| is_valid_wire_target(op, t, active_fixed_node));
                let is_amber = wire_op_is_amber(op, hov_target, &form.stages, &form.forward_links);
                let is_outer = matches!(
                    op,
                    WireDragOp::RetargetOuterLoop
                        | WireDragOp::ConnectFrom {
                            from: CanvasNodeId::End,
                            ..
                        }
                );
                let is_rebase_fwd = matches!(op, WireDragOp::RebaseForward { .. });
                // Magnetically snap wire tip to the target node's receiving port when valid!
                let end_w = match (hov_target, valid_hover) {
                    (Some(t), Some(true)) => find_rect(&rects, t)
                        .map(|r| {
                            if is_outer {
                                if vertical {
                                    r.right_port()
                                } else {
                                    r.top_port()
                                }
                            } else if is_amber {
                                if vertical {
                                    r.left_port()
                                } else {
                                    r.bottom_port()
                                }
                            } else if is_rebase_fwd {
                                if vertical {
                                    r.bottom_port()
                                } else {
                                    r.right_port()
                                }
                            } else if vertical {
                                r.top_port()
                            } else {
                                r.left_port()
                            }
                        })
                        .unwrap_or(cur_w),
                    _ => cur_w,
                };
                let p1_vp = world_to_vp(end_w.0, end_w.1, pan, z);
                let cur_vp = world_to_vp(cur_w.0, cur_w.1, pan, z);

                let stage_name = |t: usize| -> String {
                    form.stages
                        .get(t)
                        .map(|s| s.title_input.read(cx).value().trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("阶段 {}", t + 1))
                };

                let status_label = match (op, hov_target, valid_hover) {
                    (WireDragOp::RetargetRework { .. }, Some(CanvasNodeId::Stage(t)), Some(true)) => {
                        format!("松开将打回目标切换为「{}」", stage_name(t))
                    }
                    (WireDragOp::RebaseRework { .. }, Some(CanvasNodeId::Stage(t)), Some(true)) => {
                        format!("松开将打回起点切换为「{}」", stage_name(t))
                    }
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::Stage(i),
                            loop_handle: false,
                        },
                        Some(CanvasNodeId::Stage(t)),
                        Some(true),
                    ) => {
                        if is_upstream_or_self(&form.stages, &form.forward_links, t, i) {
                            format!("松开建立打回回路 → 「{}」", stage_name(t))
                        } else {
                            format!("松开连向「{}」", stage_name(t))
                        }
                    }
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::Stage(_),
                            loop_handle: true,
                        },
                        Some(CanvasNodeId::Stage(t)),
                        Some(true),
                    ) => format!("松开建立打回回路 → 「{}」", stage_name(t)),
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::Orchestrator,
                            ..
                        },
                        Some(CanvasNodeId::Stage(t)),
                        Some(true),
                    ) => format!("松开从编排者连向「{}」", stage_name(t)),
                    (WireDragOp::RetargetForward { .. }, Some(CanvasNodeId::Stage(t)), Some(true)) => {
                        format!("松开切换连线终点 → 「{}」", stage_name(t))
                    }
                    (WireDragOp::RebaseForward { .. }, Some(CanvasNodeId::Orchestrator), Some(true)) => {
                        "松开切换连线起点 → 编排者".to_owned()
                    }
                    (WireDragOp::RebaseForward { .. }, Some(CanvasNodeId::Stage(t)), Some(true)) => {
                        format!("松开切换连线起点 → 「{}」", stage_name(t))
                    }
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::Stage(_),
                            ..
                        }
                        | WireDragOp::RetargetForward { .. },
                        Some(CanvasNodeId::End),
                        Some(true),
                    ) => "松开连向「本轮验收」".to_owned(),
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::End,
                            ..
                        }
                        | WireDragOp::RetargetOuterLoop,
                        Some(CanvasNodeId::Orchestrator),
                        Some(true),
                    ) => "松开设为下一轮 Loop 入口：编排者 / 第 1 阶段".to_owned(),
                    (
                        WireDragOp::ConnectFrom {
                            from: CanvasNodeId::End,
                            ..
                        }
                        | WireDragOp::RetargetOuterLoop,
                        Some(CanvasNodeId::Stage(t)),
                        Some(true),
                    ) => format!("松开设为下一轮 Loop 入口：「{}」", stage_name(t)),
                    (_, Some(_), Some(false)) => "不可连向此节点".to_owned(),
                    (_, None, _) if wire_op_disconnects_on_blank(op) => {
                        "拖到其他节点切换连接 · 在空白处松开删除此连线".to_owned()
                    }
                    _ => "拖到目标节点松开以连接（空白处松开或 Esc 取消）".to_owned(),
                };
                let pill_border = match valid_hover {
                    Some(false) => ACCENT_RED,
                    Some(true) if is_amber => ACCENT_AMBER,
                    Some(true) => ACCENT_BLUE,
                    None if wire_op_disconnects_on_blank(op) => ACCENT_RED_BORDER,
                    None => BORDER_STRONG,
                };
                let pill_text = match valid_hover {
                    Some(false) => ACCENT_RED_TEXT,
                    Some(true) => TEXT_PRIMARY,
                    None => TEXT_SECONDARY,
                };

                div()
                    .absolute()
                    .inset_0()
                    .child(render_live_wire_overlay(
                        op,
                        vertical,
                        p0_vp,
                        p1_vp,
                        is_amber,
                        valid_hover,
                        z,
                    ))
                    .child(
                        div()
                            .absolute()
                            .left(px(cur_vp.0 + 14.0))
                            .top(px(cur_vp.1 + 14.0))
                            .px_2p5()
                            .py_1()
                            .rounded_md()
                            .bg(c(BG_FLOAT))
                            .border_1()
                            .border_color(c(pill_border))
                            .shadow(popover_shadow())
                            .text_size(text_micro())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c(pill_text))
                            .child(status_label),
                    )
                    .into_any_element()
            });

        let viewport_bounds = Rc::clone(&form.viewport_bounds);
        let hint_text = if let Some((op, _, _, _)) = active_wire {
            if wire_op_disconnects_on_blank(op) {
                "改线模式：拖到新节点松开切换连接，拖到空白处松开断开，按 Esc 取消"
            } else {
                "连线模式：拖到目标节点松开完成连接，空白处松开或按 Esc 取消"
            }
        } else {
            match form.selection {
                WorkflowSelection::ForwardEdge(_) => {
                    "已选中连线 · 按 Delete / Backspace 删除 · 拖起/终点圆环改连其他节点 · 拖到空白删除"
                }
                WorkflowSelection::ReworkEdge(_) | WorkflowSelection::OuterLoopEdge => {
                    "已选中连线 · 拖动起/终点圆环可改连其他节点 · 按 Delete 断开 · 拖到空白松开断开"
                }
                WorkflowSelection::Stage(_) => {
                    "已选中阶段 · 拖端口拉线 · 拖卡片排布(按 Shift 自由微调) · Delete 删除"
                }
                WorkflowSelection::Orchestrator => {
                    "拖卡片排布 · 拖端口拉线 · 点连线拖端点改连其他节点 · Delete 删除 · 滚轮缩放"
                }
            }
        };

        div()
            .id("wf-canvas-stage-viewport")
            .track_focus(&form.canvas_focus)
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c(BG_CANVAS))
            .overflow_hidden()
            .when(active_wire.is_some(), |el| el.cursor_crosshair())
            .when(active_wire.is_none() && is_panning, |el| {
                el.cursor_grabbing()
            })
            .when(active_wire.is_none() && !is_panning, |el| {
                el.cursor_grab()
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let m = ev.keystroke.modifiers;
                let key = ev.keystroke.key.as_str();
                if m.control || m.platform {
                    match key {
                        "=" | "+" => {
                            cx.stop_propagation();
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                f.zoom = (f.zoom + 0.12).clamp(MIN_ZOOM, MAX_ZOOM);
                                cx.notify();
                            }
                        }
                        "-" => {
                            cx.stop_propagation();
                            if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                f.zoom = (f.zoom - 0.12).clamp(MIN_ZOOM, MAX_ZOOM);
                                cx.notify();
                            }
                        }
                        "0" => {
                            cx.stop_propagation();
                            this.fit_workflow_canvas_view(cx);
                        }
                        _ => {}
                    }
                    return;
                }
                if m.alt {
                    return;
                }
                match key {
                    "delete" | "backspace" => {
                        cx.stop_propagation();
                        this.delete_selected_canvas_item(cx);
                    }
                    "escape" => {
                        if let Some(f) = this.extensions.workflow_studio.as_mut() {
                            cx.stop_propagation();
                            if f.interaction.is_some() {
                                f.interaction = None;
                            } else {
                                f.selection = WorkflowSelection::Orchestrator;
                            }
                            cx.notify();
                        }
                    }
                    _ => {}
                }
            }))
            // Mouse wheel = smooth cursor-anchored zoom; trackpad horizontal swipe = pan X
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                let delta = ev.delta.pixel_delta(px(36.0));
                let dx = f32::from(delta.x);
                let dy = f32::from(delta.y);
                if dx.abs() < 0.01 && dy.abs() < 0.01 {
                    return;
                }
                cx.stop_propagation();
                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                    if dy.abs() >= dx.abs() && dy.abs() > 0.01 {
                        let old_z = f.zoom;
                        let notches = (dy / 108.0).clamp(-1.5, 1.5);
                        let factor = 1.12_f32.powf(notches);
                        let new_z = (old_z * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                        if (new_z - old_z).abs() > 0.001 {
                            let (vx, vy, _, _) = f.viewport_bounds.get();
                            let mx = f32::from(ev.position.x) - vx;
                            let my = f32::from(ev.position.y) - vy;
                            let ratio = new_z / old_z;
                            f.pan_offset.0 =
                                (mx - (mx - f.pan_offset.0) * ratio).clamp(-3600.0, 2000.0);
                            f.pan_offset.1 =
                                (my - (my - f.pan_offset.1) * ratio).clamp(-2600.0, 1600.0);
                            f.zoom = new_z;
                            cx.notify();
                        }
                    } else if dx.abs() > 0.01 {
                        f.pan_offset.0 = (f.pan_offset.0 + dx).clamp(-3600.0, 2000.0);
                        cx.notify();
                    }
                }
            }))
            // Left or middle mouse down on empty canvas focuses canvas & starts 2D pan
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        window.focus(&f.canvas_focus, cx);
                        f.interaction = Some(CanvasInteraction::Panning {
                            start_mouse: (f32::from(ev.position.x), f32::from(ev.position.y)),
                            start_pan: f.pan_offset,
                            moved: false,
                        });
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    if let Some(f) = this.extensions.workflow_studio.as_mut() {
                        window.focus(&f.canvas_focus, cx);
                        f.interaction = Some(CanvasInteraction::Panning {
                            start_mouse: (f32::from(ev.position.x), f32::from(ev.position.y)),
                            start_pan: f.pan_offset,
                            moved: false,
                        });
                        cx.notify();
                    }
                }),
            )
            // Unified pointer move handler for Pan / Free Node Drag / Live Wire Connect
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let Some(f) = this.extensions.workflow_studio.as_mut() else {
                    return;
                };
                if f.interaction.is_none() {
                    return;
                }
                if !ev.dragging() {
                    this.finish_canvas_interaction(cx);
                    return;
                }
                let mx = f32::from(ev.position.x);
                let my = f32::from(ev.position.y);
                let (vx, vy, _, _) = f.viewport_bounds.get();
                let z = f.zoom.clamp(MIN_ZOOM, MAX_ZOOM);

                let current = f.interaction.clone();
                match current {
                    Some(CanvasInteraction::Panning {
                        start_mouse,
                        start_pan,
                        moved,
                    }) => {
                        let dx = mx - start_mouse.0;
                        let dy = my - start_mouse.1;
                        let now_moved = moved || dx.hypot(dy) > DRAG_THRESHOLD_PX;
                        if now_moved {
                            f.pan_offset = (
                                (start_pan.0 + dx).clamp(-3600.0, 2000.0),
                                (start_pan.1 + dy).clamp(-2600.0, 1600.0),
                            );
                            f.interaction = Some(CanvasInteraction::Panning {
                                start_mouse,
                                start_pan,
                                moved: true,
                            });
                            cx.notify();
                        }
                    }
                    Some(CanvasInteraction::DraggingNode {
                        node,
                        start_mouse,
                        start_world_pos,
                        moved,
                    }) => {
                        let dx = mx - start_mouse.0;
                        let dy = my - start_mouse.1;
                        let now_moved = moved || dx.hypot(dy) > DRAG_THRESHOLD_PX;
                        if now_moved {
                            if let Some(key) = node_key(f, node) {
                                let raw_x = start_world_pos.0 + dx / z;
                                let raw_y = start_world_pos.1 + dy / z;
                                // Soft 16px grid snap like Railway / Figma (hold Shift for free placement)
                                let (nx, ny) = if ev.modifiers.shift {
                                    (raw_x, raw_y)
                                } else {
                                    ((raw_x / 16.0).round() * 16.0, (raw_y / 16.0).round() * 16.0)
                                };
                                f.node_positions.insert(key, (nx, ny));
                            }
                            f.interaction = Some(CanvasInteraction::DraggingNode {
                                node,
                                start_mouse,
                                start_world_pos,
                                moved: true,
                            });
                            cx.notify();
                        }
                    }
                    Some(CanvasInteraction::ConnectingWire {
                        op,
                        anchor_world_pt,
                        ..
                    }) => {
                        let (wx, wy) = screen_to_world(mx, my, (vx, vy), f.pan_offset, z);
                        let live_rects = collect_node_rects(f);
                        let drag_dist =
                            (wx - anchor_world_pt.0).hypot(wy - anchor_world_pt.1);
                        let raw_hovered = hit_test_node(&live_rects, wx, wy);
                        // Guard against accidental self-loop from tiny pointer jitter on the origin port
                        let hovered = match (op, raw_hovered) {
                            (
                                WireDragOp::ConnectFrom {
                                    from: CanvasNodeId::Stage(from_idx),
                                    ..
                                },
                                Some(CanvasNodeId::Stage(t)),
                            ) if t == from_idx && drag_dist < 24.0 => None,
                            (_, other) => other,
                        };
                        f.interaction = Some(CanvasInteraction::ConnectingWire {
                            op,
                            anchor_world_pt,
                            cursor_world_pt: (wx, wy),
                            hovered_target: hovered,
                        });
                        cx.notify();
                    }
                    None => {}
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _, cx| {
                    this.finish_canvas_interaction(cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, _ev: &MouseUpEvent, _, cx| {
                    this.finish_canvas_interaction(cx);
                }),
            )
            // Layer 1: Quiet dot-grid canvas + real bounds observer
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(render_dot_grid_background(pan, z, viewport_bounds)),
            )
            // Layer 2: Unified cubic-bezier vector connectors (behind cards)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(render_edges_vector_layer(
                        forward_edges,
                        rework_curves,
                        outer_loop,
                        z,
                    )),
            )
            // Layer 3: Edge interactive pills (`+` insert buttons & Loop pills with `×` disconnect)
            .children(edge_overlay_elements)
            // Layer 4: Draggable Railway Node Cards + Edge Connection Ports
            .children(node_elements)
            // Layer 4.5: Selected-Edge Reconnect Endpoint Handles (always grabbable above cards!)
            .children(edge_reconnect_handles)
            // Layer 5: Topmost live wire-dragging preview & cursor guidance pill
            .when_some(live_wire_layer, |el, layer| el.child(layer))
            // Layer 6: Bottom-left floating guidance pill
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
                    .border_color(c(if active_wire.is_some() {
                        ACCENT_BLUE
                    } else {
                        BORDER_SUBTLE
                    }))
                    .shadow(card_shadow())
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(text_micro())
                    .text_color(c(if active_wire.is_some() {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    }))
                    .child(hint_text),
            )
            // Layer 7: Bottom-right Railway Zoom & Fit dock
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
                            .tooltip(tip("点击复位 100% 缩放"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.zoom = 1.0;
                                    f.pan_offset = (40.0, 40.0);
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
                    )
                    .child(div().w(px(1.0)).h(px(14.0)).bg(c(BORDER_SUBTLE)))
                    .child(
                        div()
                            .id("wf-zoom-fit-btn")
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(RADIUS_MD))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tooltip(tip("适应画布（将全部节点居中缩放至可视区域）"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fit_workflow_canvas_view(cx);
                            }))
                            .child(icon(IconName::Maximize2, 12.0).text_color(c(TEXT_SECONDARY))),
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
                                    .child("也可直接从「本轮验收」顶部端口拖线连接"),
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
                            Some("也可在画布中直接把「本轮验收」顶部端口拖向目标节点"),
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
                        std::iter::once((None, "无显式回退连线（按默认规则）".to_owned()))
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
                        .unwrap_or_else(|| "无显式回退连线（按默认规则）".to_owned());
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
                                            .tooltip(tip("前移执行顺序"))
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
                                            .tooltip(tip("后移执行顺序"))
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
                        Some("也可在画布中直接从卡片底部/右侧端口拖线到目标节点"),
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
            WorkflowSelection::ForwardEdge(link_idx) => {
                let Some((src_key, dst_key)) = form.forward_links.get(link_idx) else {
                    return div().into_any_element();
                };
                let label_for = |key: &str| -> String {
                    if key == CANVAS_KEY_ORCHESTRATOR {
                        "编排者".to_owned()
                    } else if key == CANVAS_KEY_END {
                        if form.loop_enabled {
                            "本轮验收".to_owned()
                        } else {
                            "交付完成".to_owned()
                        }
                    } else {
                        form.stages
                            .iter()
                            .enumerate()
                            .find(|(_, s)| s.id == key)
                            .map(|(i, s)| {
                                let t = s.title_input.read(cx).value().trim().to_owned();
                                if t.is_empty() {
                                    format!("阶段 {}", i + 1)
                                } else {
                                    t
                                }
                            })
                            .unwrap_or_else(|| key.to_owned())
                    }
                };
                let src_label = label_for(src_key);
                let dst_label = label_for(dst_key);

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::ArrowRight, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("阶段主链路连接"),
                            ),
                    )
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
                                    .text_color(c(TEXT_MUTED))
                                    .child("当前执行流向"),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("{src_label} ──▶ {dst_label}")),
                            )
                            .child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child("拖起/终点圆环可改连其他节点，拖到空白处或按 Delete 删除"),
                            ),
                    )
                    .child(
                        compact_button("wf-fwd-insert-here")
                            .w_full()
                            .icon(IconName::Plus)
                            .label("在此连线中间插入新阶段")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.insert_workflow_stage_on_link(Some(link_idx), window, cx);
                            })),
                    )
                    .child(
                        div()
                            .pt_3()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                compact_danger_button("wf-fwd-delete-edge")
                                    .w_full()
                                    .icon(IconName::Trash)
                                    .label("删除此连线 (Delete)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.delete_selected_canvas_item(cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            WorkflowSelection::ReworkEdge(idx) => {
                let Some(st) = form.stages.get(idx) else {
                    return div().into_any_element();
                };
                let src_title = {
                    let v = st.title_input.read(cx).value().trim().to_owned();
                    if v.is_empty() {
                        format!("阶段 {}", idx + 1)
                    } else {
                        v
                    }
                };
                let dst_title = explicit_rework_target(form, idx)
                    .and_then(|t| form.stages.get(t))
                    .map(|s| {
                        let v = s.title_input.read(cx).value().trim().to_owned();
                        if v.is_empty() { s.id.clone() } else { v }
                    })
                    .unwrap_or_else(|| "未设置".to_owned());

                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::Undo2, 14.0).text_color(c(ACCENT_AMBER)))
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("打回回路连线属性"),
                            ),
                    )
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
                                    .text_color(c(TEXT_MUTED))
                                    .child("当前流向"),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("{src_title} ──↺──▶ {dst_title}")),
                            )
                            .child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(format!("最大返工次数：{} 次", st.max_reworks)),
                            ),
                    )
                    .child(
                        compact_button("wf-edge-edit-source")
                            .w_full()
                            .label("查看起点阶段属性")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.selection = WorkflowSelection::Stage(idx);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div()
                            .pt_3()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                compact_danger_button("wf-edge-delete-rework")
                                    .w_full()
                                    .icon(IconName::Trash)
                                    .label("断开此连线 (Delete)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.delete_selected_canvas_item(cx);
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            WorkflowSelection::OuterLoopEdge => {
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
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(IconName::RefreshCw, 14.0).text_color(c(ACCENT_BLUE)))
                            .child(
                                div()
                                    .text_size(text_ui())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child("多轮闭环 Loop 连线"),
                            ),
                    )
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
                                    .text_color(c(TEXT_MUTED))
                                    .child("下一轮入口"),
                            )
                            .child(
                                div()
                                    .text_size(text_caption())
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(TEXT_PRIMARY))
                                    .child(format!("本轮验收 ──↺──▶ {entry_label}")),
                            ),
                    )
                    .child(
                        compact_button("wf-edge-edit-orch")
                            .w_full()
                            .label("前往流程闭环配置")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(f) = this.extensions.workflow_studio.as_mut() {
                                    f.selection = WorkflowSelection::Orchestrator;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        div()
                            .pt_3()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .child(
                                compact_danger_button("wf-edge-delete-outer")
                                    .w_full()
                                    .icon(IconName::Trash)
                                    .label("断开闭环连线 (Delete)")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.delete_selected_canvas_item(cx);
                                    })),
                            ),
                    )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_target_validation_enforces_reconnect_and_loop_rules() {
        let rw_loop = WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(2),
            loop_handle: true,
        };
        assert!(!is_valid_wire_target(rw_loop, CanvasNodeId::Orchestrator, None));
        assert!(is_valid_wire_target(rw_loop, CanvasNodeId::Stage(0), None));
        assert!(is_valid_wire_target(rw_loop, CanvasNodeId::Stage(2), None));
        assert!(!is_valid_wire_target(rw_loop, CanvasNodeId::End, None));

        // Main output port supports connecting to any Stage or End
        let main_out = WireDragOp::ConnectFrom {
            from: CanvasNodeId::Stage(1),
            loop_handle: false,
        };
        assert!(is_valid_wire_target(main_out, CanvasNodeId::Stage(0), None));
        assert!(is_valid_wire_target(main_out, CanvasNodeId::Stage(3), None));
        assert!(is_valid_wire_target(main_out, CanvasNodeId::End, None));

        // Forward retarget & rebase reject self-connection and allow disconnecting on blank drop
        let fwd_retarget = WireDragOp::RetargetForward { link_idx: 1 };
        assert!(!is_valid_wire_target(
            fwd_retarget,
            CanvasNodeId::Stage(0),
            Some(CanvasNodeId::Stage(0))
        ));
        assert!(is_valid_wire_target(
            fwd_retarget,
            CanvasNodeId::Stage(2),
            Some(CanvasNodeId::Stage(0))
        ));
        assert!(wire_op_disconnects_on_blank(fwd_retarget));
        assert!(wire_op_disconnects_on_blank(WireDragOp::RebaseForward {
            link_idx: 0
        }));

        // Outer loop retargeting accepts Orchestrator or any Stage, and disconnects on blank drop
        assert!(is_valid_wire_target(
            WireDragOp::RetargetOuterLoop,
            CanvasNodeId::Orchestrator,
            None
        ));
        assert!(is_valid_wire_target(
            WireDragOp::RetargetOuterLoop,
            CanvasNodeId::Stage(1),
            None
        ));
        assert!(!is_valid_wire_target(
            WireDragOp::RetargetOuterLoop,
            CanvasNodeId::End,
            None
        ));
        assert!(wire_op_disconnects_on_blank(WireDragOp::RetargetOuterLoop));
        assert!(wire_op_disconnects_on_blank(WireDragOp::RetargetRework {
            from_idx: 2
        }));

        // Explicit forward link mutation & replacement keeps clean single-out / single-in chain
        let mut links = vec![
            (CANVAS_KEY_ORCHESTRATOR.to_owned(), "a".to_owned()),
            ("a".to_owned(), "b".to_owned()),
            ("b".to_owned(), CANVAS_KEY_END.to_owned()),
        ];
        links.remove(0); // Delete Orchestrator -> a
        assert_eq!(links.len(), 2);
        set_forward_link(&mut links, CANVAS_KEY_ORCHESTRATOR.to_owned(), "b".to_owned());
        assert!(links.contains(&(CANVAS_KEY_ORCHESTRATOR.to_owned(), "b".to_owned())));
        assert!(!links.contains(&("a".to_owned(), "b".to_owned())));

        // Forward cubic bezier hit test catches midpoint and rejects far points
        assert!(hit_test_cubic_bezier(
            150.0,
            100.0,
            (100.0, 100.0),
            (130.0, 100.0),
            (170.0, 100.0),
            (200.0, 100.0),
            8.0
        ));
        assert!(!hit_test_cubic_bezier(
            150.0,
            140.0,
            (100.0, 100.0),
            (130.0, 100.0),
            (170.0, 100.0),
            (200.0, 100.0),
            8.0
        ));
    }

    #[test]
    fn hit_test_snaps_within_magnetic_padding_and_prefers_exact_hit() {
        let rects = vec![
            NodeRect {
                id: CanvasNodeId::Orchestrator,
                x: 0.0,
                y: 100.0,
                w: NODE_W,
                h: NODE_H,
            },
            NodeRect {
                id: CanvasNodeId::Stage(0),
                x: 304.0,
                y: 100.0,
                w: NODE_W,
                h: NODE_H,
            },
        ];
        assert_eq!(
            hit_test_node(&rects, 100.0, 150.0),
            Some(CanvasNodeId::Orchestrator)
        );
        // Just outside left edge of Stage(0) within SNAP_PAD_WORLD (20px)
        assert_eq!(
            hit_test_node(&rects, 290.0, 150.0),
            Some(CanvasNodeId::Stage(0))
        );
        // Far away in empty space
        assert_eq!(hit_test_node(&rects, 900.0, 900.0), None);
    }

    #[test]
    fn screen_to_world_and_fit_camera_roundtrip_cleanly() {
        let (wx, wy) = screen_to_world(440.0, 310.0, (100.0, 50.0), (40.0, 60.0), 1.25);
        assert!((wx - 240.0).abs() < 0.01);
        assert!((wy - 160.0).abs() < 0.01);

        let rects = vec![
            NodeRect {
                id: CanvasNodeId::Orchestrator,
                x: 24.0,
                y: 112.0,
                w: NODE_W,
                h: NODE_H,
            },
            NodeRect {
                id: CanvasNodeId::Stage(0),
                x: 328.0,
                y: 112.0,
                w: NODE_W,
                h: NODE_H,
            },
            NodeRect {
                id: CanvasNodeId::End,
                x: 632.0,
                y: 127.0,
                w: END_W,
                h: END_H,
            },
        ];
        let (zoom, (pan_x, pan_y)) = compute_fit_camera(&rects, false, true, 1, (900.0, 600.0));
        assert!((MIN_ZOOM..=1.05).contains(&zoom));
        assert!(pan_x.is_finite() && pan_y.is_finite());
        assert!(!is_vertical_canvas(&rects, WorkflowLayoutDir::Horizontal));
    }

    #[test]
    fn orthogonal_loop_curve_hit_test_matches_horizontal_and_vertical_corridors() {
        let from = (600.0, 220.0);
        let to = (240.0, 220.0);
        let h_axis = LoopAxis::HorizontalSpan { y_corridor: 270.0 };
        assert!(hit_test_loop_axis(604.0, 245.0, from, to, h_axis, 10.0));
        assert!(hit_test_loop_axis(420.0, 266.0, from, to, h_axis, 10.0));
        assert!(hit_test_loop_axis(236.0, 240.0, from, to, h_axis, 10.0));
        assert!(!hit_test_loop_axis(420.0, 220.0, from, to, h_axis, 10.0));

        // Vertical layout side corridor (right outer loop or left rework corridor)
        let v_from = (420.0, 640.0);
        let v_to = (420.0, 120.0);
        let v_axis = LoopAxis::VerticalSpan { x_corridor: 510.0 };
        assert!(hit_test_loop_axis(465.0, 644.0, v_from, v_to, v_axis, 10.0));
        assert!(hit_test_loop_axis(506.0, 380.0, v_from, v_to, v_axis, 10.0));
        assert!(hit_test_loop_axis(465.0, 118.0, v_from, v_to, v_axis, 10.0));
        assert!(!hit_test_loop_axis(420.0, 380.0, v_from, v_to, v_axis, 10.0));

        let v_rects = vec![
            NodeRect {
                id: CanvasNodeId::Orchestrator,
                x: 180.0,
                y: 76.0,
                w: NODE_W,
                h: NODE_H,
            },
            NodeRect {
                id: CanvasNodeId::Stage(0),
                x: 180.0,
                y: 242.0,
                w: NODE_W,
                h: NODE_H,
            },
            NodeRect {
                id: CanvasNodeId::End,
                x: 197.0,
                y: 408.0,
                w: END_W,
                h: END_H,
            },
        ];
        assert!(is_vertical_canvas(&v_rects, WorkflowLayoutDir::Vertical));
        let (vz, _) = compute_fit_camera(&v_rects, true, true, 2, (900.0, 600.0));
        assert!((MIN_ZOOM..=1.05).contains(&vz));
    }
}
