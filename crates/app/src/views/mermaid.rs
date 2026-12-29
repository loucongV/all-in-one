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
    AnyElement, App, ClipboardItem, Context, CursorStyle, DispatchPhase, FontWeight, Global,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, ParentElement, RenderImage, ScrollEvent, SharedString, StatefulInteractiveElement,
    Styled, StyledImage as _, SvgRenderer, div, prelude::FluentBuilder as _, px,
};
use gpui_component::ActiveTheme as _;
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
const MAX_TILE_CACHE_ENTRIES: usize = 16;
const MAX_TILE_CACHE_BYTES: usize = 48 * 1024 * 1024;
const MAX_VIEW_STATE_ENTRIES: usize = 128;
const MAX_TEXTURE_EDGE_PX: f32 = 4096.0;
/// `gpui::SvgRenderer::render_single_frame` internally multiplies the passed scale by 2.0
/// (`SMOOTH_SVG_SCALE_FACTOR`). Accounting for it avoids 4x (16x area) double-rasterization.
const GPUI_SVG_INTERNAL_SCALE: f32 = 2.0;
/// Maximum logical CSS edge for a crisp 2x viewport tile (`1920 * 2 = 3840 <= 4096`).
const MAX_TILE_LOGICAL_EDGE_PX: f32 = 1920.0;
/// Re-rasterize the visible SVG sub-viewport whenever the cached overview bitmap drops below
/// 1.5 physical pixels per displayed CSS pixel (covers both giant diagrams at 100% and normal
/// diagrams zoomed past ~150%).
const CRISP_TILE_DPR_THRESHOLD: f32 = 1.5;
const FIT_MAX_HEIGHT_PX: f32 = 640.0;
const ZOOMED_MAX_VIEWPORT_H_PX: f32 = 640.0;
const MIN_VIEWPORT_H_PX: f32 = 120.0;
const DEFAULT_VIEWPORT_W_PX: f32 = 760.0;
const DEFAULT_MODAL_VIEWPORT_W_PX: f32 = 1200.0;
const DEFAULT_MODAL_VIEWPORT_H_PX: f32 = 740.0;
const CANVAS_PAD_X_PX: f32 = 16.0;
const CANVAS_PAD_Y_PX: f32 = 14.0;
const DRAG_THRESHOLD_PX: f32 = 4.0;
const MIN_ZOOM_SCALE: f32 = 0.5;
const MAX_ZOOM_SCALE: f32 = 5.0;
const ZOOM_STEPS: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0];
const MODAL_CARD_ID: &str = "aio-mermaid-lightbox";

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
    svg: Arc<String>,
    viewbox: (f32, f32, f32, f32),
    width: f32,
    height: f32,
    kind_label: &'static str,
}

type MermaidLightboxOpener = Arc<dyn Fn(String, Option<f32>, &mut App) + Send + Sync>;

/// Global hook registered once by `AioApp` so any Mermaid card (Agent timeline, Inspector,
/// Code Markdown preview, Wiki, Todo/Skill modals) can open the full-size lightbox modal.
struct MermaidLightboxHost {
    open: MermaidLightboxOpener,
}

impl Global for MermaidLightboxHost {}

pub fn register_mermaid_lightbox_host(
    open: impl Fn(String, Option<f32>, &mut App) + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(MermaidLightboxHost {
        open: Arc::new(open),
    });
}

pub fn open_mermaid_lightbox(source: String, initial_zoom: Option<f32>, cx: &mut App) {
    let opener = cx
        .try_global::<MermaidLightboxHost>()
        .map(|h| h.open.clone());
    if let Some(open) = opener {
        open(source, initial_zoom, cx);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanvasMode {
    /// Inline card inside Markdown/Timeline: auto-height up to `FIT_MAX_HEIGHT_PX`.
    Inline,
    /// Full-size lightbox modal: fills the available modal body height.
    Modal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TileCacheKey {
    state_key: u64,
    render_key: RenderCacheKey,
}

#[derive(Clone)]
struct CachedViewportTile {
    scale_bucket: u32,
    css_x: f32,
    css_y: f32,
    css_w: f32,
    css_h: f32,
    image: Arc<RenderImage>,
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
    /// `None` = Fit container width/height (never upscaling small diagrams past 100%).
    /// `Some(scale)` = Explicit interactive zoom scale relative to natural SVG dimensions.
    zoom: Option<f32>,
    /// Current 2D pan/scroll offset inside the zoomed viewport (`>= 0.0`).
    scroll_x: f32,
    scroll_y: f32,
    /// Last measured canvas bounds in window coordinates (updated by `gpui::canvas` prepaint).
    viewport_origin_x: f32,
    viewport_origin_y: f32,
    viewport_width: f32,
    viewport_height: f32,
    /// Last rendered natural SVG dimensions (used by modal keyboard zoom shortcuts).
    last_natural_w: f32,
    last_natural_h: f32,
    /// When set on modal open for large diagrams, centers initial pan once real bounds arrive.
    pending_center_on_measure: bool,
    pending_center_y: bool,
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

fn image_estimated_bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    (u32::from(size.width) as usize)
        .saturating_mul(u32::from(size.height) as usize)
        .saturating_mul(4)
}

fn outcome_estimated_bytes(outcome: &MermaidRenderOutcome) -> usize {
    match outcome {
        MermaidRenderOutcome::Ready(r) => image_estimated_bytes(&r.image).saturating_add(r.svg.len()),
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

#[derive(Default)]
struct BoundedTileCache {
    entries: HashMap<TileCacheKey, (CachedViewportTile, usize)>,
    order: VecDeque<TileCacheKey>,
    total_bytes: usize,
}

impl BoundedTileCache {
    fn get(&mut self, key: &TileCacheKey) -> Option<CachedViewportTile> {
        let tile = self.entries.get(key).map(|(t, _)| t.clone())?;
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(*key);
        }
        Some(tile)
    }

    fn insert(
        &mut self,
        key: TileCacheKey,
        tile: CachedViewportTile,
    ) -> Vec<Arc<RenderImage>> {
        let bytes = image_estimated_bytes(&tile.image);
        let mut evicted = Vec::new();
        if let Some((prev, prev_bytes)) = self.entries.insert(key, (tile, bytes)) {
            self.total_bytes = self.total_bytes.saturating_sub(prev_bytes).saturating_add(bytes);
            evicted.push(prev.image);
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
            self.order.push_back(key);
        } else {
            self.total_bytes = self.total_bytes.saturating_add(bytes);
            self.order.push_back(key);
        }
        while self.entries.len() > MAX_TILE_CACHE_ENTRIES
            || (self.total_bytes > MAX_TILE_CACHE_BYTES && self.entries.len() > 1)
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((entry, old_bytes)) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
                evicted.push(entry.image);
            }
        }
        evicted
    }

    fn remove_state(&mut self, state_key: u64) -> Vec<Arc<RenderImage>> {
        let keys: Vec<TileCacheKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| k.state_key == state_key)
            .collect();
        let mut evicted = Vec::new();
        for key in keys {
            if let Some((entry, old_bytes)) = self.entries.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
                evicted.push(entry.image);
            }
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        }
        evicted
    }
}

