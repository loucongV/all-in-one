//! Native pure-Rust Mermaid diagram renderer and GPUI card component.
//!
//! Uses `mermaid-rs-renderer` for parsing/layout/SVG generation and GPUI's built-in
//! `SvgRenderer` (which loads system fonts including CJK fallbacks) for HiDPI rasterization.

use std::collections::{HashMap, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use aio_workbench::UiThemeMode;
use gpui::{
    AnyElement, ClipboardItem, Context, CursorStyle, DispatchPhase, FontWeight, InteractiveElement,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit,
    ParentElement, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledImage as _, SvgRenderer, div, prelude::FluentBuilder as _, px,
};
use mermaid_rs_renderer::{
    DiagramKind, LayoutConfig, Theme as MermaidTheme, compute_layout, measure_svg_dimensions,
    parse_mermaid, render_svg,
};

use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_BORDER, ACCENT_GREEN, BG_CARD, BG_HOVER,
    BG_INPUT, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName, RADIUS_MD, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, active_theme_mode, c, icon, text_caption, text_micro, tip,
};

const MAX_RENDER_CACHE_ENTRIES: usize = 64;
const MAX_RENDER_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_VIEW_STATE_ENTRIES: usize = 128;
const MAX_TEXTURE_EDGE_PX: f32 = 4096.0;
/// `gpui::SvgRenderer::render_single_frame` internally multiplies the passed scale by 2.0
/// (`SMOOTH_SVG_SCALE_FACTOR`). Accounting for it avoids 4x (16x area) double-rasterization.
const GPUI_SVG_INTERNAL_SCALE: f32 = 2.0;
const FIT_MAX_HEIGHT_PX: f32 = 640.0;
const ZOOMED_MAX_VIEWPORT_H_PX: f32 = 640.0;
const MIN_VIEWPORT_H_PX: f32 = 120.0;
const DEFAULT_VIEWPORT_W_PX: f32 = 760.0;
const CANVAS_PAD_X_PX: f32 = 16.0;
const CANVAS_PAD_Y_PX: f32 = 14.0;
const DRAG_THRESHOLD_PX: f32 = 4.0;
const MIN_ZOOM_SCALE: f32 = 0.5;
const MAX_ZOOM_SCALE: f32 = 3.0;
const ZOOM_STEPS: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0];

const AIO_MERMAID_FONT_FAMILY: &str = "Inter, \"Segoe UI\", \"Microsoft YaHei\", \"PingFang SC\", \"Noto Sans CJK SC\", \"WenQuanYi Micro Hei\", \"DejaVu Sans\", sans-serif";

#[derive(Debug, Clone)]
pub struct CompiledMermaidSvg {
    pub svg: String,
    pub width: f32,
    pub height: f32,
    pub kind_label: &'static str,
}

#[derive(Clone)]
struct RenderedMermaid {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
    kind_label: &'static str,
}

#[derive(Clone)]
enum MermaidRenderOutcome {
    Ready(RenderedMermaid),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RenderCacheKey {
    code_hash: u64,
    code_len: usize,
    is_light: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct MermaidDragState {
    start_mouse_x: f32,
    start_mouse_y: f32,
    start_scroll_x: f32,
    start_scroll_y: f32,
    click_local_x: f32,
    click_local_y: f32,
    started_in_fit: bool,
    moved: bool,
    click_count: usize,
}

#[derive(Debug, Clone, Copy, Default)]
struct MermaidViewState {
    show_source: bool,
    /// `None` = Fit container width (never upscaling small diagrams past 100%).
    /// `Some(scale)` = Explicit interactive zoom scale relative to natural SVG dimensions.
    zoom: Option<f32>,
    /// Current 2D pan/scroll offset inside the zoomed viewport (`>= 0.0`).
    scroll_x: f32,
    scroll_y: f32,
    /// Last measured canvas bounds in window coordinates (updated by `gpui::canvas` prepaint).
    viewport_origin_x: f32,
    viewport_origin_y: f32,
    viewport_width: f32,
    /// Active left-button press/drag session on the canvas.
    drag: Option<MermaidDragState>,
    copied_until: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct MermaidCanvasLayout {
    viewport_w: f32,
    viewport_h: f32,
    fit_scale: f32,
    display_w: f32,
    display_h: f32,
    content_w: f32,
    content_h: f32,
    max_scroll_x: f32,
    max_scroll_y: f32,
    scroll_x: f32,
    scroll_y: f32,
    img_left: f32,
    img_top: f32,
}

impl MermaidCanvasLayout {
    fn can_pan(&self) -> bool {
        self.max_scroll_x > 0.5 || self.max_scroll_y > 0.5
    }
}

#[derive(Default)]
struct BoundedMermaidCache {
    entries: HashMap<RenderCacheKey, (MermaidRenderOutcome, usize)>,
    order: VecDeque<RenderCacheKey>,
    total_bytes: usize,
}

fn outcome_estimated_bytes(outcome: &MermaidRenderOutcome) -> usize {
    match outcome {
        MermaidRenderOutcome::Ready(r) => {
            let size = r.image.size(0);
            (u32::from(size.width) as usize)
                .saturating_mul(u32::from(size.height) as usize)
                .saturating_mul(4)
        }
        MermaidRenderOutcome::Failed(_) => 256,
    }
}

impl BoundedMermaidCache {
    fn get(&mut self, key: &RenderCacheKey) -> Option<MermaidRenderOutcome> {
        let outcome = self.entries.get(key).map(|(o, _)| o.clone())?;
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(*key);
        }
        Some(outcome)
    }

    fn insert(
        &mut self,
        key: RenderCacheKey,
        outcome: MermaidRenderOutcome,
    ) -> Vec<Arc<RenderImage>> {
        let bytes = outcome_estimated_bytes(&outcome);
        let mut evicted = Vec::new();
        if let Some((prev, prev_bytes)) = self.entries.insert(key, (outcome, bytes)) {
            self.total_bytes = self.total_bytes.saturating_sub(prev_bytes).saturating_add(bytes);
            if let MermaidRenderOutcome::Ready(r) = prev {
                evicted.push(r.image);
            }
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
        } else {
            self.total_bytes = self.total_bytes.saturating_add(bytes);
            self.order.push_back(key);
        }
        while self.entries.len() > MAX_RENDER_CACHE_ENTRIES
            || (self.total_bytes > MAX_RENDER_CACHE_BYTES && self.entries.len() > 1)
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((entry, old_bytes)) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
                if let MermaidRenderOutcome::Ready(r) = entry {
                    evicted.push(r.image);
                }
            }
        }
        evicted
    }
}

#[derive(Default)]
struct BoundedViewStates {
    entries: HashMap<u64, MermaidViewState>,
    order: VecDeque<u64>,
}

