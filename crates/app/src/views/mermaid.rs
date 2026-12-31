//! Native pure-Rust Mermaid diagram renderer and GPUI card component.
//!
//! Uses `mermaid-rs-renderer` for parsing/layout/SVG generation and GPUI's built-in
//! `SvgRenderer` (which loads system fonts including CJK fallbacks) for HiDPI rasterization.

use std::collections::{HashMap, HashSet, VecDeque};
use std::collections::hash_map::DefaultHasher;
use std::hash::Hasher as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use aio_workbench::UiThemeMode;
use gpui::{
    AnyElement, App, AsyncApp, ClipboardEntry, ClipboardItem, Context, CursorStyle, DispatchPhase,
    FontWeight, Global, Image, ImageFormat, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, ParentElement, Render, RenderImage,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, StyledImage as _, SvgRenderer,
    Window, div, prelude::FluentBuilder as _, px,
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

const MAX_RENDER_CACHE_ENTRIES: usize = 48;
const MAX_RENDER_CACHE_BYTES: usize = 96 * 1024 * 1024;
/// Minimum diagrams kept resident regardless of byte budget so multiple large diagrams visible
/// simultaneously in a single Markdown reply can never evict each other into a reload bounce loop.
const MIN_RESIDENT_RENDER_ENTRIES: usize = 12;
const MAX_TILE_CACHE_ENTRIES: usize = 8;
const MAX_TILE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MIN_RESIDENT_TILE_ENTRIES: usize = 2;
const MAX_VIEW_STATE_ENTRIES: usize = 256;
/// Maximum concurrent background Mermaid/SVG compile + rasterize jobs so documents containing
/// dozens of diagrams never saturate CPU cores or starve the GPUI UI thread.
const MAX_CONCURRENT_RENDER_JOBS: usize = 2;
/// Maximum concurrent crisp zoom-tile rasterizations (only used for Modal / explicitly zoomed cards).
const MAX_CONCURRENT_TILE_JOBS: usize = 1;
/// Hysteresis viewport margins (px) for lazy diagram compilation and offscreen GPU texture culling.
/// Enter margin triggers background compilation just before a card scrolls into view; larger leave
/// margin prevents flicker while scrolling near the edge.
const VIEWPORT_ENTER_OVERSCAN_PX: f32 = 360.0;
const VIEWPORT_LEAVE_OVERSCAN_PX: f32 = 760.0;
const PLACEHOLDER_INLINE_HEIGHT_PX: f32 = 180.0;
/// Overview bitmap caps: keeps Fit cards Retina-sharp (~2.0M physical px = <= 8 MiB RGBA)
/// without allocating 50-64 MiB textures per large sequence diagram; zoomed crispness is handled
/// on demand by `TILE_CACHE`.
const MAX_OVERVIEW_EDGE_PX: f32 = 2048.0;
const MAX_OVERVIEW_PIXELS: f32 = 2_000_000.0;
/// `gpui::SvgRenderer::render_single_frame` internally multiplies the passed scale by 2.0
/// (`SMOOTH_SVG_SCALE_FACTOR`). Accounting for it avoids 4x (16x area) double-rasterization.
const GPUI_SVG_INTERNAL_SCALE: f32 = 2.0;
/// Maximum logical CSS edge and physical pixel budget (`~18 MiB` RGBA) for a crisp viewport tile.
const MAX_TILE_LOGICAL_EDGE_PX: f32 = 1920.0;
const MAX_TILE_PIXELS: f32 = 4_500_000.0;
/// Re-rasterize the visible SVG sub-viewport whenever the cached overview bitmap drops below
/// 1.5 physical pixels per displayed CSS pixel (only when zoomed or inside the Lightbox modal).
const CRISP_TILE_DPR_THRESHOLD: f32 = 1.5;
/// Debounce rapid wheel scrolling / zoom stepping into one background crisp tile rasterization.
const TILE_DEBOUNCE_MS: u64 = 90;
/// Generous SVG coordinate padding around the cropped `viewBox` when culling offscreen `<text>`.
const SVG_TEXT_CULL_MARGIN_X: f32 = 600.0;
const SVG_TEXT_CULL_MARGIN_Y: f32 = 400.0;
const FIT_MAX_HEIGHT_PX: f32 = 640.0;
/// Maximum physical edge length (px) when rasterizing an SVG for "Copy as Image".
const MAX_COPY_IMAGE_EDGE_PX: f32 = 2400.0;
/// Maximum physical pixel area when rasterizing an SVG for "Copy as Image" (~16 MiB RGBA).
const MAX_COPY_IMAGE_PIXELS: f32 = 4_000_000.0;
/// Minimum target longest edge (px) so small vector icons paste clearly into chat/docs.
const MIN_COPY_ICON_TARGET_EDGE_PX: f32 = 320.0;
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

const AIO_MERMAID_FONT_FAMILY: &str = "Inter, \"Microsoft YaHei\", \"PingFang SC\", \"Noto Sans CJK SC\", \"Segoe UI\", \"WenQuanYi Micro Hei\", \"DejaVu Sans\", sans-serif";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorDiagramSourceKind {
    Mermaid,
    Svg,
}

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

type MermaidLightboxOpener =
    Arc<dyn Fn(VectorDiagramSourceKind, String, Option<f32>, Option<bool>, &mut App) + Send + Sync>;

/// Global hook registered once by `AioApp` so any Mermaid or SVG card (Agent timeline, Inspector,
/// Code Workbench preview, Wiki, Todo/Skill modals) can open the full-size lightbox modal.
struct MermaidLightboxHost {
    open: MermaidLightboxOpener,
}

impl Global for MermaidLightboxHost {}

pub fn register_mermaid_lightbox_host(
    open: impl Fn(VectorDiagramSourceKind, String, Option<f32>, Option<bool>, &mut App)
        + Send
        + Sync
        + 'static,
    cx: &mut App,
) {
    cx.set_global(MermaidLightboxHost {
        open: Arc::new(open),
    });
}

pub fn open_vector_lightbox(
    kind: VectorDiagramSourceKind,
    source: String,
    initial_zoom: Option<f32>,
    svg_light_canvas: Option<bool>,
    cx: &mut App,
) {
    let opener = cx
        .try_global::<MermaidLightboxHost>()
        .map(|h| h.open.clone());
    if let Some(open) = opener {
        open(kind, source, initial_zoom, svg_light_canvas, cx);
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
    /// Normalized diagram UV bounds (`0.0..=1.0`) so cached tiles project smoothly
    /// across drag/zoom transitions while the next crisp tile renders in the background.
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    image: Arc<RenderImage>,
}

#[derive(Default)]
struct TileJobState {
    seq: u64,
    running: bool,
    requested_scale_bucket: u32,
    requested_rect: (f32, f32, f32, f32),
}

#[derive(Clone)]
enum MermaidRenderOutcome {
    /// Offscreen or awaiting initial viewport measurement (no background job or GPU texture).
    Deferred,
    Loading,
    Ready(RenderedMermaid),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RenderCacheKey {
    kind: VectorDiagramSourceKind,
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
    /// Whether `gpui::canvas` prepaint has measured this card at least once.
    ever_measured: bool,
    /// Whether this card currently intersects the window viewport (with hysteresis overscan).
    is_near_viewport: bool,
    /// Preserved inline canvas height so offscreen culled cards never cause scroll jumps.
    last_inline_height: f32,
    /// When set on modal open for large diagrams, centers initial pan once real bounds arrive.
    pending_center_on_measure: bool,
    pending_center_y: bool,
    /// Optional canvas surface override for raw SVG (`Some(true)` = light, `Some(false)` = dark).
    svg_light_canvas: Option<bool>,
    /// Active left-button press/drag session on the canvas.
    drag: Option<MermaidDragState>,
    copied_until: Option<Instant>,
    copied_as_image: bool,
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
        MermaidRenderOutcome::Deferred | MermaidRenderOutcome::Loading => 64,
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
            || (self.total_bytes > MAX_RENDER_CACHE_BYTES
                && self.entries.len() > MIN_RESIDENT_RENDER_ENTRIES)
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
            || (self.total_bytes > MAX_TILE_CACHE_BYTES
                && self.entries.len() > MIN_RESIDENT_TILE_ENTRIES)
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

type AsyncNotifyFn = Box<dyn FnOnce(&mut AsyncApp) + Send>;

struct RenderWaiter {
    state_key: u64,
    always_visible: bool,
    notify: AsyncNotifyFn,
}

struct PendingRenderJob {
    key: RenderCacheKey,
    kind: VectorDiagramSourceKind,
    code: String,
    mode: UiThemeMode,
    renderer: SvgRenderer,
    waiters: Vec<RenderWaiter>,
}

/// Bounded-concurrency background render scheduler for Mermaid & SVG diagrams.
/// Caps active rasterization threads at `MAX_CONCURRENT_RENDER_JOBS`, prioritizes the most
/// recently visible cards (LIFO), coalesces duplicate keys across cards, supersedes stale
/// pending edits on the same card, and drops jobs whose cards scrolled offscreen before starting.
#[derive(Default)]
struct RenderScheduler {
    active_count: usize,
    in_flight: HashSet<RenderCacheKey>,
    pending: VecDeque<PendingRenderJob>,
    running_waiters: HashMap<RenderCacheKey, Vec<AsyncNotifyFn>>,
}

impl RenderScheduler {
    fn enqueue(&mut self, job: PendingRenderJob) -> bool {
        let key = job.key;
        if self.in_flight.contains(&key) {
            if let Some(pos) = self.pending.iter().position(|p| p.key == key) {
                let mut existing = self.pending.remove(pos).unwrap();
                for waiter in job.waiters {
                    existing
                        .waiters
                        .retain(|w| w.state_key != waiter.state_key);
                    existing.waiters.push(waiter);
                }
                self.pending.push_front(existing);
            } else {
                let entry = self.running_waiters.entry(key).or_default();
                for waiter in job.waiters {
                    entry.push(waiter.notify);
                }
            }
            return false;
        }

        // Supersede any unstarted pending jobs previously queued for the same card(s)
        // (e.g. rapid typing in live Markdown split preview).
        let incoming_states: Vec<u64> = job.waiters.iter().map(|w| w.state_key).collect();
        let mut idx = 0;
        while idx < self.pending.len() {
            let became_empty = {
                let pending_job = &mut self.pending[idx];
                pending_job
                    .waiters
                    .retain(|w| !incoming_states.contains(&w.state_key));
                pending_job.waiters.is_empty()
            };
            if became_empty {
                let removed = self.pending.remove(idx).unwrap();
                self.in_flight.remove(&removed.key);
            } else {
                idx += 1;
            }
        }

        self.in_flight.insert(key);
        self.pending.push_front(job);
        if self.active_count < MAX_CONCURRENT_RENDER_JOBS {
            self.active_count += 1;
            true
        } else {
            false
        }
    }

    fn pop_next_candidate(&mut self) -> Option<PendingRenderJob> {
        match self.pending.pop_front() {
            Some(job) => Some(job),
            None => {
                self.active_count = self.active_count.saturating_sub(1);
                None
            }
        }
    }

    fn cancel_unstarted(&mut self, key: RenderCacheKey) {
        self.in_flight.remove(&key);
        self.running_waiters.remove(&key);
    }

    fn finish_job(&mut self, key: RenderCacheKey) -> Vec<AsyncNotifyFn> {
        self.in_flight.remove(&key);
        self.running_waiters.remove(&key).unwrap_or_default()
    }
}

static RENDER_CACHE: LazyLock<Mutex<BoundedMermaidCache>> =
    LazyLock::new(|| Mutex::new(BoundedMermaidCache::default()));

static RENDER_SCHEDULER: LazyLock<Mutex<RenderScheduler>> =
    LazyLock::new(|| Mutex::new(RenderScheduler::default()));

static TILE_CACHE: LazyLock<Mutex<BoundedTileCache>> =
    LazyLock::new(|| Mutex::new(BoundedTileCache::default()));

static TILE_JOBS: LazyLock<Mutex<HashMap<TileCacheKey, TileJobState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

static ACTIVE_TILE_JOBS: AtomicUsize = AtomicUsize::new(0);

static VIEW_STATES: LazyLock<Mutex<BoundedViewStates>> =
    LazyLock::new(|| Mutex::new(BoundedViewStates::default()));

/// Fast-path guard for window-level drag listeners (`0` = no active Mermaid drag).
static ACTIVE_DRAG_KEY: AtomicU64 = AtomicU64::new(0);

fn compute_viewport_visibility(
    was_visible: bool,
    origin_y: f32,
    height: f32,
    viewport_h: f32,
) -> bool {
    if !origin_y.is_finite()
        || !height.is_finite()
        || !viewport_h.is_finite()
        || viewport_h < 1.0
    {
        return true;
    }
    let overscan = if was_visible {
        VIEWPORT_LEAVE_OVERSCAN_PX
    } else {
        VIEWPORT_ENTER_OVERSCAN_PX
    };
    let bottom = origin_y + height.max(0.0);
    bottom >= -overscan && origin_y <= viewport_h + overscan
}

fn is_state_near_viewport(state_key: u64) -> bool {
    VIEW_STATES
        .lock()
        .map(|s| {
            let st = s.get(state_key);
            st.is_near_viewport || st.drag.is_some()
        })
        .unwrap_or(true)
}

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

fn mermaid_overview_raster_scale(width: f32, height: f32) -> f32 {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let max_logical_edge = MAX_OVERVIEW_EDGE_PX / GPUI_SVG_INTERNAL_SCALE;
    let edge_scale = max_logical_edge / w.max(h);
    let max_logical_area =
        MAX_OVERVIEW_PIXELS / (GPUI_SVG_INTERNAL_SCALE * GPUI_SVG_INTERNAL_SCALE);
    let area_scale = (max_logical_area / (w * h)).sqrt();
    edge_scale.min(area_scale).clamp(0.15, 1.0)
}

fn mermaid_tile_raster_scale(css_w: f32, css_h: f32) -> f32 {
    let w = css_w.max(1.0);
    let h = css_h.max(1.0);
    let edge_scale = MAX_TILE_LOGICAL_EDGE_PX / w.max(h);
    let max_logical_area = MAX_TILE_PIXELS / (GPUI_SVG_INTERNAL_SCALE * GPUI_SVG_INTERNAL_SCALE);
    let area_scale = (max_logical_area / (w * h)).sqrt();
    edge_scale.min(area_scale).clamp(0.25, 1.0)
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
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'/' {
            i += 1;
            continue;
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
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b'=' {
            // Valueless attribute (e.g. `data-flag 中文="1"`): `i > name_start` already advanced
            // to the next UTF-8 char boundary, so never blindly do `i += 1` on a non-ASCII byte.
            if i == name_start {
                let ch_len = attrs[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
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

/// Computes the effective full-viewport `viewBox` corresponding to SVG's default
/// `preserveAspectRatio="xMidYMid meet"` letterboxing so crisp sub-viewport tiles match
/// the overview aspect ratio pixel-for-pixel even when `width`/`height` and `viewBox` disagree.
fn effective_meet_viewbox(
    vb: (f32, f32, f32, f32),
    width: f32,
    height: f32,
) -> (f32, f32, f32, f32) {
    let (vx, vy, vw, vh) = vb;
    let w = width.max(1.0);
    let h = height.max(1.0);
    let scale = (w / vw.max(1e-3)).min(h / vh.max(1e-3));
    if !scale.is_finite() || scale <= 0.0 {
        return vb;
    }
    let eff_vw = w / scale;
    let eff_vh = h / scale;
    let eff_vx = vx - (eff_vw - vw) * 0.5;
    let eff_vy = vy - (eff_vh - vh) * 0.5;
    (eff_vx, eff_vy, eff_vw, eff_vh)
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
    out.push('>');
    cull_offscreen_svg_text(&svg[open_end + 1..], sub_vb, &mut out);
    Some(out)
}

fn starts_with_svg_tag(rest: &str, tag: &str) -> bool {
    rest.starts_with(tag)
        && rest
            .as_bytes()
            .get(tag.len())
            .is_some_and(|&b| b == b'>' || b == b'/' || b.is_ascii_whitespace())
}

/// Conservatively strips top-level untransformed `<text x="..." y="...">...</text>` nodes whose
/// coordinates lie far outside `sub_vb`. `usvg` spends ~90% of CPU time shaping `<text>` glyphs,
/// so culling offscreen labels speeds up giant Mindmap / Flowchart viewport tiles by 5x–15x while
/// never touching `<text>` inside transformed `<g transform="...">`, `<defs>`, `<symbol>`, or
/// nested `<svg>` groups.
fn cull_offscreen_svg_text(body: &str, sub_vb: (f32, f32, f32, f32), out: &mut String) {
    let (vx, vy, vw, vh) = sub_vb;
    let keep_x0 = vx - SVG_TEXT_CULL_MARGIN_X;
    let keep_x1 = vx + vw + SVG_TEXT_CULL_MARGIN_X;
    let keep_y0 = vy - SVG_TEXT_CULL_MARGIN_Y;
    let keep_y1 = vy + vh + SVG_TEXT_CULL_MARGIN_Y;

    let bytes = body.as_bytes();
    let len = bytes.len();
    let mut cursor = 0usize;
    let mut flush_from = 0usize;
    let mut preserve_stack: Vec<(&'static str, bool)> = Vec::new();
    let mut preserve_depth = 0usize;

    while cursor < len {
        let Some(rel_lt) = body[cursor..].find('<') else {
            break;
        };
        let tag_start = cursor + rel_lt;
        let rest = &body[tag_start..];

        // Track closing tags for preserved containers (`</g>`, `</defs>`, `</symbol>`, `</svg>`).
        if let Some((close_name, close_len)) = [
            ("</g", "g"),
            ("</defs", "defs"),
            ("</symbol", "symbol"),
            ("</svg", "svg"),
        ]
        .into_iter()
        .find_map(|(prefix, name)| {
            (rest.starts_with(prefix)
                && rest
                    .as_bytes()
                    .get(prefix.len())
                    .is_some_and(|&b| b == b'>' || b.is_ascii_whitespace()))
            .then_some((name, prefix.len()))
        }) {
            if let Some(pos) = preserve_stack.iter().rposition(|(n, _)| *n == close_name) {
                let (_, incremented) = preserve_stack.remove(pos);
                if incremented {
                    preserve_depth = preserve_depth.saturating_sub(1);
                }
            }
            cursor = tag_start + close_len;
            continue;
        }

        // Track opening `<g>`, `<defs>`, `<symbol>`, and nested `<svg>` containers.
        if let Some((open_name, prefix_len, always_preserve)) = [
            ("<g", "g", false),
            ("<defs", "defs", true),
            ("<symbol", "symbol", true),
            ("<svg", "svg", true),
        ]
        .into_iter()
        .find_map(|(prefix, name, always)| {
            starts_with_svg_tag(rest, prefix).then_some((name, prefix.len(), always))
        }) && let Some(rel_gt) = rest.find('>')
        {
            let tag_end = tag_start + rel_gt;
            let self_closing = tag_end > tag_start && bytes[tag_end - 1] == b'/';
            if !self_closing {
                let attrs = &body[tag_start + prefix_len..tag_end];
                let should_preserve =
                    always_preserve || extract_svg_attr_value(attrs, "transform").is_some();
                preserve_stack.push((open_name, should_preserve));
                if should_preserve {
                    preserve_depth += 1;
                }
            }
            cursor = tag_end + 1;
            continue;
        }

        // Cull untransformed `<text x="..." y="...">...</text>` (and self-closing `<text .../>`)
        // far outside `sub_vb`.
        if preserve_depth == 0
            && starts_with_svg_tag(rest, "<text")
            && let Some(rel_gt) = rest.find('>')
        {
            let tag_end = tag_start + rel_gt;
            let self_closing = tag_end > tag_start && bytes[tag_end - 1] == b'/';
            let block_end = if self_closing {
                Some(tag_end + 1)
            } else {
                rest[rel_gt + 1..]
                    .find("</text>")
                    .map(|rel_close| tag_end + 1 + rel_close + "</text>".len())
            };
            if let Some(block_end) = block_end {
                let attrs_end = if self_closing {
                    rel_gt.saturating_sub(1)
                } else {
                    rel_gt
                };
                let attrs = &rest[5..attrs_end];
                let should_cull = extract_svg_attr_value(attrs, "transform").is_none()
                    && extract_svg_attr_value(attrs, "x")
                        .and_then(|s| s.trim().parse::<f32>().ok())
                        .filter(|v| v.is_finite())
                        .zip(
                            extract_svg_attr_value(attrs, "y")
                                .and_then(|s| s.trim().parse::<f32>().ok())
                                .filter(|v| v.is_finite()),
                        )
                        .is_some_and(|(x, y)| {
                            x < keep_x0 || x > keep_x1 || y < keep_y0 || y > keep_y1
                        });
                if should_cull {
                    out.push_str(&body[flush_from..tag_start]);
                    flush_from = block_end;
                }
                cursor = block_end;
                continue;
            }
        }

        cursor = tag_start + 1;
    }

    if flush_from < len {
        out.push_str(&body[flush_from..]);
    }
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
    let tile_x0 = tile.u0 * layout.display_w;
    let tile_y0 = tile.v0 * layout.display_h;
    let tile_x1 = tile.u1 * layout.display_w;
    let tile_y1 = tile.v1 * layout.display_h;
    tile_x0 <= vis_x0 + 0.5
        && tile_y0 <= vis_y0 + 0.5
        && tile_x1 >= vis_x1 - 0.5
        && tile_y1 >= vis_y1 - 0.5
}

fn tile_rects_close(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
    (a.0 - b.0).abs() <= 2.0
        && (a.1 - b.1).abs() <= 2.0
        && (a.2 - b.2).abs() <= 2.0
        && (a.3 - b.3).abs() <= 2.0
}

fn needs_crisp_viewport_tile(rendered: &RenderedMermaid, layout: &MermaidCanvasLayout) -> bool {
    let size = rendered.image.size(0);
    let px_w = u32::from(size.width) as f32;
    let px_h = u32::from(size.height) as f32;
    let dpr_x = px_w / layout.display_w.max(1.0);
    let dpr_y = px_h / layout.display_h.max(1.0);
    dpr_x.min(dpr_y) < CRISP_TILE_DPR_THRESHOLD
}

/// Non-blocking viewport tile lookup + debounced background SVG rasterizer.
/// Only runs for `CanvasMode::Modal` or explicitly zoomed inline cards so scrolling through
/// unzoomed inline previews never locks `TILE_CACHE` or allocates 18 MiB zoom tiles.
#[allow(clippy::too_many_arguments)]
fn resolve_viewport_tile_async<V: 'static>(
    state_key: u64,
    render_key: RenderCacheKey,
    rendered: &RenderedMermaid,
    layout: &MermaidCanvasLayout,
    allow_crisp_tile: bool,
    is_dragging: bool,
    svg_renderer: &SvgRenderer,
    cx: &mut Context<V>,
) -> (Option<CachedViewportTile>, bool) {
    if !allow_crisp_tile || !needs_crisp_viewport_tile(rendered, layout) {
        return (None, false);
    }
    let scale_bucket = tile_scale_bucket(layout.display_w, rendered.width);
    let tile_key = TileCacheKey {
        state_key,
        render_key,
    };

    let cached_tile = TILE_CACHE
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(&tile_key));

    if let Some(ref hit) = cached_tile
        && tile_covers_visible_viewport(hit, layout, scale_bucket)
    {
        return (cached_tile, true);
    }

    // Never rasterize SVG mid-drag: keep 120fps panning using the cached tile + overview,
    // and render the fresh crisp tile immediately on pointer release.
    if is_dragging {
        return (cached_tile, false);
    }

    let Some(target_rect) = compute_tile_rect(layout, MAX_TILE_LOGICAL_EDGE_PX) else {
        return (cached_tile, false);
    };
    let (css_x, css_y, css_w, css_h) = target_rect;

    let schedule_seq = {
        let Ok(mut jobs) = TILE_JOBS.lock() else {
            return (cached_tile, false);
        };
        let job = jobs.entry(tile_key).or_default();
        if job.requested_scale_bucket == scale_bucket
            && tile_rects_close(job.requested_rect, target_rect)
        {
            return (cached_tile, false);
        }
        job.seq = job.seq.wrapping_add(1);
        let seq = job.seq;
        job.requested_scale_bucket = scale_bucket;
        job.requested_rect = target_rect;
        if job.running {
            // The in-flight job will observe `job.seq != my_seq` on completion and notify
            // so the latest viewport gets picked up without running duplicate jobs in parallel.
            return (cached_tile, false);
        }
        seq
    };

    let debounce = if cached_tile.is_some() {
        Duration::from_millis(TILE_DEBOUNCE_MS)
    } else {
        Duration::ZERO
    };
    let svg = rendered.svg.clone();
    let viewbox = rendered.viewbox;
    let display_w = layout.display_w.max(1.0);
    let display_h = layout.display_h.max(1.0);
    let u0 = (css_x / display_w).clamp(0.0, 1.0);
    let v0 = (css_y / display_h).clamp(0.0, 1.0);
    let u1 = ((css_x + css_w) / display_w).clamp(u0, 1.0);
    let v1 = ((css_y + css_h) / display_h).clamp(v0, 1.0);
    let renderer = svg_renderer.clone();

    cx.spawn(async move |this, cx| {
        if !debounce.is_zero() {
            cx.background_executor().timer(debounce).await;
        }
        // Claim execution slot atomically and respect `MAX_CONCURRENT_TILE_JOBS`.
        let claimed = TILE_JOBS
            .lock()
            .ok()
            .is_some_and(|mut jobs| {
                let Some(job) = jobs.get_mut(&tile_key) else {
                    return false;
                };
                if job.seq != schedule_seq || job.running {
                    return false;
                }
                let prev = ACTIVE_TILE_JOBS
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                        (cur < MAX_CONCURRENT_TILE_JOBS).then_some(cur + 1)
                    });
                if prev.is_err() {
                    // Another tile is currently rendering; reset requested bucket so next paint retries.
                    job.requested_scale_bucket = 0;
                    return false;
                }
                job.running = true;
                true
            });
        if !claimed {
            return;
        }

        let (vb_x, vb_y, vb_w, vb_h) = viewbox;
        let sub_vb = (
            vb_x + u0 * vb_w,
            vb_y + v0 * vb_h,
            (u1 - u0) * vb_w,
            (v1 - v0) * vb_h,
        );
        let tile_raster_scale = mermaid_tile_raster_scale(css_w, css_h);

        let rendered_image = cx
            .background_executor()
            .spawn(async move {
                let cropped = build_cropped_svg(&svg, sub_vb, css_w, css_h)?;
                renderer
                    .render_single_frame(cropped.as_bytes(), tile_raster_scale)
                    .ok()
            })
            .await;

        ACTIVE_TILE_JOBS.fetch_sub(1, Ordering::AcqRel);

        let still_active = if let Ok(mut jobs) = TILE_JOBS.lock()
            && let Some(job) = jobs.get_mut(&tile_key)
        {
            job.running = false;
            if job.seq != schedule_seq {
                // Force next render to re-schedule the newer viewport position.
                job.requested_scale_bucket = 0;
            }
            true
        } else {
            false
        };

        let mut images_to_drop = Vec::new();
        if let Some(image) = rendered_image {
            if still_active && this.upgrade().is_some() {
                let tile = CachedViewportTile {
                    scale_bucket,
                    u0,
                    v0,
                    u1,
                    v1,
                    image,
                };
                if let Ok(mut cache) = TILE_CACHE.lock() {
                    images_to_drop.extend(cache.insert(tile_key, tile));
                }
            } else {
                // Modal/view was closed while rendering; drop the orphaned tile texture cleanly.
                images_to_drop.push(image);
            }
        }

        if !images_to_drop.is_empty() {
            cx.update(|cx| {
                for img in images_to_drop {
                    cx.drop_image(img, None);
                }
            });
        }
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();

    (cached_tile, false)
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

fn parse_svg_length_px(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let (num_str, factor) = if let Some(v) = s.strip_suffix("px") {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix("pt") {
        (v, 96.0 / 72.0)
    } else if let Some(v) = s.strip_suffix("in") {
        (v, 96.0)
    } else if let Some(v) = s.strip_suffix("cm") {
        (v, 96.0 / 2.54)
    } else if let Some(v) = s.strip_suffix("mm") {
        (v, 96.0 / 25.4)
    } else {
        (s, 1.0)
    };
    let val = num_str.trim().parse::<f32>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val * factor)
}

fn parse_explicit_svg_viewbox(attrs: &str) -> Option<(f32, f32, f32, f32)> {
    let val = extract_svg_attr_value(attrs, "viewBox")?;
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
        Some((nums[0], nums[1], nums[2], nums[3]))
    } else {
        None
    }
}

/// Validates and normalizes raw SVG markup so `usvg` always has a valid `xmlns`, concrete pixel
/// dimensions, and `viewBox` (even when AI-generated or icon SVGs omit `xmlns` or `width`/`height`).
pub fn prepare_raw_svg(raw: &str) -> Result<CompiledMermaidSvg, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SVG 内容为空".to_owned());
    }
    let Some(svg_start) = trimmed.find("<svg") else {
        return Err("未找到有效的 <svg> 根节点".to_owned());
    };
    let Some(open_rel_end) = trimmed[svg_start..].find('>') else {
        return Err("<svg> 起始标签未闭合".to_owned());
    };
    let open_end = svg_start + open_rel_end;
    let raw_attrs = &trimmed[svg_start + 4..open_end];

    let explicit_vb = parse_explicit_svg_viewbox(raw_attrs);
    let explicit_w = extract_svg_attr_value(raw_attrs, "width").and_then(parse_svg_length_px);
    let explicit_h = extract_svg_attr_value(raw_attrs, "height").and_then(parse_svg_length_px);

    let (width, height) = match (explicit_w, explicit_h, explicit_vb) {
        (Some(w), Some(h), _) => (w, h),
        (Some(w), None, Some((_, _, vw, vh))) => (w, (w * vh / vw).max(1.0)),
        (None, Some(h), Some((_, _, vw, vh))) => ((h * vw / vh).max(1.0), h),
        (None, None, Some((_, _, vw, vh))) => (vw, vh),
        (Some(w), None, None) => (w, w),
        (None, Some(h), None) => (h, h),
        (None, None, None) => (480.0, 240.0),
    };
    let (vx, vy, vw, vh) = explicit_vb.unwrap_or((0.0, 0.0, width, height));
    let has_xmlns = extract_svg_attr_value(raw_attrs, "xmlns").is_some();
    let needs_rewrite = !has_xmlns
        || explicit_w.is_none()
        || explicit_h.is_none()
        || explicit_vb.is_none();

    let svg = if needs_rewrite {
        let mut preserved = String::with_capacity(raw_attrs.len() + 64);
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
            if name.eq_ignore_ascii_case("width")
                || name.eq_ignore_ascii_case("height")
                || name.eq_ignore_ascii_case("viewbox")
            {
                continue;
            }
            preserved.push(' ');
            preserved.push_str(name);
            preserved.push('=');
            preserved.push_str(&raw_attrs[val_start..i]);
        }

        let mut out = String::with_capacity(trimmed.len() + 128);
        out.push_str(&trimmed[..svg_start]);
        out.push_str("<svg");
        if !has_xmlns {
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
        }
        out.push_str(&preserved);
        out.push_str(&format!(
            " width=\"{width:.2}\" height=\"{height:.2}\" viewBox=\"{vx:.3} {vy:.3} {vw:.3} {vh:.3}\""
        ));
        out.push_str(&trimmed[open_end..]);
        out
    } else {
        trimmed.to_owned()
    };

    Ok(CompiledMermaidSvg {
        svg,
        width,
        height,
        kind_label: "矢量图",
    })
}

fn compile_and_rasterize_overview(
    kind: VectorDiagramSourceKind,
    code: &str,
    mode: UiThemeMode,
    svg_renderer: &SvgRenderer,
) -> MermaidRenderOutcome {
    let compiled = match kind {
        VectorDiagramSourceKind::Mermaid => compile_mermaid_svg(code, mode),
        VectorDiagramSourceKind::Svg => prepare_raw_svg(code),
    };
    match compiled {
        Ok(compiled) => {
            let raster_scale = mermaid_overview_raster_scale(compiled.width, compiled.height);
            let raw_vb = parse_svg_viewbox(&compiled.svg, compiled.width, compiled.height);
            let viewbox = effective_meet_viewbox(raw_vb, compiled.width, compiled.height);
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
    }
}

fn get_cached_render(
    kind: VectorDiagramSourceKind,
    code: &str,
    mode: UiThemeMode,
) -> (RenderCacheKey, Option<MermaidRenderOutcome>) {
    // Raw SVG does not depend on dark/light Mermaid themes, so share one cache entry across themes.
    let is_light = match kind {
        VectorDiagramSourceKind::Mermaid => mode == UiThemeMode::Light,
        VectorDiagramSourceKind::Svg => false,
    };
    let key = RenderCacheKey {
        kind,
        code_hash: hash_value(&code),
        code_len: code.len(),
        is_light,
    };
    let hit = RENDER_CACHE
        .lock()
        .ok()
        .and_then(|mut cache| cache.get(&key));
    (key, hit)
}

/// Returns the cached diagram immediately; ALL cache misses compile and rasterize off the UI
/// thread through `RENDER_SCHEDULER` (bounded to `MAX_CONCURRENT_RENDER_JOBS = 2`) so opening or
/// scrolling documents with dozens of Mermaid/SVG blocks never freezes the UI thread.
fn get_or_render_async<V: 'static>(
    kind: VectorDiagramSourceKind,
    code: &str,
    mode: UiThemeMode,
    state_key: u64,
    always_visible: bool,
    svg_renderer: &SvgRenderer,
    cx: &mut Context<V>,
) -> (RenderCacheKey, MermaidRenderOutcome) {
    let (key, hit) = get_cached_render(kind, code, mode);
    if let Some(outcome) = hit {
        return (key, outcome);
    }

    let weak = cx.entity().downgrade();
    let notify: AsyncNotifyFn = Box::new(move |cx: &mut AsyncApp| {
        let _ = weak.update(cx, |_, cx| cx.notify());
    });
    let job = PendingRenderJob {
        key,
        kind,
        code: code.to_owned(),
        mode,
        renderer: svg_renderer.clone(),
        waiters: vec![RenderWaiter {
            state_key,
            always_visible,
            notify,
        }],
    };

    let should_spawn = RENDER_SCHEDULER
        .lock()
        .ok()
        .is_some_and(|mut sched| sched.enqueue(job));

    if should_spawn {
        cx.spawn(async move |_this, cx| {
            loop {
                let next_job = RENDER_SCHEDULER
                    .lock()
                    .ok()
                    .and_then(|mut sched| sched.pop_next_candidate());
                let Some(job) = next_job else {
                    break;
                };

                // Skip unstarted jobs whose cards have all scrolled offscreen before execution.
                let still_needed = job
                    .waiters
                    .iter()
                    .any(|w| w.always_visible || is_state_near_viewport(w.state_key));
                if !still_needed {
                    if let Ok(mut sched) = RENDER_SCHEDULER.lock() {
                        sched.cancel_unstarted(job.key);
                    }
                    continue;
                }

                let job_key = job.key;
                let job_kind = job.kind;
                let job_code = job.code;
                let job_mode = job.mode;
                let job_renderer = job.renderer;

                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        compile_and_rasterize_overview(job_kind, &job_code, job_mode, &job_renderer)
                    })
                    .await;

                let evicted = RENDER_CACHE
                    .lock()
                    .ok()
                    .map(|mut cache| cache.insert(job_key, outcome))
                    .unwrap_or_default();

                let extra_waiters = RENDER_SCHEDULER
                    .lock()
                    .ok()
                    .map(|mut sched| sched.finish_job(job_key))
                    .unwrap_or_default();

                if !evicted.is_empty() {
                    cx.update(|cx| {
                        for img in evicted {
                            cx.drop_image(img, None);
                        }
                    });
                }

                for waiter in job.waiters {
                    (waiter.notify)(cx);
                }
                for notify_fn in extra_waiters {
                    notify_fn(cx);
                }
            }
        })
        .detach();
    }

    (key, MermaidRenderOutcome::Loading)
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

/// Resets lightbox modal view state for a freshly opened Mermaid or SVG diagram.
/// Large diagrams (such as tall Mindmaps) open immediately at crisp `100%` centered on the
/// diagram instead of tiny unreadable slivers. Never blocks the UI thread.
pub fn prepare_mermaid_modal(
    kind: VectorDiagramSourceKind,
    source: &str,
    initial_zoom: Option<f32>,
    svg_light_canvas: Option<bool>,
    cx: &mut App,
) {
    let state_key = modal_state_key();
    clear_active_drag_key(state_key);
    if let Ok(mut jobs) = TILE_JOBS.lock() {
        jobs.retain(|k, _| k.state_key != state_key);
    }
    let evicted = TILE_CACHE
        .lock()
        .map(|mut cache| cache.remove_state(state_key))
        .unwrap_or_default();
    for img in evicted {
        cx.drop_image(img, None);
    }

    let trimmed = source.trim();
    let mode = active_theme_mode();
    let (_, cached) = get_cached_render(kind, trimmed, mode);

    let (natural_w, natural_h, is_mindmap) = match cached {
        Some(MermaidRenderOutcome::Ready(r)) => (r.width, r.height, r.kind_label == "思维导图"),
        _ => (480.0, 240.0, false),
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
        st.copied_as_image = false;
        st.svg_light_canvas = svg_light_canvas;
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

/// Releases transient drag, job, and GPU tile resources when the lightbox modal closes.
pub fn close_mermaid_modal(cx: &mut App) {
    let state_key = modal_state_key();
    clear_active_drag_key(state_key);
    update_view_state(state_key, |st| {
        st.drag = None;
    });
    if let Ok(mut jobs) = TILE_JOBS.lock() {
        jobs.retain(|k, _| k.state_key != state_key);
    }
    let evicted = TILE_CACHE
        .lock()
        .map(|mut cache| cache.remove_state(state_key))
        .unwrap_or_default();
    for img in evicted {
        cx.drop_image(img, None);
    }
}

/// Dedicated GPUI view entity for the Mermaid / SVG Lightbox modal so dragging, wheel panning, and
/// zooming ONLY repaint this lightweight modal instead of the entire `AioApp` window tree.
pub struct MermaidModalView {
    kind: VectorDiagramSourceKind,
    source: String,
    on_close: Arc<dyn Fn(&mut App) + Send + Sync>,
}

impl MermaidModalView {
    pub fn new(
        kind: VectorDiagramSourceKind,
        source: String,
        on_close: impl Fn(&mut App) + Send + Sync + 'static,
    ) -> Self {
        Self {
            kind,
            source,
            on_close: Arc::new(on_close),
        }
    }

    pub fn step_zoom(&mut self, direction: i8, cx: &mut Context<Self>) {
        step_modal_zoom(direction);
        cx.notify();
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        reset_modal_zoom();
        cx.notify();
    }
}

impl Render for MermaidModalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let close_cb = self.on_close.clone();
        render_vector_modal(self.kind, &self.source, move |_, cx| (close_cb)(cx), cx)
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

fn resolve_canvas_is_light(
    kind: VectorDiagramSourceKind,
    mode: UiThemeMode,
    svg_light_canvas: Option<bool>,
) -> bool {
    match kind {
        VectorDiagramSourceKind::Mermaid => mode == UiThemeMode::Light,
        VectorDiagramSourceKind::Svg => svg_light_canvas.unwrap_or(mode == UiThemeMode::Light),
    }
}

/// Computes the `scale_factor` passed to `gpui::SvgRenderer::render_single_frame` for copying
/// an SVG as a crisp PNG image (accounting for GPUI's internal `2.0` raster scale).
fn compute_copy_image_raster_scale(natural_w: f32, natural_h: f32) -> f32 {
    let nw = natural_w.max(1.0);
    let nh = natural_h.max(1.0);
    let max_dim = nw.max(nh);
    let desired_px_scale = if max_dim < 160.0 {
        (MIN_COPY_ICON_TARGET_EDGE_PX / max_dim).clamp(2.0, 4.0)
    } else {
        2.0
    };
    let edge_cap = MAX_COPY_IMAGE_EDGE_PX / max_dim;
    let area_cap = (MAX_COPY_IMAGE_PIXELS / (nw * nh)).sqrt();
    let effective_px_scale = desired_px_scale.min(edge_cap).min(area_cap).clamp(0.25, 4.0);
    (effective_px_scale / GPUI_SVG_INTERNAL_SCALE).max(0.125)
}

/// Converts GPUI `RenderImage`'s straight BGRA8 bytes into straight RGBA8 composited onto
/// `bg_rgb` so copied PNGs match the visible light/dark canvas (WYSIWYG) and stay legible when
/// pasted into dark/light chat apps, Word, or PowerPoint.
fn bgra_to_composited_rgba(
    bgra: &[u8],
    width: u32,
    height: u32,
    bg_rgb: (u8, u8, u8),
) -> Option<Vec<u8>> {
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if bgra.len() != expected || width == 0 || height == 0 {
        return None;
    }
    let (bg_r, bg_g, bg_b) = bg_rgb;
    let mut rgba = Vec::with_capacity(expected);
    for px in bgra.as_chunks::<4>().0 {
        let b = px[0] as u16;
        let g = px[1] as u16;
        let r = px[2] as u16;
        let a = px[3] as u16;
        let inv_a = 255 - a;
        let out_r = ((r * a + bg_r as u16 * inv_a + 127) / 255) as u8;
        let out_g = ((g * a + bg_g as u16 * inv_a + 127) / 255) as u8;
        let out_b = ((b * a + bg_b as u16 * inv_a + 127) / 255) as u8;
        rgba.extend_from_slice(&[out_r, out_g, out_b, 255]);
    }
    Some(rgba)
}

fn encode_rgba_to_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder as _;
    use image::codecs::png::PngEncoder;

    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|err| format!("PNG 编码失败: {err}"))?;
    Ok(png_bytes)
}

struct RasterizedCopyImage {
    png_bytes: Vec<u8>,
    width: u32,
    height: u32,
    rgba_pixels: Vec<u8>,
    bg_rgb: (u8, u8, u8),
}

fn rasterize_svg_for_clipboard(
    svg_source: &str,
    canvas_is_light: bool,
    svg_renderer: &SvgRenderer,
) -> Result<RasterizedCopyImage, String> {
    let compiled = prepare_raw_svg(svg_source)?;
    let raster_scale = compute_copy_image_raster_scale(compiled.width, compiled.height);
    let rendered = svg_renderer
        .render_single_frame(compiled.svg.as_bytes(), raster_scale)
        .map_err(|err| format!("SVG 光栅化失败: {err}"))?;
    let size = rendered.size(0);
    let width = u32::try_from(size.width.0).unwrap_or(0);
    let height = u32::try_from(size.height.0).unwrap_or(0);
    let bgra = rendered
        .as_bytes(0)
        .ok_or_else(|| "SVG 渲染帧为空".to_owned())?;
    let bg_rgb = if canvas_is_light {
        (0xFF, 0xFF, 0xFF)
    } else {
        (0x16, 0x18, 0x1D)
    };
    let rgba_pixels = bgra_to_composited_rgba(bgra, width, height, bg_rgb)
        .ok_or_else(|| format!("SVG 像素缓冲无效 ({width}x{height})"))?;
    let png_bytes = encode_rgba_to_png(&rgba_pixels, width, height)?;
    Ok(RasterizedCopyImage {
        png_bytes,
        width,
        height,
        rgba_pixels,
        bg_rgb,
    })
}

fn spawn_copy_svg_as_image<V: 'static>(
    state_key: u64,
    svg_source: String,
    canvas_is_light: bool,
    svg_renderer: SvgRenderer,
    cx: &mut Context<V>,
) {
    cx.spawn(async move |this, cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let img = rasterize_svg_for_clipboard(&svg_source, canvas_is_light, &svg_renderer)?;
                let wrote_native = aio_platform::file_share::try_copy_png_image_to_native_clipboard(
                    &img.png_bytes,
                    img.width,
                    img.height,
                    &img.rgba_pixels,
                    img.bg_rgb,
                )
                .map_err(|err| format!("写入剪贴板失败: {err}"))?;
                Ok::<_, String>((wrote_native, img.png_bytes))
            })
            .await;

        let Ok((wrote_native, png_bytes)) = result else {
            if let Err(err) = result {
                tracing::warn!(%err, "failed to copy SVG as image");
            }
            return;
        };

        let _ = this.update(cx, |_, cx| {
            if !wrote_native {
                cx.write_to_clipboard(ClipboardItem {
                    entries: vec![ClipboardEntry::Image(Image::from_bytes(
                        ImageFormat::Png,
                        png_bytes,
                    ))],
                });
            }
            update_view_state(state_key, |st| {
                st.copied_until = Some(Instant::now() + Duration::from_secs(2));
                st.copied_as_image = true;
            });
            cx.notify();
        });

        cx.background_executor()
            .timer(Duration::from_secs(2))
            .await;
        let _ = this.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

/// Lightweight bounds/visibility probe attached to `Deferred` / `Loading` placeholders so cards
/// compile lazily only once they approach the viewport, and never lock `VIEW_STATES` while far offscreen.
fn render_visibility_probe_canvas<V: 'static>(
    state_key: u64,
    canvas_mode: CanvasMode,
    view_state: MermaidViewState,
    cx: &mut Context<V>,
) -> AnyElement {
    let prev_ever_measured = view_state.ever_measured;
    let prev_near_vp = view_state.is_near_viewport;
    let prev_w = view_state.viewport_width;
    let prev_h = view_state.viewport_height;
    let weak_for_probe = cx.entity().downgrade();

    gpui::canvas(
        move |bounds, window, _cx| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            let win_h = f32::from(window.viewport_size().height);
            let near_vp = if canvas_mode == CanvasMode::Modal {
                true
            } else {
                compute_viewport_visibility(prev_near_vp, oy, h, win_h)
            };

            // Fast-path: card was already measured offscreen and is still offscreen — zero locks!
            if prev_ever_measured && !prev_near_vp && !near_vp {
                return;
            }

            let visibility_changed = !prev_ever_measured || near_vp != prev_near_vp;
            let w_changed = w > 60.0 && (w - prev_w).abs() > 1.0;
            let h_changed =
                canvas_mode == CanvasMode::Modal && h > 100.0 && (h - prev_h).abs() > 1.0;
            if !visibility_changed && !w_changed && !h_changed {
                return;
            }

            update_view_state(state_key, |st| {
                st.ever_measured = true;
                st.is_near_viewport = near_vp;
                if near_vp {
                    st.viewport_origin_x = ox;
                    st.viewport_origin_y = oy;
                }
                if w_changed {
                    st.viewport_width = w;
                }
                if h_changed {
                    st.viewport_height = h;
                }
            });

            // Only trigger re-render if card entered/left visibility (never spam notify when
            // transitioning from unmeasured -> offscreen).
            let should_notify =
                (visibility_changed && (near_vp || prev_near_vp)) || (near_vp && (w_changed || h_changed));
            if should_notify {
                let weak = weak_for_probe.clone();
                window.on_next_frame(move |_, cx| {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                });
            }
        },
        |_bounds, _, _window, _cx| {},
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_mermaid_canvas<V: 'static>(
    id_prefix: &SharedString,
    kind: VectorDiagramSourceKind,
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
    let canvas_is_light = resolve_canvas_is_light(kind, mode, view_state.svg_light_canvas);
    let diagram_surface_bg = if canvas_is_light {
        gpui::rgb(0xF8FAFC)
    } else {
        gpui::rgb(0x16181D)
    };

    match (outcome, showing_source) {
        (MermaidRenderOutcome::Deferred, false) => {
            let placeholder_h = if view_state.last_inline_height >= MIN_VIEWPORT_H_PX {
                view_state.last_inline_height
            } else {
                PLACEHOLDER_INLINE_HEIGHT_PX
            };
            let mut deferred = div()
                .relative()
                .w_full()
                .min_w_0()
                .bg(diagram_surface_bg)
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .text_size(text_caption())
                .text_color(c(TEXT_MUTED))
                .child(render_visibility_probe_canvas(
                    state_key,
                    canvas_mode,
                    view_state,
                    cx,
                ))
                .child(icon(IconName::GitBranch, 13.0).text_color(c(TEXT_MUTED)))
                .child("滚动至可见区域时自动渲染图表");
            deferred = match canvas_mode {
                CanvasMode::Inline => deferred.h(px(placeholder_h)),
                CanvasMode::Modal => deferred.flex_1().min_h(px(200.0)),
            };
            deferred.into_any_element()
        }
        (MermaidRenderOutcome::Loading, false) => {
            let placeholder_h = if view_state.last_inline_height >= MIN_VIEWPORT_H_PX {
                view_state.last_inline_height
            } else {
                PLACEHOLDER_INLINE_HEIGHT_PX
            };
            let mut loading = div()
                .relative()
                .w_full()
                .min_w_0()
                .bg(diagram_surface_bg)
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .text_size(text_caption())
                .text_color(c(TEXT_MUTED))
                .child(render_visibility_probe_canvas(
                    state_key,
                    canvas_mode,
                    view_state,
                    cx,
                ))
                .child(icon(IconName::GitBranch, 13.0).text_color(c(ACCENT_BLUE)))
                .child("正在后台渲染图表…");
            loading = match canvas_mode {
                CanvasMode::Inline => loading.h(px(placeholder_h)),
                CanvasMode::Modal => loading.flex_1().min_h(px(200.0)),
            };
            loading.into_any_element()
        }
        (MermaidRenderOutcome::Ready(rendered), false) => {
            let is_dragging = view_state.drag.is_some();
            let allow_crisp_tile = canvas_mode == CanvasMode::Modal || view_state.zoom.is_some();
            let (crisp_tile, tile_exact_cover) = resolve_viewport_tile_async(
                state_key,
                render_key,
                rendered,
                &canvas_layout,
                allow_crisp_tile,
                is_dragging,
                svg_renderer,
                cx,
            );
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
            let prev_ever_measured = view_state.ever_measured;
            let prev_near_vp = view_state.is_near_viewport;
            let prev_inline_h = view_state.last_inline_height;
            let rendered_inline_h = canvas_layout.viewport_h;
            let pending_center = view_state.pending_center_on_measure;

            // When an exact-cover crisp tile is ready, paint it alone for razor-sharp output.
            // During active drag/zoom or while a fresh tile renders in the background, paint the
            // overview underneath plus the projected cached tile on top for instant 120fps motion.
            let overview_layer = (!tile_exact_cover).then(|| {
                gpui::img(rendered.image.clone())
                    .absolute()
                    .left(px(canvas_layout.img_left.round()))
                    .top(px(canvas_layout.img_top.round()))
                    .w(px(canvas_layout.display_w))
                    .h(px(canvas_layout.display_h))
                    .object_fit(ObjectFit::Contain)
            });
            let tile_layer = crisp_tile.and_then(|tile| {
                let tile_w = (tile.u1 - tile.u0) * canvas_layout.display_w;
                let tile_h = (tile.v1 - tile.v0) * canvas_layout.display_h;
                if tile_w < 1.0 || tile_h < 1.0 {
                    return None;
                }
                let tile_left = canvas_layout.img_left + tile.u0 * canvas_layout.display_w;
                let tile_top = canvas_layout.img_top + tile.v0 * canvas_layout.display_h;
                Some(
                    gpui::img(tile.image)
                        .absolute()
                        .left(px(tile_left.round()))
                        .top(px(tile_top.round()))
                        .w(px(tile_w))
                        .h(px(tile_h))
                        .object_fit(ObjectFit::Fill),
                )
            });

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
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |_, _, _, cx| {
                        if ACTIVE_DRAG_KEY.load(Ordering::Relaxed) != state_key {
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
                            cx.notify();
                        }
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
                // Bounds + visibility probe; window-level drag tracking is registered ONLY while
                // this card is actively being dragged so idle diagrams register 0 global listeners.
                .child(
                    gpui::canvas(
                        move |bounds, window, _cx| {
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            let w = f32::from(bounds.size.width);
                            let h = f32::from(bounds.size.height);
                            let win_h = f32::from(window.viewport_size().height);
                            let height_matters = canvas_mode == CanvasMode::Modal;
                            let near_vp = if canvas_mode == CanvasMode::Modal || is_dragging {
                                true
                            } else {
                                compute_viewport_visibility(prev_near_vp, oy, h, win_h)
                            };
                            let visibility_changed = !prev_ever_measured || near_vp != prev_near_vp;
                            let inline_h_changed = canvas_mode == CanvasMode::Inline
                                && (rendered_inline_h - prev_inline_h).abs() > 1.0;

                            if !pending_center
                                && !visibility_changed
                                && !inline_h_changed
                                && (ox - prev_ox).abs() <= 0.5
                                && (oy - prev_oy).abs() <= 0.5
                                && (w - prev_w).abs() <= 1.0
                                && (!height_matters || (h - prev_h).abs() <= 1.0)
                            {
                                return;
                            }
                            let mut size_changed = false;
                            update_view_state(state_key, |st| {
                                st.ever_measured = true;
                                st.is_near_viewport = near_vp;
                                if canvas_mode == CanvasMode::Inline {
                                    st.last_inline_height = rendered_inline_h;
                                }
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
                            let should_notify = size_changed
                                || (canvas_mode == CanvasMode::Inline && !near_vp && (prev_near_vp || !prev_ever_measured));
                            if should_notify {
                                let weak = weak_for_probe.clone();
                                window.on_next_frame(move |_, cx| {
                                    let _ = weak.update(cx, |_, cx| cx.notify());
                                });
                            }
                        },
                        move |_bounds, _, window, _cx| {
                            if !is_dragging {
                                return;
                            }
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
                .when_some(overview_layer, |d, img| d.child(img))
                .when_some(tile_layer, |d, img| d.child(img))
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
    render_vector_card(
        VectorDiagramSourceKind::Mermaid,
        CanvasMode::Inline,
        true,
        card_id,
        source,
        cx,
    )
}

/// Renders an interactive inline SVG vector card (with 浅底/深底 canvas toggle, crisp zoom,
/// lightbox expand, diagram/source toggle, and copy) for Markdown/Timeline ```` ```svg ```` blocks.
pub fn render_svg_card<V: 'static>(
    card_id: impl Into<SharedString>,
    source: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    render_vector_card(
        VectorDiagramSourceKind::Svg,
        CanvasMode::Inline,
        true,
        card_id,
        source,
        cx,
    )
}

/// Renders a full-height interactive SVG preview pane for `.svg` files in Code Workbench
/// (`Preview` / `Split`) and Inspector Preview (with zoom, 2D pan, 浅底/深底 toggle, and lightbox).
pub fn render_svg_preview_pane<V: 'static>(
    pane_id: impl Into<SharedString>,
    source: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    render_vector_card(
        VectorDiagramSourceKind::Svg,
        CanvasMode::Modal,
        false,
        pane_id,
        source,
        cx,
    )
}

fn render_vector_card<V: 'static>(
    kind: VectorDiagramSourceKind,
    canvas_mode: CanvasMode,
    allow_source_toggle: bool,
    card_id: impl Into<SharedString>,
    source: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    let card_id: SharedString = card_id.into();
    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();

    // Key view state by stable `card_id` so live edits / streaming updates preserve zoom & pan
    // instead of thrashing `VIEW_STATES`.
    let state_key = normalize_state_key(hash_value(&card_id.as_ref()));
    let view_state = read_view_state(state_key);
    let always_visible = canvas_mode == CanvasMode::Modal;
    let is_actively_visible = always_visible
        || view_state.drag.is_some()
        || (view_state.ever_measured && view_state.is_near_viewport);

    // Viewport-gated lazy rendering + offscreen paint culling:
    // - Actively visible cards (or Modal panes) hit cache or enqueue on the bounded 2-worker pool.
    // - Unmeasured inline cards perform a zero-cost cache read only (no compile until prepaint
    //   confirms the card is within `VIEWPORT_ENTER_OVERSCAN_PX` of the screen).
    // - Offscreen inline cards skip cache touch, compilation, and GPU texture painting altogether,
    //   preserving their measured height to guarantee zero scroll jumps and zero cache thrashing.
    let (render_key, outcome) = if is_actively_visible {
        get_or_render_async(
            kind,
            trimmed,
            mode,
            state_key,
            always_visible,
            &svg_renderer,
            cx,
        )
    } else if !view_state.ever_measured {
        let (key, hit) = get_cached_render(kind, trimmed, mode);
        (key, hit.unwrap_or(MermaidRenderOutcome::Deferred))
    } else {
        let is_light = match kind {
            VectorDiagramSourceKind::Mermaid => mode == UiThemeMode::Light,
            VectorDiagramSourceKind::Svg => false,
        };
        let key = RenderCacheKey {
            kind,
            code_hash: 0,
            code_len: trimmed.len(),
            is_light,
        };
        (key, MermaidRenderOutcome::Deferred)
    };

    let is_copied = view_state
        .copied_until
        .is_some_and(|until| Instant::now() < until);
    let has_lightbox = cx.try_global::<MermaidLightboxHost>().is_some();
    let canvas_is_light = resolve_canvas_is_light(kind, mode, view_state.svg_light_canvas);

    let (kind_label, natural_dims, render_error) = match &outcome {
        MermaidRenderOutcome::Deferred | MermaidRenderOutcome::Loading => (None, None, None),
        MermaidRenderOutcome::Ready(r) => (Some(r.kind_label), Some((r.width, r.height)), None),
        MermaidRenderOutcome::Failed(err) => (None, None, Some(err.clone())),
    };
    let showing_source = (allow_source_toggle && view_state.show_source) || render_error.is_some();
    let (natural_w, natural_h) = natural_dims.unwrap_or((480.0, 240.0));
    let canvas_layout = compute_canvas_layout_for_mode(
        canvas_mode,
        (view_state.viewport_width, view_state.viewport_height),
        (natural_w, natural_h),
        view_state.zoom,
        (view_state.scroll_x, view_state.scroll_y),
    );

    let copy_text = trimmed.to_owned();
    let expand_source = trimmed.to_owned();
    let expand_zoom = view_state.zoom;
    let expand_svg_light = view_state.svg_light_canvas;
    let zoom_label = match view_state.zoom {
        None => "适应".to_owned(),
        Some(z) => format!("{}%", (z * 100.0).round() as i32),
    };
    let copy_as_image = kind == VectorDiagramSourceKind::Svg && !showing_source;
    let (brand_icon, brand_name, src_tooltip, copy_tooltip, copy_idle_label) = match kind {
        VectorDiagramSourceKind::Mermaid => (
            IconName::GitBranch,
            "Mermaid",
            "查看 Mermaid 源码",
            "复制 Mermaid 源码",
            "复制",
        ),
        VectorDiagramSourceKind::Svg if copy_as_image => (
            IconName::Image,
            "SVG",
            "查看 SVG 源码",
            "复制为高清 PNG 图片到剪贴板（可直接粘贴到微信、文档、PPT 等）",
            "复制图片",
        ),
        VectorDiagramSourceKind::Svg => (
            IconName::Image,
            "SVG",
            "查看 SVG 源码",
            "复制 SVG 源码",
            "复制源码",
        ),
    };
    let copy_done_label = if view_state.copied_as_image {
        "已复制图片"
    } else {
        "已复制"
    };
    let copy_svg_renderer = svg_renderer.clone();
    let dim_label = (kind == VectorDiagramSourceKind::Svg)
        .then(|| natural_dims.map(|(w, h)| format!("{} × {}", w.round() as i32, h.round() as i32)))
        .flatten();

    let id_prefix = card_id.clone();

    let mut root = div()
        .id(card_id.clone())
        .w_full()
        .min_w_0()
        .bg(c(BG_PANEL))
        .overflow_hidden()
        .flex()
        .flex_col();

    root = match canvas_mode {
        CanvasMode::Inline => root
            .my_1()
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(c(BORDER_SUBTLE)),
        CanvasMode::Modal => root.flex_1().h_full().min_h_0(),
    };

    root
        // Header toolbar
        .child(
            div()
                .h(px(32.0))
                .px_3()
                .flex_shrink_0()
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
                        .child(icon(brand_icon, 12.5).text_color(c(ACCENT_BLUE)))
                        .child(
                            div()
                                .text_size(text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(brand_name),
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
                        .when_some(dim_label, |row, dims| {
                            row.child(
                                div()
                                    .text_size(text_micro())
                                    .text_color(c(TEXT_MUTED))
                                    .child(dims),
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
                                            canvas_mode,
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
                                        "恢复适应视图"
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
                                                canvas_mode,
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
                                            canvas_mode,
                                            natural_w,
                                            natural_h,
                                            1,
                                        );
                                        cx.notify();
                                    }))
                                    .child(icon(IconName::Plus, 11.0).text_color(c(TEXT_SECONDARY))),
                            )
                        })
                        // Light / Dark canvas backdrop toggle for raw transparent SVGs
                        .when(kind == VectorDiagramSourceKind::Svg && !showing_source, |bar| {
                            bar.child(
                                div()
                                    .id(SharedString::from(format!("{id_prefix}-bg-toggle")))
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
                                    .tooltip(tip(if canvas_is_light {
                                        "切换深色画布背景"
                                    } else {
                                        "切换浅色画布背景（适合深色线条透明 SVG）"
                                    }))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        update_view_state(state_key, |st| {
                                            st.svg_light_canvas = Some(!canvas_is_light);
                                        });
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(
                                            if canvas_is_light {
                                                IconName::Moon
                                            } else {
                                                IconName::Sun
                                            },
                                            11.0,
                                        )
                                        .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(if canvas_is_light { "深底" } else { "浅底" }),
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
                                    .on_click(move |_, _, cx| {
                                        open_vector_lightbox(
                                            kind,
                                            expand_source.clone(),
                                            expand_zoom,
                                            expand_svg_light,
                                            cx,
                                        );
                                    })
                                    .child(
                                        icon(IconName::Maximize2, 11.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("放大"),
                            )
                        })
                        // Diagram / Source toggle (when diagram succeeded)
                        .when(allow_source_toggle && render_error.is_none(), |bar| {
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
                                        src_tooltip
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
                        // Copy button (SVG diagram mode copies rasterized PNG image; source/Mermaid copies text)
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
                                .tooltip(tip(copy_tooltip))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if copy_as_image {
                                        spawn_copy_svg_as_image(
                                            state_key,
                                            copy_text.clone(),
                                            canvas_is_light,
                                            copy_svg_renderer.clone(),
                                            cx,
                                        );
                                        return;
                                    }
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    update_view_state(state_key, |st| {
                                        st.copied_until =
                                            Some(Instant::now() + Duration::from_secs(2));
                                        st.copied_as_image = false;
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
                                .child(if is_copied {
                                    copy_done_label
                                } else {
                                    copy_idle_label
                                }),
                        ),
                ),
        )
        // Body: rendered diagram or source fallback
        .child(render_mermaid_canvas(
            &id_prefix,
            kind,
            canvas_mode,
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

/// Renders the full-size Mermaid / SVG Lightbox modal body (`ActiveModal::MermaidPreview`).
fn render_vector_modal<V: 'static>(
    kind: VectorDiagramSourceKind,
    source: &str,
    on_close: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let trimmed = source.trim();
    let mode = active_theme_mode();
    let svg_renderer = cx.svg_renderer();
    let id_prefix = SharedString::from(MODAL_CARD_ID);
    let state_key = modal_state_key();
    let (render_key, outcome) =
        get_or_render_async(kind, trimmed, mode, state_key, true, &svg_renderer, cx);

    let view_state = read_view_state(state_key);
    let is_copied = view_state
        .copied_until
        .is_some_and(|until| Instant::now() < until);
    let canvas_is_light = resolve_canvas_is_light(kind, mode, view_state.svg_light_canvas);

    let (kind_label, natural_dims, render_error) = match &outcome {
        MermaidRenderOutcome::Deferred | MermaidRenderOutcome::Loading => (None, None, None),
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
    let copy_as_image = kind == VectorDiagramSourceKind::Svg && !showing_source;
    let (brand_icon, modal_title, src_tooltip, copy_tooltip, copy_idle_label) = match kind {
        VectorDiagramSourceKind::Mermaid => (
            IconName::GitBranch,
            "Mermaid 图表预览",
            "查看 Mermaid 源码",
            "复制 Mermaid 源码",
            "复制",
        ),
        VectorDiagramSourceKind::Svg if copy_as_image => (
            IconName::Image,
            "SVG 矢量图预览",
            "查看 SVG 源码",
            "复制为高清 PNG 图片到剪贴板（可直接粘贴到微信、文档、PPT 等）",
            "复制图片",
        ),
        VectorDiagramSourceKind::Svg => (
            IconName::Image,
            "SVG 矢量图预览",
            "查看 SVG 源码",
            "复制 SVG 源码",
            "复制源码",
        ),
    };
    let copy_done_label = if view_state.copied_as_image {
        "已复制图片"
    } else {
        "已复制"
    };
    let copy_svg_renderer = svg_renderer.clone();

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
                        .child(icon(brand_icon, 14.5).text_color(c(ACCENT_BLUE)))
                        .child(
                            div()
                                .text_size(crate::theme::text_ui())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .child(modal_title),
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
                        .when(kind == VectorDiagramSourceKind::Svg && !showing_source, |bar| {
                            bar.child(
                                div()
                                    .id("mermaid-modal-bg-toggle")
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
                                    .tooltip(tip(if canvas_is_light {
                                        "切换深色画布背景"
                                    } else {
                                        "切换浅色画布背景（适合深色线条透明 SVG）"
                                    }))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        update_view_state(state_key, |st| {
                                            st.svg_light_canvas = Some(!canvas_is_light);
                                        });
                                        cx.notify();
                                    }))
                                    .child(
                                        icon(
                                            if canvas_is_light {
                                                IconName::Moon
                                            } else {
                                                IconName::Sun
                                            },
                                            12.0,
                                        )
                                        .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child(if canvas_is_light { "深底" } else { "浅底" }),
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
                                        src_tooltip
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
                                .tooltip(tip(copy_tooltip))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    if copy_as_image {
                                        spawn_copy_svg_as_image(
                                            state_key,
                                            copy_text.clone(),
                                            canvas_is_light,
                                            copy_svg_renderer.clone(),
                                            cx,
                                        );
                                        return;
                                    }
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_text.clone(),
                                    ));
                                    update_view_state(state_key, |st| {
                                        st.copied_until =
                                            Some(Instant::now() + Duration::from_secs(2));
                                        st.copied_as_image = false;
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
                                .child(if is_copied {
                                    copy_done_label
                                } else {
                                    copy_idle_label
                                }),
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
            kind,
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
        // Normal diagram stays at full 1.0 (2x Retina via GPUI internal scale).
        assert!((mermaid_overview_raster_scale(800.0, 300.0) - 1.0).abs() < 1e-4);
        // Large square sequence diagram (2000x2000) is bounded by pixel area (~10 MiB max),
        // preventing multiple visible diagrams in one message from thrashing RENDER_CACHE.
        let seq_scale = mermaid_overview_raster_scale(2000.0, 2000.0);
        let seq_phys_px = (2000.0 * seq_scale * GPUI_SVG_INTERNAL_SCALE).powi(2);
        assert!(
            seq_phys_px <= MAX_OVERVIEW_PIXELS + 10_000.0,
            "overview pixels should stay bounded, got {seq_phys_px}"
        );
        // Giant 1200x8000 Mindmap stays bounded by edge cap and never drops below 0.15 floor.
        let mindmap_scale = mermaid_overview_raster_scale(1200.0, 8000.0);
        assert!((0.15..=0.20).contains(&mindmap_scale));

        // Crisp viewport tile keeps normal modal slice at 1.0 (full 2x Retina) and caps 1920x1920 area.
        assert!((mermaid_tile_raster_scale(1200.0, 800.0) - 1.0).abs() < 1e-4);
        let big_tile_scale = mermaid_tile_raster_scale(1920.0, 1920.0);
        let big_tile_px = (1920.0 * big_tile_scale * GPUI_SVG_INTERNAL_SCALE).powi(2);
        assert!(big_tile_px <= MAX_TILE_PIXELS + 10_000.0);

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

    #[test]
    fn cropped_svg_culls_far_offscreen_text_while_preserving_visible_and_transformed_text() {
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="8000" viewBox="0 0 1200 8000">"#,
            r#"<text x="500.0" y="100.0"><tspan>顶部远端节点</tspan></text>"#,
            r#"<text x="500.0" y="3600.0"><tspan>当前可见节点</tspan></text>"#,
            r#"<text x="500.0" y="3050.0"><tspan>边缘缓冲节点</tspan></text>"#,
            r#"<g transform="translate(500, 3600)"><text x="0" y="0">变换组内文本</text></g>"#,
            r#"<text x="500.0" y="7900.0"><tspan>底部远端节点</tspan></text>"#,
            r#"</svg>"#,
        );

        let cropped = build_cropped_svg(svg, (0.0, 3200.0, 1200.0, 1200.0), 1200.0, 1200.0)
            .expect("cropped svg");

        assert!(cropped.contains("当前可见节点"));
        assert!(cropped.contains("边缘缓冲节点"));
        assert!(
            cropped.contains("变换组内文本"),
            "text inside <g transform=...> must never be culled"
        );
        assert!(
            !cropped.contains("顶部远端节点"),
            "far-above offscreen text should be culled"
        );
        assert!(
            !cropped.contains("底部远端节点"),
            "far-below offscreen text should be culled"
        );
    }

    #[test]
    fn prepares_raw_svg_normalizing_missing_xmlns_and_percentage_dimensions() {
        let minimal = r##"<svg viewBox="0 0 640 360" width="100%"><rect width="640" height="360" fill="#222"/><text x="320" y="180">SVG 矢量图</text></svg>"##;
        let prepared = prepare_raw_svg(minimal).expect("raw svg");
        assert_eq!(prepared.kind_label, "矢量图");
        assert_eq!(prepared.width, 640.0);
        assert_eq!(prepared.height, 360.0);
        assert!(prepared.svg.contains("xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(prepared.svg.contains("width=\"640.00\" height=\"360.00\""));
        assert!(prepared.svg.contains("viewBox=\"0.000 0.000 640.000 360.000\""));

        let pt_sized = r#"<svg xmlns="http://www.w3.org/2000/svg" width="300pt" height="150pt"><circle cx="50" cy="50" r="40"/></svg>"#;
        let pt_prepared = prepare_raw_svg(pt_sized).expect("pt svg");
        assert!((pt_prepared.width - 400.0).abs() < 0.1);
        assert!((pt_prepared.height - 200.0).abs() < 0.1);

        assert!(prepare_raw_svg("   ").is_err());
        assert!(prepare_raw_svg("<div>not svg</div>").is_err());
        // Valueless attribute before non-ASCII UTF-8 must never panic on char boundaries.
        let malformed_utf8 = r#"<svg data-flag 中文="1" viewBox="0 0 100 50"></svg>"#;
        let utf8_prepared = prepare_raw_svg(malformed_utf8).expect("utf8 attrs svg");
        assert_eq!(utf8_prepared.width, 100.0);
        assert_eq!(utf8_prepared.height, 50.0);
    }

    #[test]
    fn culling_handles_self_closing_text_defs_and_meet_aspect_viewbox() {
        let svg = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="8000" viewBox="0 0 1200 8000">"#,
            r#"<defs><text x="10" y="10">模板定义文本</text></defs>"#,
            r#"<text x="10" y="10"/>"#,
            r#"<rect x="0" y="3400" width="200" height="40"/>"#,
            r#"<text x="100" y="3420">可见文本</text>"#,
            r#"</svg>"#,
        );
        let cropped = build_cropped_svg(svg, (0.0, 3200.0, 1200.0, 1200.0), 1200.0, 1200.0)
            .expect("cropped svg");
        assert!(cropped.contains("模板定义文本"));
        assert!(cropped.contains("可见文本"));
        assert!(cropped.contains(r#"<rect x="0" y="3400""#));
        assert!(!cropped.contains(r#"<text x="10" y="10"/>"#));

        // 400x400 viewport with 200x100 viewBox -> xMidYMid meet pads +/-50 vertically.
        let eff = effective_meet_viewbox((0.0, 0.0, 200.0, 100.0), 400.0, 400.0);
        assert!((eff.0 - 0.0).abs() < 1e-3);
        assert!((eff.1 - (-50.0)).abs() < 1e-3);
        assert!((eff.2 - 200.0).abs() < 1e-3);
        assert!((eff.3 - 200.0).abs() < 1e-3);
    }

    #[test]
    fn copy_svg_image_helpers_scale_composite_and_encode_valid_png() {
        // Normal diagram -> 2x HiDPI (1.0 passed to GPUI which multiplies by 2.0).
        let scale_normal = compute_copy_image_raster_scale(800.0, 450.0);
        assert!((scale_normal - 1.0).abs() < 1e-3);

        // Tiny icon -> upscaled cleanly (4x = 2.0 passed to GPUI).
        let scale_icon = compute_copy_image_raster_scale(48.0, 48.0);
        assert!((scale_icon - 2.0).abs() < 1e-3);

        // Giant diagram -> capped within MAX_COPY_IMAGE_EDGE_PX.
        let scale_giant = compute_copy_image_raster_scale(4800.0, 1200.0);
        assert!(scale_giant * GPUI_SVG_INTERNAL_SCALE * 4800.0 <= MAX_COPY_IMAGE_EDGE_PX + 1.0);

        // Straight BGRA [B=255, G=0, R=0, A=255] (blue) + transparent pixel over white backdrop.
        let bgra = [255, 0, 0, 255, 0, 0, 0, 0];
        let rgba = bgra_to_composited_rgba(&bgra, 2, 1, (255, 255, 255)).unwrap();
        assert_eq!(rgba, vec![0, 0, 255, 255, 255, 255, 255, 255]);

        let png = encode_rgba_to_png(&rgba, 2, 1).expect("png bytes");
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn viewport_visibility_applies_hysteresis_without_edge_oscillation() {
        let win_h = 900.0;
        // Inside viewport -> visible.
        assert!(compute_viewport_visibility(false, 120.0, 260.0, win_h));
        // Just inside enter overscan (900 + 360 = 1260) -> enters visibility.
        assert!(compute_viewport_visibility(false, 1200.0, 180.0, win_h));
        // Beyond enter overscan -> stays deferred.
        assert!(!compute_viewport_visibility(false, 1300.0, 180.0, win_h));
        // Already visible at 1400 (between enter 1260 and leave 1660) -> stays visible (hysteresis).
        assert!(compute_viewport_visibility(true, 1400.0, 180.0, win_h));
        // Far below leave overscan -> culled offscreen.
        assert!(!compute_viewport_visibility(true, 1720.0, 180.0, win_h));
        // Far above viewport -> culled offscreen.
        assert!(!compute_viewport_visibility(true, -1100.0, 180.0, win_h));
    }

    #[test]
    fn render_scheduler_caps_concurrency_dedups_and_supersedes_stale_card_edits() {
        let mut sched = RenderScheduler::default();
        let renderer = SvgRenderer::new(Arc::new(()));
        let make_job = |hash: u64, state_key: u64| PendingRenderJob {
            key: RenderCacheKey {
                kind: VectorDiagramSourceKind::Mermaid,
                code_hash: hash,
                code_len: 32,
                is_light: false,
            },
            kind: VectorDiagramSourceKind::Mermaid,
            code: format!("flowchart LR\n A{hash}-->B"),
            mode: UiThemeMode::Dark,
            renderer: renderer.clone(),
            waiters: vec![RenderWaiter {
                state_key,
                always_visible: false,
                notify: Box::new(|_| {}),
            }],
        };

        // First two distinct jobs spawn workers up to MAX_CONCURRENT_RENDER_JOBS (2).
        assert!(sched.enqueue(make_job(1, 101)));
        assert!(sched.enqueue(make_job(2, 102)));
        // Third & fourth queue without spawning extra workers.
        assert!(!sched.enqueue(make_job(3, 103)));
        assert!(!sched.enqueue(make_job(4, 104)));
        assert_eq!(sched.active_count, MAX_CONCURRENT_RENDER_JOBS);

        // Editing card 103 before its pending job starts supersedes hash 3 with hash 30.
        assert!(!sched.enqueue(make_job(30, 103)));
        assert!(!sched.in_flight.contains(&RenderCacheKey {
            kind: VectorDiagramSourceKind::Mermaid,
            code_hash: 3,
            code_len: 32,
            is_light: false,
        }));
        assert!(sched.in_flight.contains(&RenderCacheKey {
            kind: VectorDiagramSourceKind::Mermaid,
            code_hash: 30,
            code_len: 32,
            is_light: false,
        }));

        // Duplicate diagram key on another card coalesces waiters instead of duplicating jobs.
        assert!(!sched.enqueue(make_job(30, 105)));
        let top = sched.pop_next_candidate().expect("LIFO top job");
        assert_eq!(top.key.code_hash, 30);
        assert_eq!(top.waiters.len(), 2);

        // Draining remaining jobs decrements active_count cleanly when empty.
        let mut drained = vec![top.key.code_hash];
        while let Some(j) = sched.pop_next_candidate() {
            drained.push(j.key.code_hash);
            sched.finish_job(j.key);
        }
        sched.finish_job(top.key);
        assert_eq!(drained, vec![30, 4, 2, 1]);
        // One worker already exited when pop_next_candidate returned None; second exits now.
        assert!(sched.pop_next_candidate().is_none());
        assert_eq!(sched.active_count, 0);
        assert!(sched.in_flight.is_empty());
    }
}