static RENDER_CACHE: LazyLock<Mutex<BoundedMermaidCache>> =
    LazyLock::new(|| Mutex::new(BoundedMermaidCache::default()));

static TILE_CACHE: LazyLock<Mutex<BoundedTileCache>> =
    LazyLock::new(|| Mutex::new(BoundedTileCache::default()));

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

/// Parses `viewBox="minX minY width height"` from the opening `<svg ...>` tag.
fn parse_svg_viewbox(svg: &str, fallback_w: f32, fallback_h: f32) -> (f32, f32, f32, f32) {
    let fallback = (0.0, 0.0, fallback_w.max(1.0), fallback_h.max(1.0));
    let Some(svg_start) = svg.find("<svg") else {
        return fallback;
    };
    let Some(open_rel_end) = svg[svg_start..].find('>') else {
        return fallback;
    };
    let attrs = &svg[svg_start + 4..svg_start + open_rel_end];
    let Some(val) = extract_svg_attr_value(attrs, "viewBox") else {
        return fallback;
    };
    let nums: Vec<f32> = val
        .split(|ch: char| ch.is_ascii_whitespace() || ch == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();
    if nums.len() == 4
        && nums.iter().all(|v| v.is_finite())
        && nums[2] > 0.0
        && nums[3] > 0.0
    {
        (nums[0], nums[1], nums[2], nums[3])
    } else {
        fallback
    }
}

fn extract_svg_attr_value<'a>(attrs: &'a str, target_name: &str) -> Option<&'a str> {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            i += 1;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let val = &attrs[val_start..i];
        if i < bytes.len() {
            i += 1;
        }
        if name.eq_ignore_ascii_case(target_name) {
            return Some(val);
        }
    }
    None
}

/// Rewrites ONLY the opening `<svg ...>` tag to slice a sub-viewBox rendered at `(out_w, out_h)`
/// logical CSS pixels. Preserves namespaces (`xmlns`, `xmlns:xlink`), `id`, `class`, etc.
fn build_cropped_svg(
    svg: &str,
    sub_vb: (f32, f32, f32, f32),
    out_w: f32,
    out_h: f32,
) -> Option<String> {
    let (vx, vy, vw, vh) = sub_vb;
    if !vx.is_finite()
        || !vy.is_finite()
        || !vw.is_finite()
        || !vh.is_finite()
        || !out_w.is_finite()
        || !out_h.is_finite()
        || vw <= 0.0
        || vh <= 0.0
        || out_w < 1.0
        || out_h < 1.0
    {
        return None;
    }
    let svg_start = svg.find("<svg")?;
    let open_rel_end = svg[svg_start..].find('>')?;
    let open_end = svg_start + open_rel_end;
    let raw_attrs = &svg[svg_start + 4..open_end];

    let mut preserved = String::with_capacity(raw_attrs.len() + 96);
    let mut has_xmlns = false;
    let bytes = raw_attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = &raw_attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            continue;
        }
        let val_start = i;
        i += 1;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        if i < bytes.len() {
            i += 1;
        }
        let quoted_val = &raw_attrs[val_start..i];
        if name.eq_ignore_ascii_case("width")
            || name.eq_ignore_ascii_case("height")
            || name.eq_ignore_ascii_case("viewbox")
            || name.eq_ignore_ascii_case("style")
            || name.eq_ignore_ascii_case("preserveaspectratio")
        {
            continue;
        }
        if name.eq_ignore_ascii_case("xmlns") {
            has_xmlns = true;
        }
        preserved.push(' ');
        preserved.push_str(name);
        preserved.push('=');
        preserved.push_str(quoted_val);
    }

    let mut out = String::with_capacity(svg.len() + 128);
    out.push_str(&svg[..svg_start]);
    out.push_str("<svg");
    if !has_xmlns {
        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
    }
    out.push_str(&preserved);
    out.push_str(&format!(
        " width=\"{out_w:.2}\" height=\"{out_h:.2}\" viewBox=\"{vx:.3} {vy:.3} {vw:.3} {vh:.3}\" preserveAspectRatio=\"none\""
    ));
    out.push_str(&svg[open_end..]);
    Some(out)
}

fn compute_tile_axis(
    vis_start: f32,
    vis_end: f32,
    display_len: f32,
    overscan: f32,
    max_tile_edge: f32,
) -> (f32, f32) {
    let mut start = (vis_start - overscan).max(0.0);
    let mut end = (vis_end + overscan).min(display_len);
    let max_edge = max_tile_edge.max(1.0);
    if end - start > max_edge {
        let vis_len = (vis_end - vis_start).max(1.0);
        if vis_len <= max_edge {
            let center = (vis_start + vis_end) * 0.5;
            start = (center - max_edge * 0.5).clamp(0.0, (display_len - max_edge).max(0.0));
            end = (start + max_edge).min(display_len);
            if start > vis_start {
                start = vis_start;
                end = (start + max_edge).min(display_len);
            } else if end < vis_end {
                end = vis_end;
                start = (end - max_edge).max(0.0);
            }
        } else {
            start = vis_start;
            end = vis_end;
        }
    }
    let snapped_start = start.floor().clamp(0.0, (display_len - 1.0).max(0.0));
    let snapped_end = end.ceil().clamp(snapped_start + 1.0, display_len.max(1.0));
    (snapped_start, (snapped_end - snapped_start).max(1.0))
}

/// Computes the diagram-local CSS rect `(css_x, css_y, css_w, css_h)` to rasterize as a crisp
/// viewport tile (covering the visible diagram slice plus overscan for stutter-free panning).
fn compute_tile_rect(
    layout: &MermaidCanvasLayout,
    max_tile_edge: f32,
) -> Option<(f32, f32, f32, f32)> {
    let vis_x0 = (-layout.img_left).clamp(0.0, layout.display_w);
    let vis_y0 = (-layout.img_top).clamp(0.0, layout.display_h);
    let vis_x1 = (layout.viewport_w - layout.img_left).clamp(0.0, layout.display_w);
    let vis_y1 = (layout.viewport_h - layout.img_top).clamp(0.0, layout.display_h);
    if vis_x1 - vis_x0 < 1.0 || vis_y1 - vis_y0 < 1.0 {
        return None;
    }

    let overscan_x = (layout.viewport_w * 0.5).clamp(160.0, 480.0);
    let overscan_y = (layout.viewport_h * 0.5).clamp(160.0, 480.0);
    let (tx, tw) = compute_tile_axis(vis_x0, vis_x1, layout.display_w, overscan_x, max_tile_edge);
    let (ty, th) = compute_tile_axis(vis_y0, vis_y1, layout.display_h, overscan_y, max_tile_edge);
    Some((tx, ty, tw, th))
}