impl BoundedViewStates {
    fn get(&self, key: u64) -> MermaidViewState {
        self.entries.get(&key).copied().unwrap_or_default()
    }

    fn update(&mut self, key: u64, f: impl FnOnce(&mut MermaidViewState)) {
        if let Some(pos) = self.order.iter().position(|&k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key);
        let entry = self.entries.entry(key).or_default();
        f(entry);
        while self.entries.len() > MAX_VIEW_STATE_ENTRIES {
            let active_drag = ACTIVE_DRAG_KEY.load(Ordering::Relaxed);
            let Some(evict_pos) = self
                .order
                .iter()
                .position(|&k| k != key && k != active_drag)
            else {
                break;
            };
            if let Some(evict_key) = self.order.remove(evict_pos) {
                self.entries.remove(&evict_key);
            }
        }
    }
}

static RENDER_CACHE: LazyLock<Mutex<BoundedMermaidCache>> =
    LazyLock::new(|| Mutex::new(BoundedMermaidCache::default()));

static VIEW_STATES: LazyLock<Mutex<BoundedViewStates>> =
    LazyLock::new(|| Mutex::new(BoundedViewStates::default()));

/// Fast-path guard for window-level drag listeners (`0` = no active Mermaid drag).
static ACTIVE_DRAG_KEY: AtomicU64 = AtomicU64::new(0);

fn normalize_state_key(raw: u64) -> u64 {
    if raw == 0 { 1 } else { raw }
}

fn clear_active_drag_key(state_key: u64) {
    ACTIVE_DRAG_KEY
        .compare_exchange(state_key, 0, Ordering::Relaxed, Ordering::Relaxed)
        .ok();
}

fn hash_value<T: std::hash::Hash>(val: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    val.hash(&mut hasher);
    hasher.finish()
}

fn diagram_kind_label(kind: DiagramKind) -> &'static str {
    match kind {
        DiagramKind::Flowchart => "流程图",
        DiagramKind::Class => "类图",
        DiagramKind::State => "状态图",
        DiagramKind::Sequence => "时序图",
        DiagramKind::Er => "ER 图",
        DiagramKind::Pie => "饼图",
        DiagramKind::Mindmap => "思维导图",
        DiagramKind::Journey => "用户旅程图",
        DiagramKind::Timeline => "时间线",
        DiagramKind::Gantt => "甘特图",
        DiagramKind::Requirement => "需求图",
        DiagramKind::GitGraph => "Git 分支图",
        DiagramKind::C4 => "C4 架构图",
        DiagramKind::Sankey => "桑基图",
        DiagramKind::Quadrant => "象限图",
        DiagramKind::ZenUML => "ZenUML",
        DiagramKind::Block => "块图",
        DiagramKind::Packet => "数据包图",
        DiagramKind::Kanban => "看板图",
        DiagramKind::Architecture => "架构图",
        DiagramKind::Radar => "雷达图",
        DiagramKind::Treemap => "矩形树图",
        DiagramKind::XYChart => "XY 图表",
    }
}

/// Builds a Mermaid theme aligned with AIO's Islands Dark or Daylight Light palette.
pub fn aio_mermaid_theme(mode: UiThemeMode) -> MermaidTheme {
    match mode {
        UiThemeMode::Dark => {
            let mut theme = MermaidTheme::dark();
            theme.font_family = AIO_MERMAID_FONT_FAMILY.to_owned();
            theme.font_size = 13.5;
            theme.background = "#16181D".to_owned();
            theme.primary_color = "#232731".to_owned();
            theme.primary_text_color = "#E8ECF4".to_owned();
            theme.primary_border_color = "#4A5670".to_owned();
            theme.secondary_color = "#2A303D".to_owned();
            theme.tertiary_color = "#1C2029".to_owned();
            theme.line_color = "#7D8BA8".to_owned();
            theme.edge_label_background = "#1D2028".to_owned();
            theme.cluster_background = "#1B1E26".to_owned();
            theme.cluster_border = "#384154".to_owned();
            theme.text_color = "#E2E7F0".to_owned();
            theme.sequence_actor_fill = "#232731".to_owned();
            theme.sequence_actor_border = "#4A5670".to_owned();
            theme.sequence_actor_line = "#64748B".to_owned();
            theme.sequence_note_fill = "#2B2838".to_owned();
            theme.sequence_note_border = "#5B537A".to_owned();
            theme.sequence_activation_fill = "#2C3548".to_owned();
            theme.sequence_activation_border = "#528BFF".to_owned();
            theme.pie_title_text_color = "#E8ECF4".to_owned();
            theme.pie_section_text_color = "#F8FAFC".to_owned();
            theme.pie_legend_text_color = "#D5DCE8".to_owned();
            theme.pie_stroke_color = "#16181D".to_owned();
            theme.pie_outer_stroke_color = "#384154".to_owned();
            theme
        }
        UiThemeMode::Light => {
            let mut theme = MermaidTheme::modern();
            theme.font_family = AIO_MERMAID_FONT_FAMILY.to_owned();
            theme.font_size = 13.5;
            theme.background = "#F8FAFC".to_owned();
            theme.primary_color = "#FFFFFF".to_owned();
            theme.primary_text_color = "#1E2433".to_owned();
            theme.primary_border_color = "#94A3B8".to_owned();
            theme.secondary_color = "#EEF2F7".to_owned();
            theme.tertiary_color = "#F1F5F9".to_owned();
            theme.line_color = "#64748B".to_owned();
            theme.edge_label_background = "#F8FAFC".to_owned();
            theme.cluster_background = "#F1F5F9".to_owned();
            theme.cluster_border = "#CBD5E1".to_owned();
            theme.text_color = "#1E2433".to_owned();
            theme
        }
    }
}

fn mermaid_raster_scale(max_edge: f32) -> f32 {
    let max_logical_edge = MAX_TEXTURE_EDGE_PX / GPUI_SVG_INTERNAL_SCALE;
    (max_logical_edge / max_edge.max(1.0)).clamp(0.25, 1.0)
}

/// Compiles Mermaid source into themed SVG and natural logical dimensions.
pub fn compile_mermaid_svg(code: &str, mode: UiThemeMode) -> Result<CompiledMermaidSvg, String> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Err("Mermaid 代码块为空".to_owned());
    }
    let compiled = catch_unwind(AssertUnwindSafe(|| -> Result<CompiledMermaidSvg, String> {
        let parsed = parse_mermaid(trimmed).map_err(|err| err.to_string())?;
        let kind_label = diagram_kind_label(parsed.graph.kind);
        let theme = aio_mermaid_theme(mode);
        let config = LayoutConfig::default();
        let layout = compute_layout(&parsed.graph, &theme, &config);
        let dims = measure_svg_dimensions(&layout, &config, None);
        let svg = render_svg(&layout, &theme, &config);

        let width = if dims.width.is_finite() && dims.width > 1.0 {
            dims.width
        } else {
            480.0
        };
        let height = if dims.height.is_finite() && dims.height > 1.0 {
            dims.height
        } else {
            240.0
        };

        Ok(CompiledMermaidSvg {
            svg,
            width,
            height,
            kind_label,
        })
    }));
    match compiled {
        Ok(res) => res,
        Err(_) => Err("Mermaid 渲染器内部异常，已回退源码视图".to_owned()),
    }
}