fn tile_scale_bucket(display_w: f32, natural_w: f32) -> u32 {
    ((display_w / natural_w.max(1.0)) * 1000.0).round().max(1.0) as u32
}

fn tile_covers_visible_viewport(
    tile: &CachedViewportTile,
    layout: &MermaidCanvasLayout,
    scale_bucket: u32,
) -> bool {
    if tile.scale_bucket != scale_bucket {
        return false;
    }
    let vis_x0 = (-layout.img_left).clamp(0.0, layout.display_w);
    let vis_y0 = (-layout.img_top).clamp(0.0, layout.display_h);
    let vis_x1 = (layout.viewport_w - layout.img_left).clamp(0.0, layout.display_w);
    let vis_y1 = (layout.viewport_h - layout.img_top).clamp(0.0, layout.display_h);
    tile.css_x <= vis_x0 + 0.5
        && tile.css_y <= vis_y0 + 0.5
        && tile.css_x + tile.css_w >= vis_x1 - 0.5
        && tile.css_y + tile.css_h >= vis_y1 - 0.5
}

fn needs_crisp_viewport_tile(rendered: &RenderedMermaid, layout: &MermaidCanvasLayout) -> bool {
    let size = rendered.image.size(0);
    let px_w = u32::from(size.width) as f32;
    let px_h = u32::from(size.height) as f32;
    let dpr_x = px_w / layout.display_w.max(1.0);
    let dpr_y = px_h / layout.display_h.max(1.0);
    dpr_x.min(dpr_y) < CRISP_TILE_DPR_THRESHOLD
}