fn get_or_render(
    code: &str,
    mode: UiThemeMode,
    svg_renderer: &SvgRenderer,
) -> (MermaidRenderOutcome, Vec<Arc<RenderImage>>) {
    let key = RenderCacheKey {
        code_hash: hash_value(&code),
        code_len: code.len(),
        is_light: mode == UiThemeMode::Light,
    };

    if let Ok(mut cache) = RENDER_CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        return (hit, Vec::new());
    }

    let outcome = match compile_mermaid_svg(code, mode) {
        Ok(compiled) => {
            let max_edge = compiled.width.max(compiled.height).max(1.0);
            let raster_scale = mermaid_raster_scale(max_edge);
            match svg_renderer.render_single_frame(compiled.svg.as_bytes(), raster_scale) {
                Ok(image) => MermaidRenderOutcome::Ready(RenderedMermaid {
                    image,
                    width: compiled.width,
                    height: compiled.height,
                    kind_label: compiled.kind_label,
                }),
                Err(err) => MermaidRenderOutcome::Failed(format!("SVG 光栅化失败: {err}")),
            }
        }
        Err(err) => MermaidRenderOutcome::Failed(err),
    };

    let evicted = if let Ok(mut cache) = RENDER_CACHE.lock() {
        cache.insert(key, outcome.clone())
    } else {
        Vec::new()
    };

    (outcome, evicted)
}

fn read_view_state(state_key: u64) -> MermaidViewState {
    VIEW_STATES
        .lock()
        .map(|states| states.get(state_key))
        .unwrap_or_default()
}

fn update_view_state(state_key: u64, f: impl FnOnce(&mut MermaidViewState)) {
    if let Ok(mut states) = VIEW_STATES.lock() {
        states.update(state_key, f);
    }
}

fn effective_viewport_width(recorded_w: f32) -> f32 {
    if recorded_w.is_finite() && recorded_w >= 80.0 {
        recorded_w
    } else {
        DEFAULT_VIEWPORT_W_PX
    }
}

fn compute_canvas_layout(
    viewport_w: f32,
    natural_w: f32,
    natural_h: f32,
    zoom: Option<f32>,
    scroll_x: f32,
    scroll_y: f32,
) -> MermaidCanvasLayout {
    let vw = effective_viewport_width(viewport_w);
    let nw = natural_w.max(1.0);
    let nh = natural_h.max(1.0);
    let avail_w = (vw - 2.0 * CANVAS_PAD_X_PX).max(120.0);
    let fit_scale = (avail_w / nw).min(FIT_MAX_HEIGHT_PX / nh).min(1.0);

    let (display_w, display_h, viewport_h) = match zoom {
        Some(scale) => {
            let clamped = scale.clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
            let dw = (nw * clamped).round().max(1.0);
            let dh = (nh * clamped).round().max(1.0);
            let vh =
                (dh + 2.0 * CANVAS_PAD_Y_PX).clamp(MIN_VIEWPORT_H_PX, ZOOMED_MAX_VIEWPORT_H_PX);
            (dw, dh, vh)
        }
        None => {
            let dw = (nw * fit_scale).round().max(1.0);
            let dh = (nh * fit_scale).round().max(1.0);
            let vh = (dh + 2.0 * CANVAS_PAD_Y_PX).max(MIN_VIEWPORT_H_PX);
            (dw, dh, vh)
        }
    };

    let content_w = display_w + 2.0 * CANVAS_PAD_X_PX;
    let content_h = display_h + 2.0 * CANVAS_PAD_Y_PX;
    let max_scroll_x = if zoom.is_some() {
        (content_w - vw).max(0.0)
    } else {
        0.0
    };
    let max_scroll_y = if zoom.is_some() {
        (content_h - viewport_h).max(0.0)
    } else {
        0.0
    };

    let clamped_sx = if max_scroll_x > 0.5 {
        scroll_x.clamp(0.0, max_scroll_x)
    } else {
        0.0
    };
    let clamped_sy = if max_scroll_y > 0.5 {
        scroll_y.clamp(0.0, max_scroll_y)
    } else {
        0.0
    };

    let img_left = if max_scroll_x > 0.5 {
        CANVAS_PAD_X_PX - clamped_sx
    } else {
        ((vw - display_w) * 0.5).max(CANVAS_PAD_X_PX)
    };
    let img_top = if max_scroll_y > 0.5 {
        CANVAS_PAD_Y_PX - clamped_sy
    } else {
        ((viewport_h - display_h) * 0.5).max(CANVAS_PAD_Y_PX)
    };

    MermaidCanvasLayout {
        viewport_w: vw,
        viewport_h,
        fit_scale,
        display_w,
        display_h,
        content_w,
        content_h,
        max_scroll_x,
        max_scroll_y,
        scroll_x: clamped_sx,
        scroll_y: clamped_sy,
        img_left,
        img_top,
    }
}

fn compute_scrollbar_thumb(
    viewport: f32,
    content: f32,
    scroll: f32,
    max_scroll: f32,
    track_len: f32,
) -> (f32, f32) {
    let thumb = (track_len * (viewport / content.max(1.0))).clamp(28.0, track_len);
    let offset = if max_scroll > 0.5 {
        (scroll / max_scroll) * (track_len - thumb)
    } else {
        0.0
    };
    (thumb, offset)
}

fn default_click_zoom_from_fit(fit_scale: f32) -> f32 {
    if fit_scale < 0.98 { 1.0 } else { 1.5 }
}

fn step_zoom(current: Option<f32>, fit_scale: f32, direction: i8) -> Option<f32> {
    let cur = current.unwrap_or(fit_scale);
    if direction > 0 {
        let next = ZOOM_STEPS
            .iter()
            .copied()
            .find(|&z| z > cur + 0.02)
            .unwrap_or(*ZOOM_STEPS.last().unwrap());
        Some(next)
    } else {
        let prev = ZOOM_STEPS.iter().rev().copied().find(|&z| z < cur - 0.02);
        match prev {
            Some(z) if fit_scale < 0.98 && z <= fit_scale + 0.02 => None,
            other => other,
        }
    }
}