fn get_or_render_viewport_tile(
    state_key: u64,
    render_key: RenderCacheKey,
    rendered: &RenderedMermaid,
    layout: &MermaidCanvasLayout,
    svg_renderer: &SvgRenderer,
) -> (Option<CachedViewportTile>, Vec<Arc<RenderImage>>) {
    if !needs_crisp_viewport_tile(rendered, layout) {
        return (None, Vec::new());
    }
    let scale_bucket = tile_scale_bucket(layout.display_w, rendered.width);
    let tile_key = TileCacheKey {
        state_key,
        render_key,
    };

    if let Ok(mut cache) = TILE_CACHE.lock()
        && let Some(hit) = cache.get(&tile_key)
        && tile_covers_visible_viewport(&hit, layout, scale_bucket)
    {
        return (Some(hit), Vec::new());
    }

    let Some((css_x, css_y, css_w, css_h)) = compute_tile_rect(layout, MAX_TILE_LOGICAL_EDGE_PX)
    else {
        return (None, Vec::new());
    };

    let (vb_x, vb_y, vb_w, vb_h) = rendered.viewbox;
    let sub_vb = (
        vb_x + (css_x / layout.display_w.max(1.0)) * vb_w,
        vb_y + (css_y / layout.display_h.max(1.0)) * vb_h,
        (css_w / layout.display_w.max(1.0)) * vb_w,
        (css_h / layout.display_h.max(1.0)) * vb_h,
    );
    let Some(cropped_svg) = build_cropped_svg(&rendered.svg, sub_vb, css_w, css_h) else {
        return (None, Vec::new());
    };

    let tile_raster_scale =
        (MAX_TILE_LOGICAL_EDGE_PX / css_w.max(css_h).max(1.0)).clamp(0.25, 1.0);
    let Ok(image) = svg_renderer.render_single_frame(cropped_svg.as_bytes(), tile_raster_scale)
    else {
        return (None, Vec::new());
    };

    let tile = CachedViewportTile {
        scale_bucket,
        css_x,
        css_y,
        css_w,
        css_h,
        image,
    };
    let evicted = if let Ok(mut cache) = TILE_CACHE.lock() {
        cache.insert(tile_key, tile.clone())
    } else {
        Vec::new()
    };
    (Some(tile), evicted)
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
) -> (RenderCacheKey, MermaidRenderOutcome, Vec<Arc<RenderImage>>) {
    let key = RenderCacheKey {
        code_hash: hash_value(&code),
        code_len: code.len(),
        is_light: mode == UiThemeMode::Light,
    };

    if let Ok(mut cache) = RENDER_CACHE.lock()
        && let Some(hit) = cache.get(&key)
    {
        return (key, hit, Vec::new());
    }

    let outcome = match compile_mermaid_svg(code, mode) {
        Ok(compiled) => {
            let max_edge = compiled.width.max(compiled.height).max(1.0);
            let raster_scale = mermaid_raster_scale(max_edge);
            let viewbox = parse_svg_viewbox(&compiled.svg, compiled.width, compiled.height);
            match svg_renderer.render_single_frame(compiled.svg.as_bytes(), raster_scale) {
                Ok(image) => MermaidRenderOutcome::Ready(RenderedMermaid {
                    image,
                    svg: Arc::new(compiled.svg),
                    viewbox,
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

    (key, outcome, evicted)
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

fn effective_viewport_width(recorded_w: f32, canvas_mode: CanvasMode) -> f32 {
    if recorded_w.is_finite() && recorded_w >= 80.0 {
        recorded_w
    } else {
        match canvas_mode {
            CanvasMode::Inline => DEFAULT_VIEWPORT_W_PX,
            CanvasMode::Modal => DEFAULT_MODAL_VIEWPORT_W_PX,
        }
    }
}

fn effective_modal_viewport_height(recorded_h: f32) -> f32 {
    if recorded_h.is_finite() && recorded_h >= 160.0 {
        recorded_h
    } else {
        DEFAULT_MODAL_VIEWPORT_H_PX
    }
}

fn compute_canvas_layout_for_mode(
    canvas_mode: CanvasMode,
    viewport_size: (f32, f32),
    natural_size: (f32, f32),
    zoom: Option<f32>,
    scroll: (f32, f32),
) -> MermaidCanvasLayout {
    let (viewport_w, viewport_h) = viewport_size;
    let (natural_w, natural_h) = natural_size;
    let (scroll_x, scroll_y) = scroll;
    let vw = effective_viewport_width(viewport_w, canvas_mode);
    let nw = natural_w.max(1.0);
    let nh = natural_h.max(1.0);
    let avail_w = (vw - 2.0 * CANVAS_PAD_X_PX).max(120.0);

    let (fit_scale, display_w, display_h, resolved_vh) = match canvas_mode {
        CanvasMode::Inline => {
            let fit_scale = (avail_w / nw).min(FIT_MAX_HEIGHT_PX / nh).min(1.0);
            match zoom {
                Some(scale) => {
                    let clamped = scale.clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE);
                    let dw = (nw * clamped).round().max(1.0);
                    let dh = (nh * clamped).round().max(1.0);
                    let vh = (dh + 2.0 * CANVAS_PAD_Y_PX)
                        .clamp(MIN_VIEWPORT_H_PX, ZOOMED_MAX_VIEWPORT_H_PX);
                    (fit_scale, dw, dh, vh)
                }
                None => {
                    let dw = (nw * fit_scale).round().max(1.0);
                    let dh = (nh * fit_scale).round().max(1.0);
                    let vh = (dh + 2.0 * CANVAS_PAD_Y_PX).max(MIN_VIEWPORT_H_PX);
                    (fit_scale, dw, dh, vh)
                }
            }
        }
        CanvasMode::Modal => {
            let vh = effective_modal_viewport_height(viewport_h);
            let avail_h = (vh - 2.0 * CANVAS_PAD_Y_PX).max(160.0);
            let fit_scale = (avail_w / nw).min(avail_h / nh).min(1.0);
            let scale = match zoom {
                Some(s) => s.clamp(MIN_ZOOM_SCALE, MAX_ZOOM_SCALE),
                None => fit_scale,
            };
            let dw = (nw * scale).round().max(1.0);
            let dh = (nh * scale).round().max(1.0);
            (fit_scale, dw, dh, vh)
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
        (content_h - resolved_vh).max(0.0)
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
        ((resolved_vh - display_h) * 0.5).max(CANVAS_PAD_Y_PX)
    };

    MermaidCanvasLayout {
        viewport_w: vw,
        viewport_h: resolved_vh,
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

#[cfg(test)]
fn compute_canvas_layout(
    viewport_w: f32,
    natural_w: f32,
    natural_h: f32,
    zoom: Option<f32>,
    scroll_x: f32,
    scroll_y: f32,
) -> MermaidCanvasLayout {
    compute_canvas_layout_for_mode(
        CanvasMode::Inline,
        (viewport_w, 0.0),
        (natural_w, natural_h),
        zoom,
        (scroll_x, scroll_y),
    )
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
fn apply_anchored_zoom_for_mode(
    st: &mut MermaidViewState,
    canvas_mode: CanvasMode,
    natural_w: f32,
    natural_h: f32,
    next_zoom: Option<f32>,
    anchor_local: Option<(f32, f32)>,
) {
    st.pending_center_on_measure = false;
    let old = compute_canvas_layout_for_mode(
        canvas_mode,
        (st.viewport_width, st.viewport_height),
        (natural_w, natural_h),
        st.zoom,
        (st.scroll_x, st.scroll_y),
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
    let new_layout = compute_canvas_layout_for_mode(
        canvas_mode,
        (st.viewport_width, st.viewport_height),
        (natural_w, natural_h),
        Some(next_clamped),
        (0.0, 0.0),
    );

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

fn step_view_zoom_for_mode(
    state_key: u64,
    canvas_mode: CanvasMode,
    natural_w: f32,
    natural_h: f32,
    direction: i8,
) {
    update_view_state(state_key, |st| {
        let layout = compute_canvas_layout_for_mode(
            canvas_mode,
            (st.viewport_width, st.viewport_height),
            (natural_w, natural_h),
            st.zoom,
            (st.scroll_x, st.scroll_y),
        );
        let next = step_zoom(st.zoom, layout.fit_scale, direction);
        apply_anchored_zoom_for_mode(st, canvas_mode, natural_w, natural_h, next, None);
    });
}

fn begin_canvas_drag_for_mode(
    st: &mut MermaidViewState,
    canvas_mode: CanvasMode,
    mouse_x: f32,
    mouse_y: f32,
    click_count: usize,
    natural_w: f32,
    natural_h: f32,
) {
    st.pending_center_on_measure = false;
    let layout = compute_canvas_layout_for_mode(
        canvas_mode,
        (st.viewport_width, st.viewport_height),
        (natural_w, natural_h),
        st.zoom,
        (st.scroll_x, st.scroll_y),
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
fn update_canvas_drag_for_mode(
    st: &mut MermaidViewState,
    canvas_mode: CanvasMode,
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
            let fit_layout = compute_canvas_layout_for_mode(
                canvas_mode,
                (st.viewport_width, st.viewport_height),
                (natural_w, natural_h),
                None,
                (0.0, 0.0),
            );
            let target_zoom = default_click_zoom_from_fit(fit_layout.fit_scale);
            apply_anchored_zoom_for_mode(
                st,
                canvas_mode,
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

    let layout = compute_canvas_layout_for_mode(
        canvas_mode,
        (st.viewport_width, st.viewport_height),
        (natural_w, natural_h),
        st.zoom,
        (st.scroll_x, st.scroll_y),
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
fn finish_canvas_drag_for_mode(
    st: &mut MermaidViewState,
    canvas_mode: CanvasMode,
    natural_w: f32,
    natural_h: f32,
) -> bool {
    let Some(drag) = st.drag.take() else {
        return false;
    };
    if !drag.moved {
        if st.zoom.is_none() {
            let fit_layout = compute_canvas_layout_for_mode(
                canvas_mode,
                (st.viewport_width, st.viewport_height),
                (natural_w, natural_h),
                None,
                (0.0, 0.0),
            );
            let target = default_click_zoom_from_fit(fit_layout.fit_scale);
            apply_anchored_zoom_for_mode(
                st,
                canvas_mode,
                natural_w,
                natural_h,
                Some(target),
                Some((drag.click_local_x, drag.click_local_y)),
            );
        } else if drag.click_count >= 2 {
            apply_anchored_zoom_for_mode(st, canvas_mode, natural_w, natural_h, None, None);
        }
    }
    true
}

#[cfg(test)]
fn begin_canvas_drag(
    st: &mut MermaidViewState,
    mouse_x: f32,
    mouse_y: f32,
    click_count: usize,
    natural_w: f32,
    natural_h: f32,
) {
    begin_canvas_drag_for_mode(
        st,
        CanvasMode::Inline,
        mouse_x,
        mouse_y,
        click_count,
        natural_w,
        natural_h,
    );
}

#[cfg(test)]
fn update_canvas_drag(
    st: &mut MermaidViewState,
    mouse_x: f32,
    mouse_y: f32,
    left_button_held: bool,
    natural_w: f32,
    natural_h: f32,
) -> bool {
    update_canvas_drag_for_mode(
        st,
        CanvasMode::Inline,
        mouse_x,
        mouse_y,
        left_button_held,
        natural_w,
        natural_h,
    )
}

#[cfg(test)]
fn finish_canvas_drag(st: &mut MermaidViewState, natural_w: f32, natural_h: f32) -> bool {
    finish_canvas_drag_for_mode(st, CanvasMode::Inline, natural_w, natural_h)
}

fn modal_state_key() -> u64 {
    normalize_state_key(hash_value(&MODAL_CARD_ID))
}

/// Resets lightbox modal view state for a freshly opened Mermaid diagram.
/// Large diagrams (such as tall Mindmaps) open immediately at crisp `100%` centered on the
/// diagram instead of tiny unreadable slivers.
pub fn prepare_mermaid_modal(source: &str, initial_zoom: Option<f32>, cx: &mut App) {
    let state_key = modal_state_key();
    clear_active_drag_key(state_key);
    let evicted = TILE_CACHE
        .lock()
        .map(|mut cache| cache.remove_state(state_key))
        .unwrap_or_default();
    for img in evicted {
        cx.drop_image(img, None);
    }

    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();
    let (_, outcome, evicted_render) = get_or_render(trimmed, mode, &svg_renderer);
    for img in evicted_render {
        cx.drop_image(img, None);
    }

    let (natural_w, natural_h, is_mindmap) = match &outcome {
        MermaidRenderOutcome::Ready(r) => (r.width, r.height, r.kind_label == "思维导图"),
        MermaidRenderOutcome::Failed(_) => (480.0, 240.0, false),
    };

    let auto_zoom = initial_zoom.or_else(|| {
        let preview = compute_canvas_layout_for_mode(
            CanvasMode::Modal,
            (DEFAULT_MODAL_VIEWPORT_W_PX, DEFAULT_MODAL_VIEWPORT_H_PX),
            (natural_w, natural_h),
            None,
            (0.0, 0.0),
        );
        if preview.fit_scale < 0.65 {
            Some(1.0)
        } else {
            None
        }
    });

    update_view_state(state_key, |st| {
        st.show_source = false;
        st.drag = None;
        st.copied_until = None;
        st.last_natural_w = natural_w;
        st.last_natural_h = natural_h;
        st.zoom = auto_zoom;
        if let Some(scale) = auto_zoom {
            let layout = compute_canvas_layout_for_mode(
                CanvasMode::Modal,
                (st.viewport_width, st.viewport_height),
                (natural_w, natural_h),
                Some(scale),
                (0.0, 0.0),
            );
            st.scroll_x = layout.max_scroll_x * 0.5;
            st.scroll_y = if is_mindmap {
                layout.max_scroll_y * 0.5
            } else {
                0.0
            };
            st.pending_center_on_measure = true;
            st.pending_center_y = is_mindmap;
        } else {
            st.scroll_x = 0.0;
            st.scroll_y = 0.0;
            st.pending_center_on_measure = false;
            st.pending_center_y = false;
        }
    });
}

/// Releases transient drag and GPU tile resources when the Mermaid lightbox modal closes.
pub fn close_mermaid_modal(cx: &mut App) {
    let state_key = modal_state_key();
    clear_active_drag_key(state_key);
    update_view_state(state_key, |st| {
        st.drag = None;
    });
    let evicted = TILE_CACHE
        .lock()
        .map(|mut cache| cache.remove_state(state_key))
        .unwrap_or_default();
    for img in evicted {
        cx.drop_image(img, None);
    }
}

pub fn step_modal_zoom(direction: i8) {
    let state_key = modal_state_key();
    let st = read_view_state(state_key);
    let nw = if st.last_natural_w > 1.0 {
        st.last_natural_w
    } else {
        480.0
    };
    let nh = if st.last_natural_h > 1.0 {
        st.last_natural_h
    } else {
        240.0
    };
    step_view_zoom_for_mode(state_key, CanvasMode::Modal, nw, nh, direction);
}

pub fn reset_modal_zoom() {
    let state_key = modal_state_key();
    update_view_state(state_key, |st| {
        let nw = if st.last_natural_w > 1.0 {
            st.last_natural_w
        } else {
            480.0
        };
        let nh = if st.last_natural_h > 1.0 {
            st.last_natural_h
        } else {
            240.0
        };
        apply_anchored_zoom_for_mode(st, CanvasMode::Modal, nw, nh, None, None);
    });
}

#[allow(clippy::too_many_arguments)]
fn render_mermaid_canvas<V: 'static>(
    id_prefix: &SharedString,
    canvas_mode: CanvasMode,
    state_key: u64,
    render_key: RenderCacheKey,
    mode: UiThemeMode,
    trimmed: &str,
    outcome: &MermaidRenderOutcome,
    showing_source: bool,
    render_error: Option<String>,
    view_state: MermaidViewState,
    canvas_layout: MermaidCanvasLayout,
    natural_w: f32,
    natural_h: f32,
    svg_renderer: &SvgRenderer,
    cx: &mut Context<V>,
) -> AnyElement {
    let diagram_surface_bg = match mode {
        UiThemeMode::Dark => gpui::rgb(0x16181D),
        UiThemeMode::Light => gpui::rgb(0xF8FAFC),
    };

    match (outcome, showing_source) {
        (MermaidRenderOutcome::Ready(rendered), false) => {
            let (crisp_tile, evicted_tiles) = get_or_render_viewport_tile(
                state_key,
                render_key,
                rendered,
                &canvas_layout,
                svg_renderer,
            );
            for img in evicted_tiles {
                cx.drop_image(img, None);
            }

            let is_dragging = view_state.drag.is_some();
            let can_pan = canvas_layout.can_pan();
            let cursor_style = if is_dragging {
                CursorStyle::ClosedHand
            } else if can_pan {
                CursorStyle::OpenHand
            } else {
                CursorStyle::PointingHand
            };
            let tooltip_text = match canvas_mode {
                CanvasMode::Inline => {
                    if view_state.zoom.is_none() {
                        if canvas_layout.fit_scale < 0.98 {
                            "点击或拖拽以 100% 原始比例查看 · Ctrl+滚轮缩放"
                        } else {
                            "点击放大查看 · Ctrl+滚轮缩放"
                        }
                    } else if can_pan {
                        "按住左键拖拽平移 · 双击恢复适应 · Ctrl+滚轮缩放"
                    } else {
                        "双击恢复适应 · Ctrl+滚轮缩放"
                    }
                }
                CanvasMode::Modal => {
                    if can_pan {
                        "按住左键拖拽或滚轮平移 · Ctrl+滚轮缩放 · 双击恢复适应"
                    } else if view_state.zoom.is_none() {
                        "点击放大查看 · Ctrl+滚轮缩放"
                    } else {
                        "双击恢复适应 · Ctrl+滚轮缩放"
                    }
                }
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
            let prev_h = view_state.viewport_height;
            let pending_center = view_state.pending_center_on_measure;

            let diagram_element = if let Some(tile) = crisp_tile {
                gpui::img(tile.image)
                    .absolute()
                    .left(px((canvas_layout.img_left + tile.css_x).round()))
                    .top(px((canvas_layout.img_top + tile.css_y).round()))
                    .w(px(tile.css_w))
                    .h(px(tile.css_h))
                    .object_fit(ObjectFit::Fill)
                    .into_any_element()
            } else {
                gpui::img(rendered.image.clone())
                    .absolute()
                    .left(px(canvas_layout.img_left.round()))
                    .top(px(canvas_layout.img_top.round()))
                    .w(px(canvas_layout.display_w))
                    .h(px(canvas_layout.display_h))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            };

            let mut container = div()
                .id(SharedString::from(format!("{id_prefix}-canvas")))
                .relative()
                .w_full()
                .min_w_0()
                .bg(diagram_surface_bg)
                .overflow_hidden()
                .cursor(cursor_style);

            container = match canvas_mode {
                CanvasMode::Inline => container.h(px(canvas_layout.viewport_h)),
                CanvasMode::Modal => container.flex_1().min_h(px(200.0)),
            };

            container
                .when(!is_dragging && canvas_mode == CanvasMode::Inline, |d| {
                    d.tooltip(tip(tooltip_text))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        ACTIVE_DRAG_KEY.store(state_key, Ordering::Relaxed);
                        update_view_state(state_key, |st| {
                            begin_canvas_drag_for_mode(
                                st,
                                canvas_mode,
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
                            let layout = compute_canvas_layout_for_mode(
                                canvas_mode,
                                (st.viewport_width, st.viewport_height),
                                (natural_w, natural_h),
                                st.zoom,
                                (st.scroll_x, st.scroll_y),
                            );
                            let local_x = (f32::from(ev.position.x) - st.viewport_origin_x)
                                .clamp(0.0, layout.viewport_w);
                            let local_y = (f32::from(ev.position.y) - st.viewport_origin_y)
                                .clamp(0.0, layout.viewport_h);
                            let next = compute_wheel_zoom(st.zoom, layout.fit_scale, dy);
                            apply_anchored_zoom_for_mode(
                                st,
                                canvas_mode,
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
                    // Inside the lightbox modal (no outer document scroller), plain vertical wheel
                    // pans the diagram vertically.
                    let vert = if canvas_mode == CanvasMode::Modal
                        && !ev.modifiers.shift
                        && dy.abs() > 0.01
                    {
                        -dy
                    } else {
                        0.0
                    };
                    if horiz.abs() > 0.01 || vert.abs() > 0.01 {
                        let mut consumed = false;
                        update_view_state(state_key, |st| {
                            if st.zoom.is_none() {
                                return;
                            }
                            st.pending_center_on_measure = false;
                            let layout = compute_canvas_layout_for_mode(
                                canvas_mode,
                                (st.viewport_width, st.viewport_height),
                                (natural_w, natural_h),
                                st.zoom,
                                (st.scroll_x, st.scroll_y),
                            );
                            if horiz.abs() > 0.01 && layout.max_scroll_x > 0.5 {
                                let next_x =
                                    (layout.scroll_x + horiz).clamp(0.0, layout.max_scroll_x);
                                if (next_x - st.scroll_x).abs() > 0.01 || ev.modifiers.shift {
                                    st.scroll_x = next_x;
                                    consumed = true;
                                }
                            }
                            if vert.abs() > 0.01 && layout.max_scroll_y > 0.5 {
                                let next_y =
                                    (layout.scroll_y + vert).clamp(0.0, layout.max_scroll_y);
                                if (next_y - st.scroll_y).abs() > 0.01 {
                                    st.scroll_y = next_y;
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
                // even when the pointer temporarily leaves the canvas bounds.
                .child(
                    gpui::canvas(
                        move |bounds, window, _cx| {
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            let w = f32::from(bounds.size.width);
                            let h = f32::from(bounds.size.height);
                            let height_matters = canvas_mode == CanvasMode::Modal;
                            if !pending_center
                                && (ox - prev_ox).abs() <= 0.5
                                && (oy - prev_oy).abs() <= 0.5
                                && (w - prev_w).abs() <= 1.0
                                && (!height_matters || (h - prev_h).abs() <= 1.0)
                            {
                                return;
                            }
                            let mut size_changed = false;
                            update_view_state(state_key, |st| {
                                st.viewport_origin_x = ox;
                                st.viewport_origin_y = oy;
                                st.last_natural_w = natural_w;
                                st.last_natural_h = natural_h;
                                let w_diff = w > 60.0 && (w - st.viewport_width).abs() > 1.0;
                                let h_diff = height_matters
                                    && h > 100.0
                                    && (h - st.viewport_height).abs() > 1.0;
                                if w_diff {
                                    st.viewport_width = w;
                                }
                                if h_diff {
                                    st.viewport_height = h;
                                }
                                if st.pending_center_on_measure && w > 60.0 && (!height_matters || h > 100.0) {
                                    st.pending_center_on_measure = false;
                                    let centered = compute_canvas_layout_for_mode(
                                        canvas_mode,
                                        (st.viewport_width, st.viewport_height),
                                        (natural_w, natural_h),
                                        st.zoom,
                                        (0.0, 0.0),
                                    );
                                    st.scroll_x = centered.max_scroll_x * 0.5;
                                    st.scroll_y = if st.pending_center_y {
                                        centered.max_scroll_y * 0.5
                                    } else {
                                        0.0
                                    };
                                    size_changed = true;
                                } else if w_diff || h_diff {
                                    let clamped = compute_canvas_layout_for_mode(
                                        canvas_mode,
                                        (st.viewport_width, st.viewport_height),
                                        (natural_w, natural_h),
                                        st.zoom,
                                        (st.scroll_x, st.scroll_y),
                                    );
                                    st.scroll_x = clamped.scroll_x;
                                    st.scroll_y = clamped.scroll_y;
                                    size_changed = true;
                                }
                            });
                            if size_changed {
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
                                    let left_held = ev.pressed_button == Some(MouseButton::Left);
                                    let mut changed = false;
                                    update_view_state(state_key, |st| {
                                        changed = update_canvas_drag_for_mode(
                                            st,
                                            canvas_mode,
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
                                        changed = finish_canvas_drag_for_mode(
                                            st,
                                            canvas_mode,
                                            natural_w,
                                            natural_h,
                                        );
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
                // Explicitly sized & positioned rasterized diagram (crisp viewport tile or overview)
                .child(diagram_element)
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
        _ => {
            let mono_font = cx.theme().mono_font_family.clone();
            let mut src_container = div()
                .w_full()
                .min_w_0()
                .bg(c(BG_INPUT))
                .px_3p5()
                .py_3()
                .flex()
                .flex_col()
                .gap_2();
            if canvas_mode == CanvasMode::Modal {
                src_container = src_container.flex_1().min_h_0().overflow_hidden();
            }
            let mut code_box = div()
                .id(SharedString::from(format!("{id_prefix}-src")))
                .w_full()
                .overflow_x_scroll()
                .font_family(mono_font)
                .text_size(text_caption())
                .line_height(px(19.0))
                .text_color(c(TEXT_PRIMARY));
            if canvas_mode == CanvasMode::Modal {
                code_box = code_box.flex_1().overflow_y_scroll();
            }
            src_container
                .child(code_box.child(trimmed.to_owned()))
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
                .into_any_element()
        }
    }
}

/// Renders an interactive Mermaid diagram card (with diagram/source toggle, crisp zoom,
/// lightbox expand, and copy) usable from any GPUI view (`AioApp`, `CodeView`, `VaultView`,
/// modals, etc.).
pub fn render_mermaid_card<V: 'static>(
    card_id: impl Into<SharedString>,
    source: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    let card_id: SharedString = card_id.into();
    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();
    let (render_key, outcome, evicted_images) = get_or_render(trimmed, mode, &svg_renderer);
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
    let has_lightbox = cx.try_global::<MermaidLightboxHost>().is_some();

    let (kind_label, natural_dims, render_error) = match &outcome {
        MermaidRenderOutcome::Ready(r) => (Some(r.kind_label), Some((r.width, r.height)), None),
        MermaidRenderOutcome::Failed(err) => (None, None, Some(err.clone())),
    };
    let showing_source = view_state.show_source || render_error.is_some();
    let (natural_w, natural_h) = natural_dims.unwrap_or((480.0, 240.0));
    let canvas_layout = compute_canvas_layout_for_mode(
        CanvasMode::Inline,
        (view_state.viewport_width, view_state.viewport_height),
        (natural_w, natural_h),
        view_state.zoom,
        (view_state.scroll_x, view_state.scroll_y),
    );

    let copy_text = trimmed.to_owned();
    let expand_source = trimmed.to_owned();
    let expand_zoom = view_state.zoom;
    let zoom_label = match view_state.zoom {
        None => "适应".to_owned(),
        Some(z) => format!("{}%", (z * 100.0).round() as i32),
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
                                        step_view_zoom_for_mode(
                                            state_key,
                                            CanvasMode::Inline,
                                            natural_w,
                                            natural_h,
                                            -1,
                                        );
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
                                            apply_anchored_zoom_for_mode(
                                                st,
                                                CanvasMode::Inline,
                                                natural_w,
                                                natural_h,
                                                next,
                                                None,
                                            );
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
                                        step_view_zoom_for_mode(
                                            state_key,
                                            CanvasMode::Inline,
                                            natural_w,
                                            natural_h,
                                            1,
                                        );
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Plus, 11.0).text_color(c(TEXT_SECONDARY))),
                            )
                        })
                        // Open full-size lightbox modal
                        .when(has_lightbox && render_error.is_none(), |bar| {
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-expand")))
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
                                    .tooltip(tip("弹窗放大查看"))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        open_mermaid_lightbox(
                                            expand_source.clone(),
                                            expand_zoom,
                                            cx,
                                        );
                                    }))
                                    .child(
                                        icon(IconName::Maximize2, 11.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("放大"),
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
        .child(render_mermaid_canvas(
            &id_prefix,
            CanvasMode::Inline,
            state_key,
            render_key,
            mode,
            trimmed,
            &outcome,
            showing_source,
            render_error,
            view_state,
            canvas_layout,
            natural_w,
            natural_h,
            &svg_renderer,
            cx,
        ))
        .into_any_element()
}

/// Renders the full-size Mermaid Lightbox modal body (`ActiveModal::MermaidPreview`).
pub fn render_mermaid_modal<V: 'static>(
    source: &str,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();
    let (render_key, outcome, evicted_images) = get_or_render(trimmed, mode, &svg_renderer);
    for img in evicted_images {
        cx.drop_image(img, None);
    }

    let id_prefix = SharedString::from(MODAL_CARD_ID);
    let state_key = modal_state_key();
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
    let canvas_layout = compute_canvas_layout_for_mode(
        CanvasMode::Modal,
        (view_state.viewport_width, view_state.viewport_height),
        (natural_w, natural_h),
        view_state.zoom,
        (view_state.scroll_x, view_state.scroll_y),
    );

    let copy_text = trimmed.to_owned();
    let zoom_label = match view_state.zoom {
        None => "适应".to_owned(),
        Some(z) => format!("{}%", (z * 100.0).round() as i32),
    };
    let dim_label = natural_dims.map(|(w, h)| format!("{} × {}", w.round() as i32, h.round() as i32));

    div()
        .id(id_prefix.clone())
        .size_full()
        .bg(c(BG_PANEL))
        .flex()
        .flex_col()
        .overflow_hidden()
        // Modal header bar
        .child(
            div()
                .h(px(46.0))
                .px_4()
                .flex_shrink_0()
                .bg(c(BG_CARD))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon(IconName::GitBranch, 14.5).text_color(c(ACCENT_BLUE)))
                        .child(
                            div()
                                .text_size(crate::theme::text_ui())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child("Mermaid 图表预览"),
                        )
                        .when_some(kind_label, |row, label| {
                            row.child(
                                div()
                                    .px_2()
                                    .py(px(1.5))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_SECONDARY))
                                    .child(label),
                            )
                        })
                        .when_some(dim_label, |row, dims| {
                            row.child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(dims),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .when(!showing_source, |bar| {
                            bar.child(
                                div()
                                    .id("mermaid-modal-zoom-out")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("缩小 (-)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        step_view_zoom_for_mode(
                                            state_key,
                                            CanvasMode::Modal,
                                            natural_w,
                                            natural_h,
                                            -1,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::Minus, 12.5).text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                            .child(
                                div()
                                    .id("mermaid-modal-zoom-reset")
                                    .h(px(26.0))
                                    .px_2()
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
                                    .text_size(text_caption())
                                    .text_color(if view_state.zoom.is_some() {
                                        c(ACCENT_BLUE)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    })
                                    .tooltip(tip(if view_state.zoom.is_some() {
                                        "恢复适应窗口 (0)"
                                    } else {
                                        "切换为 100% 原始比例"
                                    }))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        update_view_state(state_key, |st| {
                                            let next = match st.zoom {
                                                None => Some(1.0),
                                                Some(_) => None,
                                            };
                                            apply_anchored_zoom_for_mode(
                                                st,
                                                CanvasMode::Modal,
                                                natural_w,
                                                natural_h,
                                                next,
                                                None,
                                            );
                                        });
                                        cx.notify();
                                    }))
                                    .child(zoom_label),
                            )
                            .child(
                                div()
                                    .id("mermaid-modal-zoom-in")
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("放大 (+)"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        step_view_zoom_for_mode(
                                            state_key,
                                            CanvasMode::Modal,
                                            natural_w,
                                            natural_h,
                                            1,
                                        );
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(IconName::Plus, 12.5).text_color(c(TEXT_SECONDARY)),
                                    ),
                            )
                        })
                        .when(render_error.is_none(), |bar| {
                            bar.child(
                                div()
                                    .id("mermaid-modal-toggle-src")
                                    .h(px(26.0))
                                    .px_2p5()
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(BG_INPUT))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .text_size(text_caption())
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
                                            12.0,
                                        )
                                        .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(if view_state.show_source { "图表" } else { "源码" }),
                            )
                        })
                        .child(
                            div()
                                .id("mermaid-modal-copy")
                                .h(px(26.0))
                                .px_2p5()
                                .rounded(px(RADIUS_SM))
                                .bg(c(BG_INPUT))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .gap_1()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .text_size(text_caption())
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
                                        12.0,
                                    )
                                    .text_color(if is_copied {
                                        c(ACCENT_GREEN)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    }),
                                )
                                .child(if is_copied { "已复制" } else { "复制" }),
                        )
                        .child(div().w(px(1.0)).h(px(16.0)).mx_0p5().bg(c(BORDER_SUBTLE)))
                        .child(
                            div()
                                .id("mermaid-modal-close")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip("关闭 (Esc)"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    on_close(this, cx);
                                }))
                                .child(icon(IconName::X, 14.0).text_color(c(TEXT_SECONDARY))),
                        ),
                ),
        )
        // Full-height interactive diagram canvas
        .child(render_mermaid_canvas(
            &id_prefix,
            CanvasMode::Modal,
            state_key,
            render_key,
            mode,
            trimmed,
            &outcome,
            showing_source,
            render_error,
            view_state,
            canvas_layout,
            natural_w,
            natural_h,
            &svg_renderer,
            cx,
        ))
        // Subtle footer shortcut bar
        .child(
            div()
                .h(px(28.0))
                .px_4()
                .flex_shrink_0()
                .bg(c(BG_CARD))
                .border_t_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_center()
                .justify_between()
                .text_size(text_micro())
                .text_color(c(TEXT_MUTED))
                .child("按住左键拖拽或滚轮平移 · Ctrl+滚轮 / +/- 缩放（矢量高清） · 双击或 0 恢复适应")
                .child("Esc 关闭"),
        )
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

    #[test]
    fn parses_and_crops_svg_viewbox_preserving_namespaces_and_stripping_old_bounds() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" id="m1" width="1200" height="8000" viewBox="-20 -10 1240 8020" style="max-width:1200px;"><g><text>节点</text></g></svg>"#;
        let vb = parse_svg_viewbox(svg, 1200.0, 8000.0);
        assert_eq!(vb, (-20.0, -10.0, 1240.0, 8020.0));

        let cropped = build_cropped_svg(svg, (100.0, 3200.0, 1000.0, 1600.0), 1000.0, 1600.0)
            .expect("cropped svg");
        assert!(cropped.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(cropped.contains("xmlns:xlink=\"http://www.w3.org/1999/xlink\""));
        assert!(cropped.contains("id=\"m1\""));
        assert!(cropped.contains("width=\"1000.00\" height=\"1600.00\""));
        assert!(cropped.contains("viewBox=\"100.000 3200.000 1000.000 1600.000\""));
        assert!(cropped.contains("preserveAspectRatio=\"none\""));
        assert!(!cropped.contains("style=\"max-width"));
        assert!(cropped.contains("<g><text>节点</text></g></svg>"));
    }

    #[test]
    fn giant_mindmap_viewport_tile_stays_within_texture_budget_and_covers_pan_overscan() {
        // Giant 1200x8000 Mindmap inside a 1280x800 modal viewport at 100% zoom, scrolled to center.
        let layout = compute_canvas_layout_for_mode(
            CanvasMode::Modal,
            (1280.0, 800.0),
            (1200.0, 8000.0),
            Some(1.0),
            (0.0, 3600.0),
        );
        assert_eq!(layout.viewport_w, 1280.0);
        assert_eq!(layout.viewport_h, 800.0);
        assert!(layout.max_scroll_y > 7000.0);

        let (tx, ty, tw, th) =
            compute_tile_rect(&layout, MAX_TILE_LOGICAL_EDGE_PX).expect("tile rect");
        assert!(tw <= MAX_TILE_LOGICAL_EDGE_PX);
        assert!(th <= MAX_TILE_LOGICAL_EDGE_PX);
        // Overscan extends above and below the visible [3586..4386] slice so small drags reuse the tile.
        assert!(ty < 3400.0, "expected top overscan, got ty={ty}");
        assert!(ty + th > 4500.0, "expected bottom overscan, got bottom={}", ty + th);
        assert_eq!(tx, 0.0);
        assert_eq!(tw, 1200.0);

        // Simulated small pan by +120px still fits cleanly inside the same tile without re-rasterization.
        let panned = compute_canvas_layout_for_mode(
            CanvasMode::Modal,
            (1280.0, 800.0),
            (1200.0, 8000.0),
            Some(1.0),
            (0.0, 3720.0),
        );
        let vis_y0 = (-panned.img_top).clamp(0.0, panned.display_h);
        let vis_y1 = (panned.viewport_h - panned.img_top).clamp(0.0, panned.display_h);
        assert!(ty <= vis_y0 + 0.5 && ty + th >= vis_y1 - 0.5);
    }

    #[test]
    fn modal_layout_uses_full_measured_height_and_supports_500_percent_zoom() {
        let fit = compute_canvas_layout_for_mode(
            CanvasMode::Modal,
            (1400.0, 860.0),
            (1200.0, 8000.0),
            None,
            (0.0, 0.0),
        );
        assert_eq!(fit.viewport_h, 860.0);
        assert!((fit.fit_scale - (832.0 / 8000.0)).abs() < 1e-3);

        let zoomed = compute_canvas_layout_for_mode(
            CanvasMode::Modal,
            (1400.0, 860.0),
            (800.0, 400.0),
            Some(5.0),
            (0.0, 0.0),
        );
        assert_eq!(zoomed.display_w, 4000.0);
        assert_eq!(zoomed.display_h, 2000.0);
        assert!(zoomed.max_scroll_x > 2500.0);
        assert!(zoomed.max_scroll_y > 1100.0);
    }
}