fn compute_wheel_zoom(current: Option<f32>, fit_scale: f32, delta_y: f32) -> Option<f32> {
    let cur = current.unwrap_or(fit_scale);
    let notches = (delta_y / 108.0).clamp(-1.5, 1.5);
    let next = (cur * 1.2_f32.powf(notches)).clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
    if delta_y < 0.0 && fit_scale < 0.98 && next <= fit_scale + 0.02 {
        None
    } else {
        Some(next)
    }
}

/// Switches `st.zoom` to `next_zoom`, keeping the diagram point under `anchor_local`
/// (or viewport center if `None`) visually anchored across the scale change.
fn apply_anchored_zoom(
    st: &mut MermaidViewState,
    natural_w: f32,
    natural_h: f32,
    next_zoom: Option<f32>,
    anchor_local: Option<(f32, f32)>,
) {
    let old = compute_canvas_layout(
        st.viewport_width,
        natural_w,
        natural_h,
        st.zoom,
        st.scroll_x,
        st.scroll_y,
    );
    let Some(target_scale) = next_zoom else {
        st.zoom = None;
        st.scroll_x = 0.0;
        st.scroll_y = 0.0;
        return;
    };

    let (ax, ay) = anchor_local.unwrap_or((old.viewport_w * 0.5, old.viewport_h * 0.5));
    let ax = ax.clamp(0.0, old.viewport_w);
    let ay = ay.clamp(0.0, old.viewport_h);

    let u = ((ax - old.img_left) / old.display_w.max(1.0)).clamp(0.0, 1.0);
    let v = ((ay - old.img_top) / old.display_h.max(1.0)).clamp(0.0, 1.0);

    let next_clamped = target_scale.clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
    let new_layout =
        compute_canvas_layout(st.viewport_width, natural_w, natural_h, Some(next_clamped), 0.0, 0.0);

    let next_sx = if new_layout.max_scroll_x > 0.5 {
        (CANVAS_PAD_X_PX + u * new_layout.display_w - ax).clamp(0.0, new_layout.max_scroll_x)
    } else {
        0.0
    };
    let ay_scaled = ay * (new_layout.viewport_h / old.viewport_h.max(1.0));
    let next_sy = if new_layout.max_scroll_y > 0.5 {
        (CANVAS_PAD_Y_PX + v * new_layout.display_h - ay_scaled).clamp(0.0, new_layout.max_scroll_y)
    } else {
        0.0
    };

    st.zoom = Some(next_clamped);
    st.scroll_x = next_sx;
    st.scroll_y = next_sy;
}

fn step_view_zoom(state_key: u64, natural_w: f32, natural_h: f32, direction: i8) {
    update_view_state(state_key, |st| {
        let layout = compute_canvas_layout(
            st.viewport_width,
            natural_w,
            natural_h,
            st.zoom,
            st.scroll_x,
            st.scroll_y,
        );
        let next = step_zoom(st.zoom, layout.fit_scale, direction);
        apply_anchored_zoom(st, natural_w, natural_h, next, None);
    });
}

fn begin_canvas_drag(
    st: &mut MermaidViewState,
    mouse_x: f32,
    mouse_y: f32,
    click_count: usize,
    natural_w: f32,
    natural_h: f32,
) {
    let layout = compute_canvas_layout(
        st.viewport_width,
        natural_w,
        natural_h,
        st.zoom,
        st.scroll_x,
        st.scroll_y,
    );
    st.scroll_x = layout.scroll_x;
    st.scroll_y = layout.scroll_y;
    let local_x = (mouse_x - st.viewport_origin_x).clamp(0.0, layout.viewport_w);
    let local_y = (mouse_y - st.viewport_origin_y).clamp(0.0, layout.viewport_h);
    st.drag = Some(MermaidDragState {
        start_mouse_x: mouse_x,
        start_mouse_y: mouse_y,
        start_scroll_x: layout.scroll_x,
        start_scroll_y: layout.scroll_y,
        click_local_x: local_x,
        click_local_y: local_y,
        started_in_fit: st.zoom.is_none(),
        moved: false,
        click_count,
    });
}

/// Applies pointer movement during an active press/drag session.
/// Returns `true` when view state changed and requires a repaint.
fn update_canvas_drag(
    st: &mut MermaidViewState,
    mouse_x: f32,
    mouse_y: f32,
    left_button_held: bool,
    natural_w: f32,
    natural_h: f32,
) -> bool {
    let Some(mut drag) = st.drag else {
        return false;
    };
    if !left_button_held {
        st.drag = None;
        return true;
    }

    let dx = mouse_x - drag.start_mouse_x;
    let dy = mouse_y - drag.start_mouse_y;

    if !drag.moved {
        if dx.hypot(dy) < DRAG_THRESHOLD_PX {
            return false;
        }
        drag.moved = true;
        if drag.started_in_fit {
            let fit_layout = compute_canvas_layout(
                st.viewport_width,
                natural_w,
                natural_h,
                None,
                0.0,
                0.0,
            );
            let target_zoom = default_click_zoom_from_fit(fit_layout.fit_scale);
            apply_anchored_zoom(
                st,
                natural_w,
                natural_h,
                Some(target_zoom),
                Some((drag.click_local_x, drag.click_local_y)),
            );
            drag.started_in_fit = false;
            drag.start_mouse_x = mouse_x;
            drag.start_mouse_y = mouse_y;
            drag.start_scroll_x = st.scroll_x;
            drag.start_scroll_y = st.scroll_y;
            st.drag = Some(drag);
            return true;
        }
    }

    let layout = compute_canvas_layout(
        st.viewport_width,
        natural_w,
        natural_h,
        st.zoom,
        st.scroll_x,
        st.scroll_y,
    );
    let next_sx = if layout.max_scroll_x > 0.5 {
        (drag.start_scroll_x - (mouse_x - drag.start_mouse_x)).clamp(0.0, layout.max_scroll_x)
    } else {
        0.0
    };
    let next_sy = if layout.max_scroll_y > 0.5 {
        (drag.start_scroll_y - (mouse_y - drag.start_mouse_y)).clamp(0.0, layout.max_scroll_y)
    } else {
        0.0
    };

    let changed = (next_sx - st.scroll_x).abs() > 0.25 || (next_sy - st.scroll_y).abs() > 0.25;
    st.scroll_x = next_sx;
    st.scroll_y = next_sy;
    st.drag = Some(drag);
    changed
}

/// Finishes an active press/drag session on left mouse release.
/// Clean click in Fit mode zooms anchored at the click point; double-click in Zoomed mode resets to Fit.
fn finish_canvas_drag(
    st: &mut MermaidViewState,
    natural_w: f32,
    natural_h: f32,
) -> bool {
    let Some(drag) = st.drag.take() else {
        return false;
    };
    if !drag.moved {
        if st.zoom.is_none() {
            let fit_layout = compute_canvas_layout(
                st.viewport_width,
                natural_w,
                natural_h,
                None,
                0.0,
                0.0,
            );
            let target = default_click_zoom_from_fit(fit_layout.fit_scale);
            apply_anchored_zoom(
                st,
                natural_w,
                natural_h,
                Some(target),
                Some((drag.click_local_x, drag.click_local_y)),
            );
        } else if drag.click_count >= 2 {
            apply_anchored_zoom(st, natural_w, natural_h, None, None);
        }
    }
    true
}

/// Renders an interactive Mermaid diagram card (with diagram/source toggle, zoom, and copy)
/// usable from any GPUI view (`AioApp`, `CodeView`, `VaultView`, modals, etc.).
pub fn render_mermaid_card<V: 'static>(
    card_id: impl Into<SharedString>,
    source: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    let card_id: SharedString = card_id.into();
    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();
    let (outcome, evicted_images) = get_or_render(trimmed, mode, &svg_renderer);
    for img in evicted_images {
        cx.drop_image(img, None);
    }

    // Key view state by stable `card_id` so live edits / streaming updates preserve zoom & pan
    // instead of thrashing `VIEW_STATES`.
    let state_key = normalize_state_key(hash_value(&card_id.as_ref()));
    let view_state = read_view_state(state_key);
    let is_copied = view_state
        .copied_until
        .is_some_and(|until| Instant::now() < until);

    let (kind_label, natural_dims, render_error) = match &outcome {
        MermaidRenderOutcome::Ready(r) => (Some(r.kind_label), Some((r.width, r.height)), None),
        MermaidRenderOutcome::Failed(err) => (None, None, Some(err.clone())),
    };
    let showing_source = view_state.show_source || render_error.is_some();
    let (natural_w, natural_h) = natural_dims.unwrap_or((480.0, 240.0));
    let canvas_layout = compute_canvas_layout(
        view_state.viewport_width,
        natural_w,
        natural_h,
        view_state.zoom,
        view_state.scroll_x,
        view_state.scroll_y,
    );

    let copy_text = trimmed.to_owned();
    let zoom_label = match view_state.zoom {
        None => "适应".to_owned(),
        Some(z) => format!("{}%", (z * 100.0).round() as i32),
    };

    let diagram_surface_bg = match mode {
        UiThemeMode::Dark => gpui::rgb(0x16181D),
        UiThemeMode::Light => gpui::rgb(0xF8FAFC),
    };

    let id_prefix = card_id.clone();

    div()
        .id(card_id.clone())
        .w_full()
        .min_w_0()
        .my_1()
        .rounded(px(RADIUS_MD))
        .bg(c(BG_PANEL))
        .border_1()
        .border_color(c(BORDER_SUBTLE))
        .overflow_hidden()
        .flex()
        .flex_col()
        // Header toolbar
        .child(
            div()
                .h(px(32.0))
                .px_3()
                .bg(c(BG_CARD))
                .border_b_1()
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
                        .gap_1p5()
                        .child(icon(IconName::GitBranch, 12.5).text_color(c(ACCENT_BLUE)))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child("Mermaid"),
                        )
                        .when_some(kind_label, |row, label| {
                            row.child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(label),
                            )
                        })
                        .when(render_error.is_some(), |row| {
                            row.child(
                                div()
                                    .px_1p5()
                                    .py(px(1.0))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .text_size(text_micro())
                                    .text_color(c(ACCENT_AMBER))
                                    .child("解析失败 · 已显示源码"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        // Zoom controls (only when diagram is visible)
                        .when(!showing_source, |bar| {
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-zoom-out")))
                                    .h(px(22.0))
                                    .px_1p5()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("缩小"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        step_view_zoom(state_key, natural_w, natural_h, -1);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Minus, 11.0).text_color(c(TEXT_SECONDARY))),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-zoom-reset")))
                                    .h(px(22.0))
                                    .px_1p5()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(if view_state.zoom.is_some() {
                                        c(ACCENT_BLUE_BG)
                                    } else {
                                        c(BG_INPUT)
                                    })
                                    .border_1()
                                    .border_color(if view_state.zoom.is_some() {
                                        c(ACCENT_BLUE_BORDER)
                                    } else {
                                        c(BORDER_SUBTLE)
                                    })
                                    .hover(|s| s.border_color(c(BORDER_STRONG)))
                                    .text_size(text_micro())
                                    .text_color(if view_state.zoom.is_some() {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .tooltip(tip(if view_state.zoom.is_some() {
                                        "恢复适应宽度"
                                    } else {
                                        "切换为 100% 原始比例"
                                    }))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        update_view_state(state_key, |st| {
                                            let next = match st.zoom {
                                                None => Some(1.0),
                                                Some(_) => None,
                                            };
                                            apply_anchored_zoom(st, natural_w, natural_h, next, None);
                                        });
                                        cx.notify();
                                    }))
                                    .child(zoom_label),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-zoom-in")))
                                    .h(px(22.0))
                                    .px_1p5()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("放大"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        step_view_zoom(state_key, natural_w, natural_h, 1);
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Plus, 11.0).text_color(c(TEXT_SECONDARY))),
                            )
                        })
                        // Diagram / Source toggle (when diagram succeeded)
                        .when(render_error.is_none(), |bar| {
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-toggle-src")))
                                    .h(px(22.0))
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_SECONDARY))
                                    .tooltip(tip(if view_state.show_source {
                                        "切回图表视图"
                                    } else {
                                        "查看 Mermaid 源码"
                                    }))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        update_view_state(state_key, |st| {
                                            st.show_source = !st.show_source;
                                            if st.show_source && st.drag.take().is_some() {
                                                clear_active_drag_key(state_key);
                                            }
                                        });
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(
                                            if view_state.show_source {
                                                IconName::Eye
                                            } else {
                                                IconName::Code
                                            },
                                            11.5,
                                        )
                                        .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(if view_state.show_source { "图表" } else { "源码" }),
                            )
                        })
                        // Copy source button
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_prefix}-copy")))
                                .h(px(22.0))
                                .px_2()
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_size(text_micro())
                                .text_color(if is_copied {
                                    c(ACCENT_GREEN)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .tooltip(tip("复制 Mermaid 源码"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    update_view_state(state_key, |st| {
                                        st.copied_until =
                                            Some(Instant::now() + Duration::from_secs(2));
                                    });
                                    cx.spawn(async move |this, cx| {
                                        cx.background_executor()
                                            .timer(Duration::from_secs(2))
                                            .await;
                                        let _ = this.update(cx, |_, cx| cx.notify());
                                    })
                                    .detach();
                                    cx.notify();
                                }))
                                .child(
                                    icon(
                                        if is_copied {
                                            IconName::Check
                                        } else {
                                            IconName::Copy
                                        },
                                        11.5,
                                    )
                                    .text_color(if is_copied {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    }),
                                )
                                .child(if is_copied { "已复制" } else { "复制" }),
                        ),
                ),
        )
        // Body: rendered diagram or source fallback
        .child(match (&outcome, showing_source) {
            (MermaidRenderOutcome::Ready(rendered), false) => {
                let is_dragging = view_state.drag.is_some();
                let can_pan = canvas_layout.can_pan();
                let cursor_style = if is_dragging {
                    CursorStyle::ClosedHand
                } else if can_pan {
                    CursorStyle::OpenHand
                } else {
                    CursorStyle::PointingHand
                };
                let tooltip_text = if view_state.zoom.is_none() {
                    if canvas_layout.fit_scale < 0.98 {
                        "点击或拖拽以 100% 原始比例查看 · Ctrl+滚轮缩放"
                    } else {
                        "点击放大查看 · Ctrl+滚轮缩放"
                    }
                } else if can_pan {
                    "按住左键拖拽平移 · 双击恢复适应 · Ctrl+滚轮缩放"
                } else {
                    "双击恢复适应 · Ctrl+滚轮缩放"
                };

                let weak_for_probe = cx.entity().downgrade();
                let weak_for_drag = cx.entity().downgrade();

                let track_bg = match mode {
                    UiThemeMode::Dark => gpui::rgba(0xFFFFFF14),
                    UiThemeMode::Light => gpui::rgba(0x0F172A14),
                };
                let thumb_bg = match (mode, is_dragging) {
                    (UiThemeMode::Dark, true) => gpui::rgba(0x94A3B899),
                    (UiThemeMode::Dark, false) => gpui::rgba(0x94A3B859),
                    (UiThemeMode::Light, true) => gpui::rgba(0x47556999),
                    (UiThemeMode::Light, false) => gpui::rgba(0x47556955),
                };

                let show_h_bar = canvas_layout.max_scroll_x > 0.5;
                let show_v_bar = canvas_layout.max_scroll_y > 0.5;
                let h_track_margin_right = if show_v_bar { 14.0 } else { 8.0 };
                let h_track_w = (canvas_layout.viewport_w - 8.0 - h_track_margin_right).max(32.0);
                let (h_thumb_w, h_thumb_left) = compute_scrollbar_thumb(
                    canvas_layout.viewport_w,
                    canvas_layout.content_w,
                    canvas_layout.scroll_x,
                    canvas_layout.max_scroll_x,
                    h_track_w,
                );

                let v_track_margin_bottom = if show_h_bar { 14.0 } else { 8.0 };
                let v_track_h = (canvas_layout.viewport_h - 8.0 - v_track_margin_bottom).max(32.0);
                let (v_thumb_h, v_thumb_top) = compute_scrollbar_thumb(
                    canvas_layout.viewport_h,
                    canvas_layout.content_h,
                    canvas_layout.scroll_y,
                    canvas_layout.max_scroll_y,
                    v_track_h,
                );
                let prev_ox = view_state.viewport_origin_x;
                let prev_oy = view_state.viewport_origin_y;
                let prev_w = view_state.viewport_width;

                div()
                    .id(SharedString::from(format!("{id_prefix}-canvas")))
                    .relative()
                    .w_full()
                    .min_w_0()
                    .h(px(canvas_layout.viewport_h))
                    .bg(diagram_surface_bg)
                    .overflow_hidden()
                    .cursor(cursor_style)
                    .when(!is_dragging, |d| d.tooltip(tip(tooltip_text)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            ACTIVE_DRAG_KEY.store(state_key, Ordering::Relaxed);
                            update_view_state(state_key, |st| {
                                begin_canvas_drag(
                                    st,
                                    f32::from(ev.position.x),
                                    f32::from(ev.position.y),
                                    ev.click_count,
                                    natural_w,
                                    natural_h,
                                );
                            });
                            cx.notify();
                        }),
                    )
                    .on_scroll(cx.listener(move |_, ev: &ScrollEvent, _, cx| {
                        let delta = ev.delta.pixel_delta(px(36.0));
                        let dx = f32::from(delta.x);
                        let dy = f32::from(delta.y);

                        if (ev.modifiers.control || ev.modifiers.platform) && dy.abs() > 0.01 {
                            cx.stop_propagation();
                            update_view_state(state_key, |st| {
                                let layout = compute_canvas_layout(
                                    st.viewport_width,
                                    natural_w,
                                    natural_h,
                                    st.zoom,
                                    st.scroll_x,
                                    st.scroll_y,
                                );
                                let local_x = (f32::from(ev.position.x) - st.viewport_origin_x)
                                    .clamp(0.0, layout.viewport_w);
                                let local_y = (f32::from(ev.position.y) - st.viewport_origin_y)
                                    .clamp(0.0, layout.viewport_h);
                                let next = compute_wheel_zoom(st.zoom, layout.fit_scale, dy);
                                apply_anchored_zoom(
                                    st,
                                    natural_w,
                                    natural_h,
                                    next,
                                    Some((local_x, local_y)),
                                );
                            });
                            cx.notify();
                            return;
                        }

                        // Shift+wheel or horizontal trackpad swipe pans horizontally when zoomed.
                        let horiz = if ev.modifiers.shift && dy.abs() > 0.01 {
                            -dy
                        } else if dx.abs() > 0.01 && dx.abs() >= dy.abs() * 0.5 {
                            -dx
                        } else {
                            0.0
                        };
                        if horiz.abs() > 0.01 {
                            let mut consumed = false;
                            update_view_state(state_key, |st| {
                                if st.zoom.is_none() {
                                    return;
                                }
                                let layout = compute_canvas_layout(
                                    st.viewport_width,
                                    natural_w,
                                    natural_h,
                                    st.zoom,
                                    st.scroll_x,
                                    st.scroll_y,
                                );
                                if layout.max_scroll_x > 0.5 {
                                    let next_x =
                                        (layout.scroll_x + horiz).clamp(0.0, layout.max_scroll_x);
                                    if (next_x - st.scroll_x).abs() > 0.01 || ev.modifiers.shift {
                                        st.scroll_x = next_x;
                                        consumed = true;
                                    }
                                }
                            });
                            if consumed {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }
                    }))
                    // Bounds probe + window-level drag tracking so panning continues smoothly
                    // even when the pointer temporarily leaves the card bounds.
                    .child(
                        gpui::canvas(
                            move |bounds, window, _cx| {
                                let ox = f32::from(bounds.origin.x);
                                let oy = f32::from(bounds.origin.y);
                                let w = f32::from(bounds.size.width);
                                // Fast path: skip locking `VIEW_STATES` on steady frames when bounds didn't move.
                                if (ox - prev_ox).abs() <= 0.5
                                    && (oy - prev_oy).abs() <= 0.5
                                    && (w - prev_w).abs() <= 1.0
                                {
                                    return;
                                }
                                let mut width_changed = false;
                                update_view_state(state_key, |st| {
                                    st.viewport_origin_x = ox;
                                    st.viewport_origin_y = oy;
                                    if w > 60.0 && (w - st.viewport_width).abs() > 1.0 {
                                        st.viewport_width = w;
                                        let clamped = compute_canvas_layout(
                                            w,
                                            natural_w,
                                            natural_h,
                                            st.zoom,
                                            st.scroll_x,
                                            st.scroll_y,
                                        );
                                        st.scroll_x = clamped.scroll_x;
                                        st.scroll_y = clamped.scroll_y;
                                        width_changed = true;
                                    }
                                });
                                if width_changed {
                                    let weak = weak_for_probe.clone();
                                    window.on_next_frame(move |_, cx| {
                                        let _ = weak.update(cx, |_, cx| cx.notify());
                                    });
                                }
                            },
                            move |_bounds, _, window, _cx| {
                                let weak_move = weak_for_drag.clone();
                                window.on_mouse_event(
                                    move |ev: &MouseMoveEvent, phase, _window, cx| {
                                        if phase != DispatchPhase::Capture
                                            || ACTIVE_DRAG_KEY.load(Ordering::Relaxed) != state_key
                                        {
                                            return;
                                        }
                                        let left_held =
                                            ev.pressed_button == Some(MouseButton::Left);
                                        let mut changed = false;
                                        update_view_state(state_key, |st| {
                                            changed = update_canvas_drag(
                                                st,
                                                f32::from(ev.position.x),
                                                f32::from(ev.position.y),
                                                left_held,
                                                natural_w,
                                                natural_h,
                                            );
                                        });
                                        if !left_held {
                                            clear_active_drag_key(state_key);
                                        }
                                        if changed {
                                            let _ = weak_move.update(cx, |_, cx| cx.notify());
                                        }
                                    },
                                );

                                let weak_up = weak_for_drag.clone();
                                window.on_mouse_event(
                                    move |ev: &MouseUpEvent, phase, _window, cx| {
                                        if phase != DispatchPhase::Capture
                                            || ev.button != MouseButton::Left
                                            || ACTIVE_DRAG_KEY.load(Ordering::Relaxed) != state_key
                                        {
                                            return;
                                        }
                                        clear_active_drag_key(state_key);
                                        cx.stop_propagation();
                                        let mut changed = false;
                                        update_view_state(state_key, |st| {
                                            changed =
                                                finish_canvas_drag(st, natural_w, natural_h);
                                        });
                                        if changed {
                                            let _ = weak_up.update(cx, |_, cx| cx.notify());
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .inset_0(),
                    )
                    // Explicitly sized & positioned rasterized Mermaid diagram
                    .child(
                        gpui::img(rendered.image.clone())
                            .absolute()
                            .left(px(canvas_layout.img_left.round()))
                            .top(px(canvas_layout.img_top.round()))
                            .w(px(canvas_layout.display_w))
                            .h(px(canvas_layout.display_h))
                            .object_fit(ObjectFit::Contain),
                    )
                    // Subtle horizontal pan indicator when diagram overflows horizontally
                    .when(show_h_bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(8.0))
                                .right(px(h_track_margin_right))
                                .bottom(px(5.0))
                                .h(px(4.0))
                                .rounded(px(2.0))
                                .bg(track_bg)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(px(h_thumb_left.round()))
                                        .w(px(h_thumb_w.round()))
                                        .rounded(px(2.0))
                                        .bg(thumb_bg),
                                ),
                        )
                    })
                    // Subtle vertical pan indicator when diagram overflows vertically
                    .when(show_v_bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(8.0))
                                .bottom(px(v_track_margin_bottom))
                                .right(px(5.0))
                                .w(px(4.0))
                                .rounded(px(2.0))
                                .bg(track_bg)
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .right_0()
                                        .top(px(v_thumb_top.round()))
                                        .h(px(v_thumb_h.round()))
                                        .rounded(px(2.0))
                                        .bg(thumb_bg),
                                ),
                        )
                    })
                    .into_any_element()
            }
            _ => div()
                .w_full()
                .min_w_0()
                .bg(c(BG_INPUT))
                .px_3p5()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .id(SharedString::from(format!("{id_prefix}-src")))
                        .w_full()
                        .overflow_x_scroll()
                        .font_family("JetBrains Mono")
                        .text_size(text_caption())
                        .line_height(px(19.0))
                        .text_color(c(TEXT_PRIMARY))
                        .child(trimmed.to_owned()),
                )
                .when_some(render_error, |col, err| {
                    col.child(
                        div()
                            .pt_1p5()
                            .border_t_1()
                            .border_color(c(BORDER_SUBTLE))
                            .text_size(text_micro())
                            .text_color(c(TEXT_MUTED))
                            .child(format!("渲染错误：{err}")),
                    )
                })
                .into_any_element(),
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiles_cjk_multiline_roadmap_flowchart_in_dark_and_light_themes() {
        let diagram = r#"flowchart LR
    P1["阶段一：3-5月<br/>平台底座与 DevOps 1.0<br/>统一权限/审批流/OAuth2<br/>应用变更发布/Helm/GPU/私有化打包"]
    P2["阶段二：6-9月<br/>云原生交付深水区<br/>渐进式灰度/版本化资源治理<br/>Helm中间件/AI训练/集群运维"]
    P3["阶段三：10-11月<br/>Agent下沉与v1.0.4瘦身<br/>Go Agent/独立可观测/Semgrep<br/>权限收敛/TiDB零停机迁移包"]
    P4["阶段四：11月底-12月<br/>WorkHub v2.0.1 全面跃迁<br/>9仓四层无环架构/多形态应用<br/>AI-Native & MCP/昇腾NPU/深度瘦身"]
    P1 --> P2 --> P3 --> P4"#;

        let dark = compile_mermaid_svg(diagram, UiThemeMode::Dark).expect("dark svg");
        assert_eq!(dark.kind_label, "流程图");
        assert!(dark.svg.contains("<svg"));
        assert!(dark.svg.contains("阶段一"));
        assert!(dark.svg.contains("WorkHub v2.0.1"));
        assert!(dark.width > 400.0 && dark.height > 80.0);

        let light = compile_mermaid_svg(diagram, UiThemeMode::Light).expect("light svg");
        assert!(light.svg.contains("#F8FAFC"));
        assert!(dark.svg.contains("#16181D"));
    }

    #[test]
    fn compiles_sequence_diagram_and_rejects_empty_input() {
        let seq = r#"sequenceDiagram
    participant U as 用户
    participant A as AIO
    U->>A: 发送 Mermaid 图表
    A-->>U: 原生 SVG 渲染结果"#;
        let compiled = compile_mermaid_svg(seq, UiThemeMode::Dark).expect("sequence svg");
        assert_eq!(compiled.kind_label, "时序图");
        assert!(compiled.svg.contains("<svg"));
        assert!(compiled.svg.contains("原生"));
        assert!(compiled.svg.contains("渲染结果"));

        assert!(compile_mermaid_svg("   \n  ", UiThemeMode::Dark).is_err());
    }

    #[test]
    fn clamps_raster_scale_for_gpui_smooth_factor_and_handles_malformed_diagrams() {
        assert!((mermaid_raster_scale(400.0) - 1.0).abs() < 1e-4);
        assert!((mermaid_raster_scale(2048.0) - 1.0).abs() < 1e-4);
        assert!((mermaid_raster_scale(4096.0) - 0.5).abs() < 1e-4);
        assert!((mermaid_raster_scale(20_000.0) - 0.25).abs() < 1e-4);

        for malformed in [
            "flowchart LR\n  A[",
            "sequenceDiagram\n  ->>",
            "gantt\n  :::",
            "pie\n  \"A\" : NaN",
        ] {
            let _ = compile_mermaid_svg(malformed, UiThemeMode::Dark);
        }
    }

    #[test]
    fn fit_mode_computes_exact_aspect_height_without_excess_letterboxing() {
        // Wide 1600x520 diagram inside an 832px viewport (avail_w = 800px -> fit_scale = 0.5).
        let layout = compute_canvas_layout(832.0, 1600.0, 520.0, None, 0.0, 0.0);
        assert!((layout.fit_scale - 0.5).abs() < 1e-4);
        assert!((layout.display_w - 800.0).abs() < 1.0);
        assert!((layout.display_h - 260.0).abs() < 1.0);
        assert!((layout.viewport_h - (260.0 + 2.0 * CANVAS_PAD_Y_PX)).abs() < 1.0);
        assert!(!layout.can_pan());
        assert_eq!(layout.max_scroll_x, 0.0);
        assert_eq!(layout.max_scroll_y, 0.0);
    }

    #[test]
    fn zoomed_mode_supports_2d_pan_clamping_and_double_click_reset() {
        let mut st = MermaidViewState {
            viewport_origin_x: 100.0,
            viewport_origin_y: 200.0,
            viewport_width: 832.0,
            zoom: Some(2.0),
            ..Default::default()
        };
        let nw = 1000.0;
        let nh = 500.0;
        // At 200%: display is 2000x1000 inside 832x640 -> overflows both X and Y.
        let layout = compute_canvas_layout(st.viewport_width, nw, nh, st.zoom, 0.0, 0.0);
        assert!(layout.max_scroll_x > 1100.0);
        assert!(layout.max_scroll_y > 350.0);
        assert!(layout.can_pan());

        // Drag left by 300px and up by 120px -> scroll increases by (300, 120).
        begin_canvas_drag(&mut st, 500.0, 400.0, 1, nw, nh);
        assert!(update_canvas_drag(&mut st, 200.0, 280.0, true, nw, nh));
        assert!((st.scroll_x - 300.0).abs() < 1.0);
        assert!((st.scroll_y - 120.0).abs() < 1.0);

        // Dragging past max clamps cleanly without overshooting.
        assert!(update_canvas_drag(&mut st, -5000.0, -5000.0, true, nw, nh));
        assert!((st.scroll_x - layout.max_scroll_x).abs() < 1.0);
        assert!((st.scroll_y - layout.max_scroll_y).abs() < 1.0);

        // Releasing after drag preserves zoom and scroll position.
        assert!(finish_canvas_drag(&mut st, nw, nh));
        assert_eq!(st.zoom, Some(2.0));
        assert!((st.scroll_x - layout.max_scroll_x).abs() < 1.0);

        // Single click in zoomed mode does NOT accidentally exit zoom.
        begin_canvas_drag(&mut st, 400.0, 350.0, 1, nw, nh);
        assert!(finish_canvas_drag(&mut st, nw, nh));
        assert_eq!(st.zoom, Some(2.0));

        // Double click in zoomed mode resets cleanly back to Fit.
        begin_canvas_drag(&mut st, 400.0, 350.0, 2, nw, nh);
        assert!(finish_canvas_drag(&mut st, nw, nh));
        assert_eq!(st.zoom, None);
        assert_eq!(st.scroll_x, 0.0);
        assert_eq!(st.scroll_y, 0.0);
    }

    #[test]
    fn dragging_or_clicking_wide_diagram_in_fit_mode_anchors_to_100_percent() {
        let nw = 1600.0;
        let nh = 500.0;
        let mut st = MermaidViewState {
            viewport_origin_x: 0.0,
            viewport_origin_y: 0.0,
            viewport_width: 832.0,
            zoom: None,
            ..Default::default()
        };

        // Click near the right side (x = 700) in Fit mode -> zooms to 100% scrolled toward right.
        begin_canvas_drag(&mut st, 700.0, 140.0, 1, nw, nh);
        assert!(finish_canvas_drag(&mut st, nw, nh));
        assert_eq!(st.zoom, Some(1.0));
        assert!(
            st.scroll_x > 500.0,
            "clicking right edge should anchor viewport near right half, got {}",
            st.scroll_x
        );

        // Reset to Fit, then drag immediately without clicking first -> promotes seamlessly to 100% and pans.
        st.zoom = None;
        st.scroll_x = 0.0;
        st.scroll_y = 0.0;
        begin_canvas_drag(&mut st, 400.0, 140.0, 1, nw, nh);
        // Crossing threshold promotes to 100%
        assert!(update_canvas_drag(&mut st, 390.0, 140.0, true, nw, nh));
        assert_eq!(st.zoom, Some(1.0));
        let anchored_x = st.scroll_x;
        // Continued drag pans further right
        assert!(update_canvas_drag(&mut st, 290.0, 140.0, true, nw, nh));
        assert!((st.scroll_x - (anchored_x + 100.0)).abs() < 1.0);
        assert!(finish_canvas_drag(&mut st, nw, nh));
        assert_eq!(st.zoom, Some(1.0));
    }

    #[test]
    fn zoom_stepping_and_wheel_zoom_respect_fit_scale() {
        // Wide diagram fitting at 50%
        assert_eq!(step_zoom(None, 0.50, 1), Some(0.75));
        assert_eq!(step_zoom(Some(0.75), 0.50, 1), Some(1.0));
        // Zooming out from Fit mode must never zoom IN!
        assert_eq!(step_zoom(None, 0.50, -1), None);
        assert_eq!(step_zoom(Some(0.75), 0.50, -1), None);
        // Wheel zoom in from Fit increases scale; wheel zoom out near Fit snaps cleanly to Fit.
        let zoomed = compute_wheel_zoom(None, 0.50, 108.0).expect("zoom in");
        assert!(zoomed > 0.55);
        assert_eq!(compute_wheel_zoom(Some(0.55), 0.50, -108.0), None);
    }
}
