//! Reusable GPUI PowerPoint (`.pptx` / `.ppsx` / `.ppt`) viewer embedded inside both
//! Code Workbench editor tabs and the Agent Conversation preview modal.
//!
//! Hybrid rendering:
//! - **快速预览 (`Canvas`)**: instant pure-Rust OOXML proportional slide canvas (shapes, styled text,
//!   embedded images, tables, chart summaries, and speaker notes) with zero external dependencies.
//! - **原版视图 (`HighFidelity`)**: native slide PNG rendering via installed local Office / WPS /
//!   LibreOffice engines, required automatically for legacy `.ppt` decks.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use aio_code::{
    PptAlign, PptArrowDirection, PptBackground, PptColor, PptDeck, PptElement, PptFormat,
    PptParagraph, PptRect, PptShapeKind, PptSlide, PptTableRow, PptVerticalAlign,
    parse_pptx_file, ppt_format_of, render_ppt_high_fidelity, strip_windows_extended_prefix,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, FontStyle, FontWeight, HighlightStyle,
    InteractiveElement, IntoElement, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, ParentElement, PathBuilder, Render, RetainAllImageCache, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, StyledImage as _, StyledText, TextAlign,
    Window, div, hsla, image_cache, img, point, px, rgba,
};
use gpui_component::ActiveTheme as _;

use crate::theme::{
    ACCENT_AMBER, ACCENT_AMBER_BG, ACCENT_BLUE, ACCENT_BLUE_BG, ACCENT_BLUE_BORDER, ACCENT_RED,
    BG_ACTIVE, BG_CANVAS, BG_CARD, BG_HOVER, BG_PANEL, BORDER_STRONG, BORDER_SUBTLE, IconName,
    RADIUS_MD, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon, text_caption,
    text_micro, text_ui, tip,
};

const MIN_ZOOM_PERCENT: u16 = 50;
const MAX_ZOOM_PERCENT: u16 = 250;
const ZOOM_STEP: i16 = 25;
const THUMBNAIL_RAIL_DEFAULT_WIDTH: f32 = 176.0;
const THUMBNAIL_RAIL_MIN_WIDTH: f32 = 136.0;
const THUMBNAIL_RAIL_MAX_WIDTH: f32 = 420.0;
const THUMBNAIL_MAX_ELEMENTS: usize = 48;
const THUMBNAIL_MAX_TABLE_ROWS: usize = 8;
const THUMBNAIL_MAX_TABLE_COLS: usize = 8;
const NOTES_DRAWER_HEIGHT: f32 = 128.0;
const DEFAULT_ASPECT_RATIO: f32 = 16.0 / 9.0;

pub type PptCloseCallback = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
pub type PptFullscreenCallback = Arc<dyn Fn(PptViewerSnapshot, &mut Window, &mut App) + Send + Sync>;

/// Lightweight state snapshot shared between embedded (Inspector split / Code Workbench tab)
/// and fullscreen modal PPT viewers so entering/exiting fullscreen preserves the exact active
/// slide, render mode, and already-parsed deck/HD slides without re-parsing.
#[derive(Clone)]
pub struct PptViewerSnapshot {
    pub host_path: PathBuf,
    pub display_title: String,
    pub display_path: String,
    pub mode: PptRenderMode,
    pub deck: Option<Arc<PptDeck>>,
    pub hd_slides: Vec<PathBuf>,
    pub active_slide: usize,
    pub show_thumbnails: bool,
    pub show_notes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PptRenderMode {
    /// Instant zero-dependency pure-Rust OOXML slide layout.
    Canvas,
    /// Pixel-exact 1:1 slide PNGs exported by local PowerPoint / WPS / LibreOffice.
    HighFidelity,
}

pub struct PptViewerView {
    host_path: PathBuf,
    display_title: String,
    display_path: String,
    format: PptFormat,
    runtime: tokio::runtime::Handle,

    mode: PptRenderMode,
    deck: Option<Arc<PptDeck>>,
    parse_loading: bool,
    parse_error: Option<String>,

    hd_slides: Vec<PathBuf>,
    hd_loading: bool,
    hd_error: Option<String>,

    active_slide: usize,
    /// `None` = Fit cleanly inside stage viewport; `Some(pct)` = explicit scrollable scale.
    zoom_percent: Option<u16>,
    show_thumbnails: bool,
    show_notes: bool,
    /// User-resizable width (px) of the left slide thumbnail rail.
    thumb_rail_width: f32,
    /// Active drag state for the thumbnail rail splitter: `(start_mouse_x_px, start_rail_width_px)`.
    resizing_rail: Option<(f32, f32)>,
    /// Last measured total viewer width (px) for clamping the left/right split cleanly.
    viewer_width: Rc<Cell<f32>>,
    stage_bounds: Rc<Cell<(f32, f32)>>,
    thumb_scroll: ScrollHandle,
    load_seq: u64,
    hd_seq: u64,
    /// Scoped image cache owned by this viewer so all decoded slide PNGs and embedded PPTX
    /// images are deterministically dropped from GPU/RAM when the viewer closes or reloads.
    image_cache: Entity<RetainAllImageCache>,
    show_header_title: bool,
    is_fullscreen: bool,
    on_fullscreen: Option<PptFullscreenCallback>,
    on_close: Option<PptCloseCallback>,
}

impl PptViewerView {
    pub fn new(
        host_path: PathBuf,
        display_title: String,
        display_path: String,
        runtime: tokio::runtime::Handle,
        show_header_title: bool,
        on_close: Option<PptCloseCallback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let format = ppt_format_of(&host_path).unwrap_or(PptFormat::Pptx);
        let initial_mode = match format {
            PptFormat::Pptx => PptRenderMode::Canvas,
            PptFormat::LegacyPpt => PptRenderMode::HighFidelity,
        };
        let mut view = Self {
            host_path,
            display_title,
            display_path,
            format,
            runtime,
            mode: initial_mode,
            deck: None,
            parse_loading: false,
            parse_error: None,
            hd_slides: Vec::new(),
            hd_loading: false,
            hd_error: None,
            active_slide: 0,
            zoom_percent: None,
            show_thumbnails: true,
            show_notes: false,
            thumb_rail_width: THUMBNAIL_RAIL_DEFAULT_WIDTH,
            resizing_rail: None,
            viewer_width: Rc::new(Cell::new(0.0)),
            stage_bounds: Rc::new(Cell::new((920.0, 560.0))),
            thumb_scroll: ScrollHandle::new(),
            load_seq: 0,
            hd_seq: 0,
            image_cache: RetainAllImageCache::new(cx),
            show_header_title,
            is_fullscreen: false,
            on_fullscreen: None,
            on_close,
        };
        view.reload(cx);
        view
    }

    /// Creates a fullscreen modal viewer seeded from an existing split/tab snapshot so
    /// switching into fullscreen opens immediately on the same slide without re-parsing.
    pub fn from_snapshot(
        snapshot: PptViewerSnapshot,
        runtime: tokio::runtime::Handle,
        show_header_title: bool,
        is_fullscreen: bool,
        on_close: Option<PptCloseCallback>,
        cx: &mut Context<Self>,
    ) -> Self {
        let format = ppt_format_of(&snapshot.host_path).unwrap_or(PptFormat::Pptx);
        let effective_mode = match format {
            PptFormat::LegacyPpt => PptRenderMode::HighFidelity,
            PptFormat::Pptx => snapshot.mode,
        };
        let needs_pptx_parse = format == PptFormat::Pptx && snapshot.deck.is_none();
        let needs_hd_render =
            effective_mode == PptRenderMode::HighFidelity && snapshot.hd_slides.is_empty();
        let mut view = Self {
            host_path: snapshot.host_path,
            display_title: snapshot.display_title,
            display_path: snapshot.display_path,
            format,
            runtime,
            mode: effective_mode,
            deck: snapshot.deck,
            parse_loading: false,
            parse_error: None,
            hd_slides: snapshot.hd_slides,
            hd_loading: false,
            hd_error: None,
            active_slide: snapshot.active_slide,
            zoom_percent: None,
            show_thumbnails: snapshot.show_thumbnails,
            show_notes: snapshot.show_notes,
            thumb_rail_width: THUMBNAIL_RAIL_DEFAULT_WIDTH,
            resizing_rail: None,
            viewer_width: Rc::new(Cell::new(0.0)),
            stage_bounds: Rc::new(Cell::new((920.0, 560.0))),
            thumb_scroll: ScrollHandle::new(),
            load_seq: 0,
            hd_seq: 0,
            image_cache: RetainAllImageCache::new(cx),
            show_header_title,
            is_fullscreen,
            on_fullscreen: None,
            on_close,
        };
        if needs_pptx_parse {
            view.start_pptx_parse(cx);
        }
        if needs_hd_render {
            view.start_hd_render(cx);
        }
        view
    }

    pub fn host_path(&self) -> &Path {
        &self.host_path
    }

    pub fn set_on_fullscreen(&mut self, cb: Option<PptFullscreenCallback>) {
        self.on_fullscreen = cb;
    }

    pub fn set_fullscreen_mode(&mut self, is_fullscreen: bool) {
        self.is_fullscreen = is_fullscreen;
    }

    pub fn snapshot(&self) -> PptViewerSnapshot {
        PptViewerSnapshot {
            host_path: self.host_path.clone(),
            display_title: self.display_title.clone(),
            display_path: self.display_path.clone(),
            mode: self.mode,
            deck: self.deck.clone(),
            hd_slides: self.hd_slides.clone(),
            active_slide: self.active_slide,
            show_thumbnails: self.show_thumbnails,
            show_notes: self.show_notes,
        }
    }

    pub fn apply_snapshot(&mut self, snapshot: &PptViewerSnapshot, cx: &mut Context<Self>) {
        if self.host_path != snapshot.host_path {
            return;
        }
        if self.deck.is_none() && snapshot.deck.is_some() {
            self.deck = snapshot.deck.clone();
            self.parse_loading = false;
            self.parse_error = None;
        }
        if self.hd_slides.is_empty() && !snapshot.hd_slides.is_empty() {
            self.hd_slides = snapshot.hd_slides.clone();
            self.hd_loading = false;
            self.hd_error = None;
        }
        self.mode = match self.format {
            PptFormat::LegacyPpt => PptRenderMode::HighFidelity,
            PptFormat::Pptx => snapshot.mode,
        };
        self.show_thumbnails = snapshot.show_thumbnails;
        self.show_notes = snapshot.show_notes;
        let count = self.slide_count();
        self.active_slide = if count > 0 {
            snapshot.active_slide.min(count - 1)
        } else {
            snapshot.active_slide
        };
        if self.mode == PptRenderMode::HighFidelity && self.hd_slides.is_empty() && !self.hd_loading {
            self.start_hd_render(cx);
        }
        cx.notify();
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        // Drop the previous scoped image cache so GPUI releases all old GPU textures cleanly.
        self.image_cache = RetainAllImageCache::new(cx);
        self.deck = None;
        self.parse_error = None;
        self.hd_slides.clear();
        self.hd_error = None;
        self.hd_loading = false;
        self.hd_seq = self.hd_seq.wrapping_add(1);
        match self.format {
            PptFormat::Pptx => {
                self.start_pptx_parse(cx);
                if self.mode == PptRenderMode::HighFidelity {
                    self.start_hd_render(cx);
                }
            }
            PptFormat::LegacyPpt => {
                self.mode = PptRenderMode::HighFidelity;
                self.start_hd_render(cx);
            }
        }
        cx.notify();
    }

    fn start_pptx_parse(&mut self, cx: &mut Context<Self>) {
        self.load_seq = self.load_seq.wrapping_add(1);
        let seq = self.load_seq;
        self.parse_loading = true;
        self.parse_error = None;
        let path = self.host_path.clone();
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || parse_pptx_file(&path))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("后台解析任务异常: {e}")));
            let _ = this.update(cx, |view, cx| {
                if view.load_seq != seq {
                    return;
                }
                view.parse_loading = false;
                match result {
                    Ok(deck) => {
                        let count = deck.slides.len();
                        view.deck = Some(Arc::new(deck));
                        if count > 0 {
                            view.active_slide = view.active_slide.min(count - 1);
                        } else {
                            view.active_slide = 0;
                        }
                    }
                    Err(err) => {
                        view.parse_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_hd_render(&mut self, cx: &mut Context<Self>) {
        if self.hd_loading {
            return;
        }
        self.hd_seq = self.hd_seq.wrapping_add(1);
        let seq = self.hd_seq;
        self.hd_loading = true;
        self.hd_error = None;
        let path = self.host_path.clone();
        let runtime = self.runtime.clone();

        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn_blocking(move || render_ppt_high_fidelity(&path))
                .await
                .unwrap_or_else(|e| Err(anyhow::anyhow!("原版视图渲染任务异常: {e}")));
            let _ = this.update(cx, |view, cx| {
                if view.hd_seq != seq {
                    return;
                }
                view.hd_loading = false;
                match result {
                    Ok(pngs) => {
                        let count = pngs.len();
                        view.hd_slides = pngs;
                        if count > 0 {
                            view.active_slide = view.active_slide.min(count - 1);
                        }
                    }
                    Err(err) => {
                        view.hd_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn set_mode(&mut self, mode: PptRenderMode, cx: &mut Context<Self>) {
        if self.format == PptFormat::LegacyPpt && mode == PptRenderMode::Canvas {
            return;
        }
        self.mode = mode;
        if mode == PptRenderMode::HighFidelity && self.hd_slides.is_empty() && !self.hd_loading {
            self.start_hd_render(cx);
        }
        cx.notify();
    }

    pub fn slide_count(&self) -> usize {
        match self.mode {
            PptRenderMode::HighFidelity if !self.hd_slides.is_empty() => self.hd_slides.len(),
            _ => self
                .deck
                .as_ref()
                .map_or(self.hd_slides.len(), |d| d.slides.len()),
        }
    }

    pub fn goto_slide(&mut self, index: usize, cx: &mut Context<Self>) {
        let count = self.slide_count();
        if count == 0 {
            return;
        }
        let clamped = index.min(count - 1);
        if self.active_slide != clamped {
            self.active_slide = clamped;
            self.thumb_scroll.scroll_to_item(clamped);
            cx.notify();
        }
    }

    pub fn step_slide(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.slide_count();
        if count == 0 {
            return;
        }
        let next = (self.active_slide as isize + delta).clamp(0, (count - 1) as isize) as usize;
        self.goto_slide(next, cx);
    }

    pub fn adjust_zoom(&mut self, delta: i16, reset_fit: bool, cx: &mut Context<Self>) {
        if reset_fit {
            self.zoom_percent = None;
            cx.notify();
            return;
        }
        let base = self.zoom_percent.unwrap_or(100) as i16;
        let next = (base + delta).clamp(MIN_ZOOM_PERCENT as i16, MAX_ZOOM_PERCENT as i16) as u16;
        self.zoom_percent = Some(next);
        cx.notify();
    }

    /// Handles slide navigation and zoom keystrokes when this PPT viewer is active.
    pub fn handle_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        let ctrl = keystroke.modifiers.control || keystroke.modifiers.platform;
        let alt = keystroke.modifiers.alt;
        if alt {
            return false;
        }
        let key = keystroke.key.as_str();
        if !ctrl {
            match key {
                "left" | "up" | "pageup" => {
                    self.step_slide(-1, cx);
                    return true;
                }
                "right" | "down" | "pagedown" | "space" => {
                    self.step_slide(1, cx);
                    return true;
                }
                "home" => {
                    self.goto_slide(0, cx);
                    return true;
                }
                "end" => {
                    let last = self.slide_count().saturating_sub(1);
                    self.goto_slide(last, cx);
                    return true;
                }
                "+" | "=" => {
                    self.adjust_zoom(ZOOM_STEP, false, cx);
                    return true;
                }
                "-" => {
                    self.adjust_zoom(-ZOOM_STEP, false, cx);
                    return true;
                }
                "0" => {
                    self.adjust_zoom(0, true, cx);
                    return true;
                }
                _ => {}
            }
        } else {
            match key {
                "+" | "=" => {
                    self.adjust_zoom(ZOOM_STEP, false, cx);
                    return true;
                }
                "-" => {
                    self.adjust_zoom(-ZOOM_STEP, false, cx);
                    return true;
                }
                "0" => {
                    self.adjust_zoom(0, true, cx);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn active_notes(&self) -> Option<&str> {
        self.deck
            .as_ref()?
            .slides
            .get(self.active_slide)?
            .notes
            .as_deref()
    }

    fn aspect_ratio(&self) -> f32 {
        self.deck
            .as_ref()
            .map_or(DEFAULT_ASPECT_RATIO, |d| d.aspect_ratio())
    }

    fn clean_host_path(&self) -> PathBuf {
        PathBuf::from(strip_windows_extended_prefix(
            &self.host_path.to_string_lossy(),
        ))
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.slide_count();
        let current_1 = if count == 0 { 0 } else { self.active_slide + 1 };
        let can_prev = count > 0 && self.active_slide > 0;
        let can_next = count > 0 && self.active_slide + 1 < count;
        let has_notes = self.active_notes().is_some();
        let can_canvas = self.format == PptFormat::Pptx;
        let zoom_label = match self.zoom_percent {
            None => "适应".to_owned(),
            Some(pct) => format!("{pct}%"),
        };
        let open_path = self.clean_host_path();
        let hd_tip = "调用本机 Office / WPS / LibreOffice 渲染原版页面，准确显示图表与公式";
        let on_fullscreen = self.on_fullscreen.clone();
        let is_fullscreen = self.is_fullscreen;
        let on_close = self.on_close.clone();

        div()
            .h(px(42.0))
            .px_3()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_b_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            // Left: optional modal title + slide rail toggle + prev/next + slide counter + notes toggle
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .overflow_hidden()
                    .when(self.show_header_title, |d| {
                        d.child(
                            div()
                                .flex_shrink_0()
                                .px_1p5()
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(c(ACCENT_AMBER_BG))
                                .text_size(text_micro())
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(ACCENT_AMBER))
                                .child("PPT"),
                        )
                        .child({
                            let path_tip = SharedString::from(self.display_path.clone());
                            div()
                                .id("ppt-header-title")
                                .max_w(px(260.0))
                                .truncate()
                                .text_size(text_ui())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(TEXT_PRIMARY))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(path_tip.clone())
                                        .build(window, cx)
                                })
                                .child(self.display_title.clone())
                        })
                        .child(div().w_px().h(px(14.0)).mx_1().bg(c(BORDER_SUBTLE)))
                    })
                    .child(
                        toolbar_icon_btn(
                            "ppt-toggle-thumbs",
                            IconName::PanelLeft,
                            self.show_thumbnails,
                            false,
                            "显示 / 隐藏缩略图栏",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_thumbnails = !this.show_thumbnails;
                            cx.notify();
                        })),
                    )
                    .child(
                        toolbar_icon_btn(
                            "ppt-prev-slide",
                            IconName::ChevronLeft,
                            false,
                            !can_prev,
                            "上一页 (← / ↑ / PageUp)",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_slide(-1, cx);
                        })),
                    )
                    .child(
                        div()
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(RADIUS_SM))
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(text_caption())
                            .text_color(c(TEXT_PRIMARY))
                            .child(format!("{current_1} / {count}")),
                    )
                    .child(
                        toolbar_icon_btn(
                            "ppt-next-slide",
                            IconName::ChevronRight,
                            false,
                            !can_next,
                            "下一页 (→ / ↓ / PageDown / Space)",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.step_slide(1, cx);
                        })),
                    )
                    .when(can_canvas, |d| {
                        d.child(
                            div()
                                .id("ppt-toggle-notes")
                                .relative()
                                .h(px(26.0))
                                .px_2()
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .when(self.show_notes, |b| {
                                    b.bg(c(BG_ACTIVE))
                                        .border_1()
                                        .border_color(c(BORDER_STRONG))
                                })
                                .when(!self.show_notes, |b| b.hover(|s| s.bg(c(BG_HOVER))))
                                .tooltip(tip(if has_notes {
                                    "显示 / 隐藏演讲者备注（本页有备注）"
                                } else {
                                    "显示 / 隐藏演讲者备注"
                                }))
                                .flex()
                                .items_center()
                                .gap_1()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.show_notes = !this.show_notes;
                                    cx.notify();
                                }))
                                .child(icon(IconName::StickyNote, 13.0).text_color(
                                    if self.show_notes {
                                        c(TEXT_PRIMARY)
                                    } else {
                                        c(TEXT_SECONDARY)
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(text_caption())
                                        .text_color(if self.show_notes {
                                            c(TEXT_PRIMARY)
                                        } else {
                                            c(TEXT_SECONDARY)
                                        })
                                        .child("备注"),
                                )
                                .when(has_notes, |b| {
                                    b.child(
                                        div()
                                            .w(px(5.0))
                                            .h(px(5.0))
                                            .rounded_full()
                                            .bg(c(ACCENT_AMBER)),
                                    )
                                }),
                        )
                    }),
            )
            // Right: render mode switcher + zoom + reveal + external open + optional close
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .when(can_canvas, |d| {
                        let is_hd = self.mode == PptRenderMode::HighFidelity;
                        let toggle_tip = if is_hd {
                            "当前为原版视图，点击切回快速预览"
                        } else {
                            hd_tip
                        };
                        let label = if self.hd_loading {
                            "渲染中..."
                        } else {
                            "原版视图"
                        };
                        let btn_icon = if self.hd_loading {
                            IconName::LoaderCircle
                        } else {
                            IconName::Presentation
                        };
                        d.child(
                            div()
                                .id("ppt-mode-toggle")
                                .h(px(26.0))
                                .px_2()
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .bg(if is_hd { c(ACCENT_BLUE_BG) } else { c(BG_CARD) })
                                .border_1()
                                .border_color(if is_hd {
                                    c(ACCENT_BLUE_BORDER)
                                } else {
                                    c(BORDER_SUBTLE)
                                })
                                .hover(|s| {
                                    if is_hd {
                                        s.border_color(c(ACCENT_BLUE))
                                    } else {
                                        s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG))
                                    }
                                })
                                .tooltip(tip(toggle_tip))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_caption())
                                .font_weight(if is_hd {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_hd {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let next = if this.mode == PptRenderMode::HighFidelity {
                                        PptRenderMode::Canvas
                                    } else {
                                        PptRenderMode::HighFidelity
                                    };
                                    this.set_mode(next, cx);
                                }))
                                .child(icon(btn_icon, 12.0).text_color(if is_hd {
                                    c(ACCENT_BLUE)
                                } else {
                                    c(TEXT_MUTED)
                                }))
                                .child(label),
                        )
                    })
                    .child(div().w_px().h(px(14.0)).bg(c(BORDER_SUBTLE)))
                    .child(
                        toolbar_icon_btn("ppt-zoom-out", IconName::Minus, false, false, "缩小 (-)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adjust_zoom(-ZOOM_STEP, false, cx);
                            })),
                    )
                    .child(
                        div()
                            .id("ppt-zoom-fit")
                            .h(px(24.0))
                            .px_2()
                            .rounded(px(RADIUS_SM))
                            .bg(c(BG_CARD))
                            .border_1()
                            .border_color(c(BORDER_SUBTLE))
                            .cursor_pointer()
                            .hover(|s| s.bg(c(BG_HOVER)))
                            .tooltip(tip("重置为自适应窗口大小 (0)"))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(text_caption())
                            .text_color(c(TEXT_SECONDARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adjust_zoom(0, true, cx);
                            }))
                            .child(zoom_label),
                    )
                    .child(
                        toolbar_icon_btn("ppt-zoom-in", IconName::Plus, false, false, "放大 (+)")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.adjust_zoom(ZOOM_STEP, false, cx);
                            })),
                    )
                    .child(div().w_px().h(px(14.0)).bg(c(BORDER_SUBTLE)))
                    .when_some((!is_fullscreen).then_some(on_fullscreen).flatten(), |d, expand_cb| {
                        d.child(
                            div()
                                .id("ppt-fullscreen-expand")
                                .h(px(26.0))
                                .px_2()
                                .rounded(px(RADIUS_SM))
                                .cursor_pointer()
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_SUBTLE))
                                .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                .tooltip(tip("全屏放大查看"))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_caption())
                                .text_color(c(TEXT_SECONDARY))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let snap = this.snapshot();
                                    expand_cb(snap, window, cx);
                                }))
                                .child(
                                    icon(IconName::Maximize2, 12.0).text_color(c(TEXT_SECONDARY)),
                                )
                                .child("全屏"),
                        )
                    })
                    .child(
                        toolbar_icon_btn(
                            "ppt-open-external",
                            IconName::ExternalLink,
                            false,
                            false,
                            "使用系统默认演示程序打开（如 PowerPoint / WPS / Keynote）",
                        )
                        .on_click(move |_, _, cx| {
                            cx.open_with_system(&open_path);
                        }),
                    )
                    .when_some(on_close, |d, close_cb| {
                        if is_fullscreen {
                            d.child(
                                div()
                                    .id("ppt-modal-exit-fullscreen")
                                    .h(px(26.0))
                                    .px_2()
                                    .rounded(px(RADIUS_SM))
                                    .cursor_pointer()
                                    .bg(c(BG_CARD))
                                    .border_1()
                                    .border_color(c(BORDER_SUBTLE))
                                    .hover(|s| s.bg(c(BG_HOVER)).border_color(c(BORDER_STRONG)))
                                    .tooltip(tip("退出全屏预览 (Esc)"))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(text_caption())
                                    .text_color(c(TEXT_SECONDARY))
                                    .on_click(move |_, window, cx| {
                                        close_cb(window, cx);
                                    })
                                    .child(
                                        icon(IconName::Minimize2, 12.0)
                                            .text_color(c(TEXT_SECONDARY)),
                                    )
                                    .child("退出全屏"),
                            )
                        } else {
                            d.child(
                                toolbar_icon_btn(
                                    "ppt-modal-close",
                                    IconName::X,
                                    false,
                                    false,
                                    "关闭预览 (Esc)",
                                )
                                .on_click(move |_, window, cx| {
                                    close_cb(window, cx);
                                }),
                            )
                        }
                    }),
            )
    }

    fn render_thumbnail_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.slide_count();
        let aspect = self.aspect_ratio();
        let rail_w = clamp_thumbnail_rail_width(self.thumb_rail_width, self.viewer_width.get());
        let (thumb_w, thumb_h) = compute_thumbnail_card_size(rail_w, aspect);
        let slide_width_pt = self
            .deck
            .as_ref()
            .map_or(960.0, |d| d.slide_width_pt.max(1.0));
        let thumb_pt_scale = thumb_w / slide_width_pt;
        let use_hd_thumbs =
            self.mode == PptRenderMode::HighFidelity && !self.hd_slides.is_empty();

        let mono_family = cx.theme().mono_font_family.clone();
        div()
            .id("ppt-thumb-rail")
            .w(px(rail_w))
            .h_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .overflow_y_scroll()
            .track_scroll(&self.thumb_scroll)
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .children((0..count).map(|ix| {
                let active = ix == self.active_slide;
                let slide = self.deck.as_ref().and_then(|d| d.slides.get(ix));
                let hd_png = use_hd_thumbs.then(|| self.hd_slides.get(ix)).flatten();
                let full_title_tip = SharedString::from(format_slide_tooltip(
                    ix,
                    slide.map(|s| s.title.as_str()),
                ));

                let card_body: AnyElement = if let Some(png_path) = hd_png {
                    img(png_path.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .into_any_element()
                } else if let Some(slide) = slide {
                    render_thumbnail_canvas(slide, thumb_w, thumb_h, thumb_pt_scale)
                        .into_any_element()
                } else {
                    div()
                        .size_full()
                        .bg(c(BG_CARD))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(text_micro())
                        .text_color(c(TEXT_MUTED))
                        .child(format!("第 {} 页", ix + 1))
                        .into_any_element()
                };

                div()
                    .id(("ppt-thumb", ix))
                    .w_full()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(full_title_tip.clone())
                            .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.goto_slide(ix, cx);
                    }))
                    .child(
                        div()
                            .w(px(thumb_w))
                            .h(px(thumb_h))
                            .rounded(px(RADIUS_SM))
                            .overflow_hidden()
                            .border_2()
                            .border_color(if active {
                                c(ACCENT_BLUE)
                            } else {
                                c(BORDER_SUBTLE)
                            })
                            .bg(rgba(0xFFFFFFFF))
                            .child(card_body),
                    )
                    .child(
                        div()
                            .w(px(thumb_w))
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .px_0p5()
                            .text_size(text_micro())
                            .text_color(if active {
                                c(ACCENT_BLUE)
                            } else {
                                c(TEXT_MUTED)
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(mono_family.clone())
                                    .child(format!("{}", ix + 1)),
                            )
                            .when_some(slide, |d, s| {
                                d.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(s.title.clone()),
                                )
                            }),
                    )
            }))
    }

    fn render_rail_splitter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.resizing_rail.is_some();
        div()
            .id("ppt-rail-splitter")
            .group("ppt-rail-splitter")
            .w(px(5.0))
            .h_full()
            .flex_shrink_0()
            .cursor_col_resize()
            .bg(c(BG_PANEL))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(tip("拖拽调整侧栏宽度（双击恢复默认）"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        this.thumb_rail_width = THUMBNAIL_RAIL_DEFAULT_WIDTH;
                        this.resizing_rail = None;
                        cx.notify();
                        return;
                    }
                    let current =
                        clamp_thumbnail_rail_width(this.thumb_rail_width, this.viewer_width.get());
                    this.thumb_rail_width = current;
                    this.resizing_rail = Some((f32::from(ev.position.x), current));
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(if active { 2.0 } else { 1.0 }))
                    .h_full()
                    .bg(c(if active { ACCENT_BLUE } else { BORDER_SUBTLE }))
                    .when(!active, |d| {
                        d.group_hover("ppt-rail-splitter", |s| s.w(px(2.0)).bg(c(ACCENT_BLUE)))
                    }),
            )
    }

    fn render_stage(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds_slot = self.stage_bounds.clone();
        let weak_for_resize = cx.entity().downgrade();
        let (stage_w, stage_h) = self.stage_bounds.get();
        let aspect = self.aspect_ratio();
        let base_width_pt = self
            .deck
            .as_ref()
            .map_or(960.0, |d| d.slide_width_pt.max(240.0));
        let (canvas_w, canvas_h) = compute_slide_canvas_size_with_base(
            stage_w,
            stage_h,
            aspect,
            base_width_pt,
            self.zoom_percent,
        );

        let content: AnyElement = match self.mode {
            PptRenderMode::HighFidelity => {
                if self.hd_loading {
                    self.render_status_card(
                        IconName::LoaderCircle,
                        "正在调用本机程序渲染原版页面...",
                        Some("首次渲染约需 1–3 秒，完成后自动缓存"),
                        false,
                        cx,
                    )
                } else if let Some(err) = &self.hd_error {
                    self.render_status_card(
                        IconName::CircleAlert,
                        "原版视图不可用",
                        Some(err.as_str()),
                        true,
                        cx,
                    )
                } else if let Some(png_path) = self.hd_slides.get(self.active_slide) {
                    div()
                        .w(px(canvas_w))
                        .h(px(canvas_h))
                        .flex_shrink_0()
                        .rounded(px(RADIUS_MD))
                        .overflow_hidden()
                        .bg(rgba(0xFFFFFFFF))
                        .border_1()
                        .border_color(c(BORDER_SUBTLE))
                        .shadow(slide_paper_shadow())
                        .child(
                            img(png_path.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                } else {
                    self.render_status_card(
                        IconName::Presentation,
                        "未加载到原版页面",
                        Some("可点击切回快速预览继续查看"),
                        false,
                        cx,
                    )
                }
            }
            PptRenderMode::Canvas => {
                if self.parse_loading {
                    self.render_status_card(
                        IconName::LoaderCircle,
                        "正在解析 PPTX 幻灯片...",
                        None,
                        false,
                        cx,
                    )
                } else if let Some(err) = &self.parse_error {
                    self.render_status_card(
                        IconName::CircleAlert,
                        "无法解析该 PPTX 文件",
                        Some(err.as_str()),
                        true,
                        cx,
                    )
                } else if let Some(deck) = &self.deck
                    && let Some(slide) = deck.slides.get(self.active_slide)
                {
                    let pt_scale = canvas_w / deck.slide_width_pt.max(1.0);
                    self.render_canvas_slide(slide, canvas_w, canvas_h, pt_scale, cx)
                        .into_any_element()
                } else {
                    self.render_status_card(
                        IconName::Presentation,
                        "演示文稿暂无可预览页面",
                        None,
                        false,
                        cx,
                    )
                }
            }
        };

        let scrollable = self.zoom_percent.is_some();
        div()
            .id("ppt-stage-viewport")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(c(BG_CANVAS))
            .when(scrollable, |d| d.overflow_scroll())
            .when(!scrollable, |d| d.overflow_hidden())
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        let (prev_w, prev_h) = bounds_slot.get();
                        if w > 80.0
                            && h > 80.0
                            && ((w - prev_w).abs() > 2.0 || (h - prev_h).abs() > 2.0)
                        {
                            bounds_slot.set((w, h));
                            let weak = weak_for_resize.clone();
                            window.on_next_frame(move |_, cx| {
                                let _ = weak.update(cx, |_, cx| cx.notify());
                            });
                            let _ = cx;
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .w_full()
                    .min_h_full()
                    .p_5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(content),
            )
    }

    fn render_status_card(
        &self,
        ic: IconName,
        title: &str,
        detail: Option<&str>,
        is_error: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_canvas = self.format == PptFormat::Pptx && self.mode == PptRenderMode::HighFidelity;
        let open_path = self.clean_host_path();

        div()
            .max_w(px(460.0))
            .p_5()
            .rounded_xl()
            .bg(c(BG_PANEL))
            .border_1()
            .border_color(if is_error {
                c(ACCENT_RED)
            } else {
                c(BORDER_SUBTLE)
            })
            .flex()
            .flex_col()
            .items_center()
            .gap_2p5()
            .child(icon(ic, 24.0).text_color(if is_error {
                c(ACCENT_RED)
            } else {
                c(ACCENT_BLUE)
            }))
            .child(
                div()
                    .text_size(text_ui())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_PRIMARY))
                    .child(title.to_owned()),
            )
            .when_some(detail, |d, msg| {
                d.child(
                    div()
                        .text_size(text_caption())
                        .text_color(c(TEXT_MUTED))
                        .text_align(TextAlign::Center)
                        .child(msg.to_owned()),
                )
            })
            .when(is_error, |d| {
                d.child(
                    div()
                        .pt_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(can_canvas, |row| {
                            row.child(
                                div()
                                    .id("ppt-fallback-canvas-btn")
                                    .h(px(28.0))
                                    .px_3()
                                    .rounded(px(RADIUS_SM))
                                    .bg(c(ACCENT_BLUE_BG))
                                    .border_1()
                                    .border_color(c(ACCENT_BLUE))
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.9))
                                    .flex()
                                    .items_center()
                                    .text_size(text_caption())
                                    .text_color(c(ACCENT_BLUE))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.set_mode(PptRenderMode::Canvas, cx);
                                    }))
                                    .child("切回快速预览"),
                            )
                        })
                        .child(
                            div()
                                .id("ppt-fallback-external-btn")
                                .h(px(28.0))
                                .px_3()
                                .rounded(px(RADIUS_SM))
                                .bg(c(BG_CARD))
                                .border_1()
                                .border_color(c(BORDER_STRONG))
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(text_caption())
                                .text_color(c(TEXT_PRIMARY))
                                .on_click(move |_, _, cx| {
                                    cx.open_with_system(&open_path);
                                })
                                .child(
                                    icon(IconName::ExternalLink, 12.0)
                                        .text_color(c(TEXT_SECONDARY)),
                                )
                                .child("使用系统默认程序打开"),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_canvas_slide(
        &self,
        slide: &PptSlide,
        canvas_w: f32,
        canvas_h: f32,
        pt_scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut root = div()
            .relative()
            .w(px(canvas_w))
            .h(px(canvas_h))
            .flex_shrink_0()
            .rounded(px(RADIUS_MD))
            .overflow_hidden()
            .border_1()
            .border_color(c(BORDER_SUBTLE))
            .shadow(slide_paper_shadow());

        match &slide.background {
            PptBackground::Solid(col) => {
                root = root.bg(rgba(col.to_u32_rgba()));
            }
            PptBackground::Image(bg_path) => {
                root = root.bg(rgba(0xFFFFFFFF)).child(
                    img(bg_path.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                );
            }
        }

        for (el_ix, element) in slide.elements.iter().enumerate() {
            root = root.child(self.render_slide_element(
                el_ix, element, canvas_w, canvas_h, pt_scale, cx,
            ));
        }
        root
    }

    fn render_slide_element(
        &self,
        el_ix: usize,
        element: &PptElement,
        canvas_w: f32,
        canvas_h: f32,
        pt_scale: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match element {
            PptElement::Shape {
                rect,
                kind,
                fill,
                stroke,
                stroke_pt,
                vertical_align,
                insets,
                no_wrap,
                paragraphs,
            } => {
                let (left, top, w, h) = rect_to_px(*rect, canvas_w, canvas_h);
                if let PptShapeKind::Line {
                    flip_h,
                    flip_v,
                    arrow_start,
                    arrow_end,
                } = *kind
                {
                    let line_color = stroke.or(*fill).unwrap_or(PptColor::MUTED_TEXT);
                    let thickness = (stroke_pt * pt_scale).clamp(1.2, 6.0);
                    let arrow_len = (thickness * 4.2).clamp(7.0, 14.0);
                    return render_ppt_line(
                        rect.x * canvas_w,
                        rect.y * canvas_h,
                        rect.w * canvas_w,
                        rect.h * canvas_h,
                        flip_h,
                        flip_v,
                        arrow_start,
                        arrow_end,
                        line_color,
                        thickness,
                        arrow_len,
                    )
                    .into_any_element();
                }

                let has_box_chrome = fill.is_some() || stroke.is_some();
                let mut box_el = div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .flex()
                    .flex_col();

                // Transparent text boxes grow cleanly downward (matching PowerPoint's default
                // non-clipping text overflow); filled/bordered shapes preserve exact box height
                // without slicing glyph ascenders/descenders.
                box_el = if has_box_chrome {
                    box_el.h(px(h))
                } else {
                    box_el.min_h(px(h))
                };

                box_el = match vertical_align {
                    PptVerticalAlign::Top => box_el.justify_start(),
                    PptVerticalAlign::Middle => box_el.justify_center(),
                    PptVerticalAlign::Bottom => box_el.justify_end(),
                };

                if let PptShapeKind::Arrow(dir) = *kind {
                    box_el = box_el.child(render_ppt_arrow_shape(
                        dir,
                        *fill,
                        *stroke,
                        (stroke_pt * pt_scale).clamp(1.0, 4.0),
                    ));
                } else {
                    if let Some(col) = fill {
                        box_el = box_el.bg(rgba(col.to_u32_rgba()));
                    }
                    if let Some(sc) = stroke {
                        box_el = box_el
                            .border(px((stroke_pt * pt_scale).clamp(1.0, 4.0)))
                            .border_color(rgba(sc.to_u32_rgba()));
                    }
                    match kind {
                        PptShapeKind::RoundRect => {
                            box_el = box_el.rounded(px((w.min(h) * 0.14).clamp(4.0, 16.0)));
                        }
                        PptShapeKind::Ellipse => {
                            box_el = box_el.rounded_full();
                        }
                        PptShapeKind::Rect | PptShapeKind::Line { .. } | PptShapeKind::Arrow(_) => {
                        }
                    }
                }

                if !paragraphs.is_empty() {
                    let est_text_h: f32 = paragraphs
                        .iter()
                        .map(|p| {
                            let max_pt = p
                                .runs
                                .iter()
                                .map(|r| r.font_size_pt)
                                .reduce(f32::max)
                                .unwrap_or(14.0);
                            let font_px = (max_pt * pt_scale).clamp(6.5, 96.0);
                            font_px * p.line_spacing_mult
                                + (p.space_before_pt + p.space_after_pt) * pt_scale
                        })
                        .sum();
                    let raw_l = (insets.left_pt * pt_scale).clamp(0.0, (w * 0.25).max(0.0));
                    let raw_r = (insets.right_pt * pt_scale).clamp(0.0, (w * 0.25).max(0.0));
                    let raw_t = (insets.top_pt * pt_scale).clamp(0.0, 24.0);
                    let raw_b = (insets.bottom_pt * pt_scale).clamp(0.0, 24.0);
                    // Shrink vertical padding cleanly when the text box height is tight so text
                    // is never pushed past the bottom edge.
                    let avail_v_pad = (h - est_text_h).max(0.0);
                    let sum_v = raw_t + raw_b;
                    let (pad_t, pad_b) = if sum_v > avail_v_pad && sum_v > 0.01 {
                        let ratio = avail_v_pad / sum_v;
                        (raw_t * ratio, raw_b * ratio)
                    } else {
                        (raw_t, raw_b)
                    };

                    box_el = box_el
                        .pl(px(raw_l))
                        .pr(px(raw_r))
                        .pt(px(pad_t))
                        .pb(px(pad_b))
                        .children(
                            paragraphs
                                .iter()
                                .map(|p| render_ppt_paragraph(p, pt_scale, *no_wrap)),
                        );
                }
                box_el.into_any_element()
            }
            PptElement::Image { rect, path } => {
                let (left, top, w, h) = rect_to_px(*rect, canvas_w, canvas_h);
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .overflow_hidden()
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                    .into_any_element()
            }
            PptElement::Table {
                rect,
                col_weights,
                rows,
            } => {
                let (left, top, w, h) = rect_to_px(*rect, canvas_w, canvas_h);
                render_ppt_table(left, top, w, h, col_weights, rows, pt_scale).into_any_element()
            }
            PptElement::ChartPlaceholder {
                rect,
                title,
                series_summary,
            } => {
                let (left, top, w, h) = rect_to_px(*rect, canvas_w, canvas_h);
                div()
                    .id(SharedString::from(format!("ppt-chart-ph-{el_ix}")))
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(RADIUS_MD))
                    .bg(rgba(0xF1F5F9EB))
                    .border_1()
                    .border_color(rgba(0x94A3B888))
                    .p_3()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1p5()
                    .child(icon(IconName::ChartBar, 18.0).text_color(rgba(0x2563EBFF)))
                    .child(
                        div()
                            .text_size(px((13.0 * pt_scale).clamp(11.0, 16.0)))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgba(0x1E293BFF))
                            .child(title.clone()),
                    )
                    .when(!series_summary.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_center()
                                .gap_1()
                                .children(series_summary.iter().map(|s| {
                                    div()
                                        .px_1p5()
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .bg(rgba(0xE2E8F0FF))
                                        .text_size(px((10.5 * pt_scale).clamp(9.5, 13.0)))
                                        .text_color(rgba(0x475569FF))
                                        .child(s.clone())
                                })),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("ppt-chart-hd-btn-{el_ix}")))
                            .mt_1()
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(rgba(0x2563EB1A))
                            .border_1()
                            .border_color(rgba(0x2563EB66))
                            .cursor_pointer()
                            .text_size(px((10.5 * pt_scale).clamp(10.0, 13.0)))
                            .text_color(rgba(0x1D4ED8FF))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_mode(PptRenderMode::HighFidelity, cx);
                            }))
                            .child("切换原版视图查看图表"),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_notes_drawer(&self) -> impl IntoElement {
        let notes_text = self.active_notes().map(ToOwned::to_owned);
        div()
            .h(px(NOTES_DRAWER_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(c(BG_PANEL))
            .border_t_1()
            .border_color(c(BORDER_SUBTLE))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(28.0))
                    .px_3()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .text_size(text_micro())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(TEXT_SECONDARY))
                    .child(icon(IconName::StickyNote, 11.5).text_color(c(ACCENT_AMBER)))
                    .child(format!("第 {} 页 · 演讲者备注", self.active_slide + 1)),
            )
            .child(
                div()
                    .id("ppt-notes-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .text_size(text_caption())
                    .text_color(if notes_text.is_some() {
                        c(TEXT_PRIMARY)
                    } else {
                        c(TEXT_MUTED)
                    })
                    .child(notes_text.unwrap_or_else(|| "本页无演讲者备注".to_owned())),
            )
    }
}

impl Render for PptViewerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewer_w_slot = self.viewer_width.clone();
        let is_resizing = self.resizing_rail.is_some();

        image_cache(self.image_cache.clone())
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("aio-ppt-viewer")
                    .relative()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .bg(c(BG_CANVAS))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(is_resizing, |d| {
                        d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                this.resizing_rail = None;
                                cx.notify();
                                return;
                            }
                            if let Some((start_x, start_w)) = this.resizing_rail {
                                let next_w = clamp_thumbnail_rail_width(
                                    start_w + (f32::from(ev.position.x) - start_x),
                                    this.viewer_width.get(),
                                );
                                if (next_w - this.thumb_rail_width).abs() > 0.5 {
                                    this.thumb_rail_width = next_w;
                                    cx.notify();
                                }
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                                if this.resizing_rail.take().is_some() {
                                    cx.notify();
                                }
                            }),
                        )
                    })
                    .child(
                        gpui::canvas(
                            move |bounds, _, _| {
                                let w = f32::from(bounds.size.width);
                                if w > 120.0 {
                                    viewer_w_slot.set(w);
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(self.render_toolbar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .flex()
                            .overflow_hidden()
                            .when(self.show_thumbnails && self.slide_count() > 0, |d| {
                                d.child(self.render_thumbnail_rail(cx))
                                    .child(self.render_rail_splitter(cx))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .overflow_hidden()
                                    .child(self.render_stage(cx))
                                    .when(
                                        self.show_notes && self.format == PptFormat::Pptx,
                                        |col| col.child(self.render_notes_drawer()),
                                    ),
                            ),
                    ),
            )
    }
}

fn render_ppt_paragraph(para: &PptParagraph, pt_scale: f32, no_wrap: bool) -> impl IntoElement {
    let text_align = match para.align {
        PptAlign::Left => TextAlign::Left,
        PptAlign::Center => TextAlign::Center,
        PptAlign::Right => TextAlign::Right,
    };
    let indent = (para.level as f32) * 14.0 * pt_scale;
    // Preserve exact PowerPoint point sizes (including small 9-12pt annotations) without
    // inflating small captions to 14pt.
    let max_font_pt = para
        .runs
        .iter()
        .map(|r| r.font_size_pt)
        .reduce(f32::max)
        .unwrap_or(14.0);
    let font_px = (max_font_pt * pt_scale).clamp(6.5, 96.0);
    let first_run = para.runs.first();
    let default_bold = first_run.is_some_and(|r| r.bold);
    let default_italic = first_run.is_some_and(|r| r.italic);
    let default_color = first_run
        .and_then(|r| r.color)
        .unwrap_or(PptColor::DARK_TEXT);

    let mut content = String::new();
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    if let Some(bullet) = &para.bullet {
        content.push_str(bullet);
    }
    let has_mixed_runs = para.runs.len() > 1
        && para.runs.iter().any(|r| {
            r.bold != default_bold
                || r.italic != default_italic
                || r.color.unwrap_or(default_color) != default_color
        });

    for run in &para.runs {
        let start = content.len();
        content.push_str(&run.text);
        let end = content.len();
        if has_mixed_runs && end > start {
            let run_color = run.color.unwrap_or(default_color);
            highlights.push((
                start..end,
                HighlightStyle {
                    color: Some(rgba(run_color.to_u32_rgba()).into()),
                    font_weight: Some(if run.bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    }),
                    font_style: Some(if run.italic {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    }),
                    ..Default::default()
                },
            ));
        }
    }

    let mut el = div()
        .w_full()
        .pl(px(indent))
        .when(para.space_before_pt > 0.0, |d| {
            d.mt(px(para.space_before_pt * pt_scale))
        })
        .when(para.space_after_pt > 0.0, |d| {
            d.mb(px(para.space_after_pt * pt_scale))
        })
        .when(no_wrap, |d| d.whitespace_nowrap())
        .text_size(px(font_px))
        .line_height(px(font_px * para.line_spacing_mult))
        .text_align(text_align)
        .text_color(rgba(default_color.to_u32_rgba()));
    if !has_mixed_runs {
        if default_bold {
            el = el.font_weight(FontWeight::BOLD);
        }
        if default_italic {
            el = el.italic();
        }
        el.child(content)
    } else {
        el.child(StyledText::new(content).with_highlights(highlights))
    }
}

fn thumbnail_font_px(font_size_pt: f32, pt_scale: f32) -> f32 {
    (font_size_pt * pt_scale).clamp(2.5, 20.0)
}

fn clamp_thumbnail_rail_width(requested: f32, viewer_w: f32) -> f32 {
    let dynamic_max = if viewer_w > 0.0 {
        (viewer_w * 0.45)
            .min(viewer_w - 320.0)
            .clamp(THUMBNAIL_RAIL_MIN_WIDTH, THUMBNAIL_RAIL_MAX_WIDTH)
    } else {
        THUMBNAIL_RAIL_MAX_WIDTH
    };
    requested.clamp(THUMBNAIL_RAIL_MIN_WIDTH, dynamic_max)
}

fn compute_thumbnail_card_size(rail_w: f32, aspect_ratio: f32) -> (f32, f32) {
    let aspect = aspect_ratio.clamp(0.5, 3.0);
    let thumb_w = (rail_w - 24.0).max(96.0);
    let thumb_h = (thumb_w / aspect).clamp(56.0, 260.0);
    (thumb_w, thumb_h)
}

fn format_slide_tooltip(index_0based: usize, title: Option<&str>) -> String {
    let page = index_0based + 1;
    match title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => format!("第 {page} 页 · {t}"),
        None => format!("第 {page} 页"),
    }
}

/// Renders a true proportionally scaled miniature preview of a slide for the left thumbnail rail.
fn render_thumbnail_canvas(
    slide: &PptSlide,
    thumb_w: f32,
    thumb_h: f32,
    pt_scale: f32,
) -> impl IntoElement {
    let mut root = div()
        .relative()
        .w(px(thumb_w))
        .h(px(thumb_h))
        .overflow_hidden();

    let is_dark_bg = match &slide.background {
        PptBackground::Solid(col) => {
            root = root.bg(rgba(col.to_u32_rgba()));
            col.is_dark()
        }
        PptBackground::Image(bg_path) => {
            root = root.bg(rgba(0xFFFFFFFF)).child(
                img(bg_path.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Cover),
            );
            false
        }
    };

    if slide.elements.is_empty() {
        let title_fg = if is_dark_bg {
            rgba(0xF8FAFCFF)
        } else {
            rgba(0x1E293BFF)
        };
        return root.p_2().flex().items_center().justify_center().child(
            div()
                .text_size(px(9.0))
                .line_height(px(12.0))
                .text_color(title_fg)
                .truncate()
                .child(slide.title.clone()),
        );
    }

    for element in slide.elements.iter().take(THUMBNAIL_MAX_ELEMENTS) {
        root = root.child(render_thumbnail_element(element, thumb_w, thumb_h, pt_scale));
    }
    root
}

fn render_thumbnail_element(
    element: &PptElement,
    thumb_w: f32,
    thumb_h: f32,
    pt_scale: f32,
) -> AnyElement {
    match element {
        PptElement::Shape {
            rect,
            kind,
            fill,
            stroke,
            stroke_pt,
            vertical_align,
            insets,
            no_wrap,
            paragraphs,
        } => {
            let (left, top, w, h) = rect_to_px(*rect, thumb_w, thumb_h);
            if let PptShapeKind::Line {
                flip_h,
                flip_v,
                arrow_start,
                arrow_end,
            } = *kind
            {
                let line_color = stroke.or(*fill).unwrap_or(PptColor::MUTED_TEXT);
                let thickness = (stroke_pt * pt_scale).clamp(0.75, 2.2);
                let arrow_len = (thickness * 3.4).clamp(2.5, 5.5);
                return render_ppt_line(
                    rect.x * thumb_w,
                    rect.y * thumb_h,
                    rect.w * thumb_w,
                    rect.h * thumb_h,
                    flip_h,
                    flip_v,
                    arrow_start,
                    arrow_end,
                    line_color,
                    thickness,
                    arrow_len,
                )
                .into_any_element();
            }

            let mut box_el = div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .flex()
                .flex_col();

            box_el = match vertical_align {
                PptVerticalAlign::Top => box_el.justify_start(),
                PptVerticalAlign::Middle => box_el.justify_center(),
                PptVerticalAlign::Bottom => box_el.justify_end(),
            };

            if let PptShapeKind::Arrow(dir) = *kind {
                box_el = box_el.child(render_ppt_arrow_shape(
                    dir,
                    *fill,
                    *stroke,
                    (stroke_pt * pt_scale).clamp(0.5, 1.5),
                ));
            } else {
                if let Some(col) = fill {
                    box_el = box_el.bg(rgba(col.to_u32_rgba()));
                }
                if let Some(sc) = stroke {
                    box_el = box_el
                        .border(px((stroke_pt * pt_scale).clamp(0.5, 1.5)))
                        .border_color(rgba(sc.to_u32_rgba()));
                }
                match kind {
                    PptShapeKind::RoundRect => {
                        box_el = box_el.rounded(px((w.min(h) * 0.14).clamp(1.5, 5.0)));
                    }
                    PptShapeKind::Ellipse => {
                        box_el = box_el.rounded_full();
                    }
                    PptShapeKind::Rect | PptShapeKind::Line { .. } | PptShapeKind::Arrow(_) => {}
                }
            }

            if !paragraphs.is_empty() {
                let pad_l = (insets.left_pt * pt_scale).clamp(0.0, (w * 0.18).max(0.0));
                let pad_r = (insets.right_pt * pt_scale).clamp(0.0, (w * 0.18).max(0.0));
                let pad_t = (insets.top_pt * pt_scale).clamp(0.0, (h * 0.18).max(0.0));
                let pad_b = (insets.bottom_pt * pt_scale).clamp(0.0, (h * 0.18).max(0.0));
                box_el = box_el
                    .pl(px(pad_l))
                    .pr(px(pad_r))
                    .pt(px(pad_t))
                    .pb(px(pad_b))
                    .children(
                        paragraphs
                            .iter()
                            .map(|p| render_thumbnail_paragraph(p, pt_scale, *no_wrap)),
                    );
            }
            box_el.into_any_element()
        }
        PptElement::Image { rect, path } => {
            let (left, top, w, h) = rect_to_px(*rect, thumb_w, thumb_h);
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
                .into_any_element()
        }
        PptElement::Table {
            rect,
            col_weights,
            rows,
        } => {
            let (left, top, w, h) = rect_to_px(*rect, thumb_w, thumb_h);
            let shown_rows = rows.len().clamp(1, THUMBNAIL_MAX_TABLE_ROWS);
            let row_h = (h / shown_rows as f32).max(2.0);
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .overflow_hidden()
                .border(px(0.5))
                .border_color(rgba(0xCBD5E1FF))
                .bg(rgba(0xFFFFFFFF))
                .flex()
                .flex_col()
                .children(rows.iter().take(THUMBNAIL_MAX_TABLE_ROWS).enumerate().map(
                    |(r_ix, row)| {
                        let shown_cols = row.cells.len().clamp(1, THUMBNAIL_MAX_TABLE_COLS);
                        let weights: Vec<f32> = (0..shown_cols)
                            .map(|c_ix| col_weights.get(c_ix).copied().unwrap_or(1.0).max(0.05))
                            .collect();
                        let weight_sum: f32 = weights.iter().sum::<f32>().max(0.01);
                        div()
                            .w_full()
                            .h(px(row_h))
                            .flex()
                            .when(r_ix > 0, |r| r.border_t(px(0.5)).border_color(rgba(0xCBD5E1AA)))
                            .children(
                                row.cells
                                    .iter()
                                    .take(THUMBNAIL_MAX_TABLE_COLS)
                                    .enumerate()
                                    .map(|(c_ix, cell)| {
                                        let cw = w * (weights[c_ix] / weight_sum);
                                        let bg = cell.fill.unwrap_or_else(|| {
                                            if r_ix == 0 {
                                                PptColor::rgb(241, 245, 249)
                                            } else {
                                                PptColor::WHITE
                                            }
                                        });
                                        let text_color = cell
                                            .paragraphs
                                            .first()
                                            .and_then(|p| p.runs.first())
                                            .and_then(|r| r.color)
                                            .unwrap_or(PptColor::DARK_TEXT);
                                        let snippet: String = cell
                                            .paragraphs
                                            .first()
                                            .map(PptParagraph::plain_text)
                                            .unwrap_or_default();
                                        div()
                                            .w(px(cw))
                                            .h_full()
                                            .overflow_hidden()
                                            .px(px(1.5))
                                            .bg(rgba(bg.to_u32_rgba()))
                                            .when(c_ix > 0, |c| {
                                                c.border_l(px(0.5)).border_color(rgba(0xCBD5E1AA))
                                            })
                                            .flex()
                                            .items_center()
                                            .text_size(px(2.8))
                                            .line_height(px(3.4))
                                            .text_color(rgba(text_color.to_u32_rgba()))
                                            .child(snippet)
                                    }),
                            )
                    },
                ))
                .into_any_element()
        }
        PptElement::ChartPlaceholder { rect, title, .. } => {
            let (left, top, w, h) = rect_to_px(*rect, thumb_w, thumb_h);
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(w))
                .h(px(h))
                .rounded(px(2.0))
                .bg(rgba(0xF1F5F9EB))
                .border(px(0.5))
                .border_color(rgba(0x94A3B888))
                .overflow_hidden()
                .p(px(2.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.5))
                .child(icon(IconName::ChartBar, (h * 0.28).clamp(7.0, 12.0)).text_color(rgba(0x2563EBFF)))
                .child(
                    div()
                        .w_full()
                        .text_align(TextAlign::Center)
                        .truncate()
                        .text_size(px(3.5))
                        .line_height(px(4.5))
                        .text_color(rgba(0x334155FF))
                        .child(title.clone()),
                )
                .into_any_element()
        }
    }
}

fn render_thumbnail_paragraph(
    para: &PptParagraph,
    pt_scale: f32,
    no_wrap: bool,
) -> impl IntoElement {
    let text_align = match para.align {
        PptAlign::Left => TextAlign::Left,
        PptAlign::Center => TextAlign::Center,
        PptAlign::Right => TextAlign::Right,
    };
    let indent = (para.level as f32) * 14.0 * pt_scale;
    let max_font_pt = para
        .runs
        .iter()
        .map(|r| r.font_size_pt)
        .reduce(f32::max)
        .unwrap_or(14.0);
    let font_px = thumbnail_font_px(max_font_pt, pt_scale);
    let first_run = para.runs.first();
    let bold = first_run.is_some_and(|r| r.bold);
    let italic = first_run.is_some_and(|r| r.italic);
    let color = first_run
        .and_then(|r| r.color)
        .unwrap_or(PptColor::DARK_TEXT);

    let mut content = String::new();
    if let Some(bullet) = &para.bullet {
        content.push_str(bullet);
    }
    for run in &para.runs {
        content.push_str(&run.text);
    }

    div()
        .w_full()
        .pl(px(indent))
        .when(para.space_before_pt > 0.0, |d| {
            d.mt(px(para.space_before_pt * pt_scale))
        })
        .when(para.space_after_pt > 0.0, |d| {
            d.mb(px(para.space_after_pt * pt_scale))
        })
        .when(no_wrap, |d| d.whitespace_nowrap())
        .text_size(px(font_px))
        .line_height(px(font_px * para.line_spacing_mult.clamp(1.0, 1.35)))
        .text_align(text_align)
        .text_color(rgba(color.to_u32_rgba()))
        .when(bold, |d| d.font_weight(FontWeight::BOLD))
        .when(italic, |d| d.italic())
        .child(content)
}

#[allow(clippy::too_many_arguments)]
fn render_ppt_line(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    flip_h: bool,
    flip_v: bool,
    arrow_start: bool,
    arrow_end: bool,
    color: PptColor,
    thickness: f32,
    arrow_len: f32,
) -> impl IntoElement {
    let pad = (arrow_len + thickness + 2.0).ceil();
    let box_left = x - pad;
    let box_top = y - pad;
    let box_w = w + pad * 2.0;
    let box_h = h + pad * 2.0;

    let (sx, ex) = if flip_h { (w, 0.0) } else { (0.0, w) };
    let (sy, ey) = if flip_v { (h, 0.0) } else { (0.0, h) };
    let paint_color = rgba(color.to_u32_rgba());

    div()
        .absolute()
        .left(px(box_left))
        .top(px(box_top))
        .w(px(box_w.max(2.0)))
        .h(px(box_h.max(2.0)))
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let ox = f32::from(bounds.origin.x) + pad;
                    let oy = f32::from(bounds.origin.y) + pad;
                    let p0 = (ox + sx, oy + sy);
                    let p1 = (ox + ex, oy + ey);
                    let dx = p1.0 - p0.0;
                    let dy = p1.1 - p0.1;
                    let dist = (dx * dx + dy * dy).sqrt().max(0.001);
                    let ux = dx / dist;
                    let uy = dy / dist;

                    let line_p0 = if arrow_start {
                        (p0.0 + ux * (arrow_len * 0.6), p0.1 + uy * (arrow_len * 0.6))
                    } else {
                        p0
                    };
                    let line_p1 = if arrow_end {
                        (p1.0 - ux * (arrow_len * 0.6), p1.1 - uy * (arrow_len * 0.6))
                    } else {
                        p1
                    };

                    let mut stroke_path = PathBuilder::stroke(px(thickness));
                    stroke_path.move_to(point(px(line_p0.0), px(line_p0.1)));
                    stroke_path.line_to(point(px(line_p1.0), px(line_p1.1)));
                    if let Ok(path) = stroke_path.build() {
                        window.paint_path(path, paint_color);
                    }

                    let paint_head = |tip: (f32, f32), dir_x: f32, dir_y: f32, win: &mut Window| {
                        let base_x = tip.0 - dir_x * arrow_len;
                        let base_y = tip.1 - dir_y * arrow_len;
                        let half_w = arrow_len * 0.44;
                        let nx = -dir_y * half_w;
                        let ny = dir_x * half_w;
                        let mut head = PathBuilder::fill();
                        head.move_to(point(px(tip.0), px(tip.1)));
                        head.line_to(point(px(base_x + nx), px(base_y + ny)));
                        head.line_to(point(px(base_x - nx), px(base_y - ny)));
                        head.close();
                        if let Ok(path) = head.build() {
                            win.paint_path(path, paint_color);
                        }
                    };
                    if arrow_end {
                        paint_head(p1, ux, uy, window);
                    }
                    if arrow_start {
                        paint_head(p0, -ux, -uy, window);
                    }
                },
            )
            .size_full(),
        )
}

fn render_ppt_arrow_shape(
    dir: PptArrowDirection,
    fill: Option<PptColor>,
    stroke: Option<PptColor>,
    stroke_px: f32,
) -> impl IntoElement {
    let fill_col = fill.or(stroke).unwrap_or(PptColor::MUTED_TEXT);
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let x = f32::from(bounds.origin.x);
            let y = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width).max(2.0);
            let h = f32::from(bounds.size.height).max(2.0);
            let pts: [(f32, f32); 7] = match dir {
                PptArrowDirection::Right => {
                    let head = (w * 0.36).min(h * 0.75);
                    let sx = x + w - head;
                    [
                        (x, y + h * 0.25),
                        (sx, y + h * 0.25),
                        (sx, y),
                        (x + w, y + h * 0.5),
                        (sx, y + h),
                        (sx, y + h * 0.75),
                        (x, y + h * 0.75),
                    ]
                }
                PptArrowDirection::Left => {
                    let head = (w * 0.36).min(h * 0.75);
                    let sx = x + head;
                    [
                        (x + w, y + h * 0.25),
                        (sx, y + h * 0.25),
                        (sx, y),
                        (x, y + h * 0.5),
                        (sx, y + h),
                        (sx, y + h * 0.75),
                        (x + w, y + h * 0.75),
                    ]
                }
                PptArrowDirection::Down => {
                    let head = (h * 0.36).min(w * 0.75);
                    let sy = y + h - head;
                    [
                        (x + w * 0.25, y),
                        (x + w * 0.75, y),
                        (x + w * 0.75, sy),
                        (x + w, sy),
                        (x + w * 0.5, y + h),
                        (x, sy),
                        (x + w * 0.25, sy),
                    ]
                }
                PptArrowDirection::Up => {
                    let head = (h * 0.36).min(w * 0.75);
                    let sy = y + head;
                    [
                        (x + w * 0.25, y + h),
                        (x + w * 0.75, y + h),
                        (x + w * 0.75, sy),
                        (x + w, sy),
                        (x + w * 0.5, y),
                        (x, sy),
                        (x + w * 0.25, sy),
                    ]
                }
            };
            let mut body = PathBuilder::fill();
            body.move_to(point(px(pts[0].0), px(pts[0].1)));
            for &(px_x, px_y) in &pts[1..] {
                body.line_to(point(px(px_x), px(px_y)));
            }
            body.close();
            if let Ok(path) = body.build() {
                window.paint_path(path, rgba(fill_col.to_u32_rgba()));
            }
            if let Some(sc) = stroke {
                let mut outline = PathBuilder::stroke(px(stroke_px));
                outline.move_to(point(px(pts[0].0), px(pts[0].1)));
                for &(px_x, px_y) in &pts[1..] {
                    outline.line_to(point(px(px_x), px(px_y)));
                }
                outline.line_to(point(px(pts[0].0), px(pts[0].1)));
                if let Ok(path) = outline.build() {
                    window.paint_path(path, rgba(sc.to_u32_rgba()));
                }
            }
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}

fn render_ppt_table(
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    col_weights: &[f32],
    rows: &[PptTableRow],
    pt_scale: f32,
) -> impl IntoElement {
    let total_weight: f32 = col_weights.iter().copied().sum();
    let row_count = rows.len().max(1);
    let min_row_h = (h / row_count as f32).max(20.0);

    div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(w))
        .min_h(px(h))
        .rounded(px(3.0))
        .overflow_hidden()
        .border_1()
        .border_color(rgba(0xCBD5E1FF))
        .flex()
        .flex_col()
        .children(rows.iter().enumerate().map(|(r_ix, row)| {
            let mut col_cursor = 0usize;
            div()
                .w_full()
                .min_h(px(min_row_h))
                .when(r_ix > 0, |r| r.border_t_1().border_color(rgba(0xCBD5E1FF)))
                .flex()
                .children(row.cells.iter().enumerate().map(|(c_ix, cell)| {
                    let span = cell.grid_span.max(1);
                    let cell_w = if total_weight > 0.0 && col_cursor < col_weights.len() {
                        let end = (col_cursor + span).min(col_weights.len());
                        let sum: f32 = col_weights[col_cursor..end].iter().copied().sum();
                        Some(w * (sum / total_weight))
                    } else {
                        None
                    };
                    col_cursor += span;

                    let default_bg = if r_ix == 0 {
                        PptColor::rgb(0xE2, 0xE8, 0xF0)
                    } else if r_ix % 2 == 1 {
                        PptColor::WHITE
                    } else {
                        PptColor::rgb(0xF8, 0xFA, 0xFC)
                    };
                    let bg = cell.fill.unwrap_or(default_bg);

                    let mut cell_div = div()
                        .min_w_0()
                        .p(px((5.0 * pt_scale).clamp(3.0, 8.0)))
                        .bg(rgba(bg.to_u32_rgba()))
                        .when(c_ix > 0, |d| d.border_l_1().border_color(rgba(0xCBD5E1FF)))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap_0p5()
                        .overflow_hidden();

                    cell_div = match cell_w {
                        Some(cw) => cell_div.w(px(cw)).flex_shrink_0(),
                        None => cell_div.flex_1(),
                    };

                    cell_div.children(
                        cell.paragraphs
                            .iter()
                            .map(|p| render_ppt_paragraph(p, pt_scale, false)),
                    )
                }))
        }))
}

fn rect_to_px(rect: PptRect, canvas_w: f32, canvas_h: f32) -> (f32, f32, f32, f32) {
    (
        rect.x * canvas_w,
        rect.y * canvas_h,
        (rect.w * canvas_w).max(2.0),
        (rect.h * canvas_h).max(2.0),
    )
}

/// Computes `(canvas_w, canvas_h)` inside the stage viewport for either Fit (`None`) or
/// explicit zoom percentage (`Some(pct)`), scaling relative to `base_width_pt`.
pub(crate) fn compute_slide_canvas_size_with_base(
    stage_w: f32,
    stage_h: f32,
    aspect_ratio: f32,
    base_width_pt: f32,
    zoom_percent: Option<u16>,
) -> (f32, f32) {
    let aspect = aspect_ratio.clamp(0.5, 3.0);
    if let Some(pct) = zoom_percent {
        let scale = f32::from(pct.clamp(MIN_ZOOM_PERCENT, MAX_ZOOM_PERCENT)) / 100.0;
        let w = base_width_pt.clamp(240.0, 2000.0) * scale;
        return (w, w / aspect);
    }
    let avail_w = (stage_w - 40.0).max(280.0);
    let avail_h = (stage_h - 40.0).max(180.0);
    let by_w_h = avail_w / aspect;
    if by_w_h <= avail_h {
        (avail_w, by_w_h)
    } else {
        (avail_h * aspect, avail_h)
    }
}

#[cfg(test)]
pub(crate) fn compute_slide_canvas_size(
    stage_w: f32,
    stage_h: f32,
    aspect_ratio: f32,
    zoom_percent: Option<u16>,
) -> (f32, f32) {
    compute_slide_canvas_size_with_base(stage_w, stage_h, aspect_ratio, 960.0, zoom_percent)
}

fn toolbar_icon_btn(
    id: &'static str,
    ic: IconName,
    active: bool,
    disabled: bool,
    tooltip_text: &'static str,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(RADIUS_SM))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |d| {
            d.bg(c(BG_ACTIVE)).border_1().border_color(c(BORDER_STRONG))
        })
        .when(!active && !disabled, |d| d.hover(|s| s.bg(c(BG_HOVER))))
        .when(disabled, |d| d.opacity(0.4))
        .when(!disabled, |d| d.cursor_pointer())
        .tooltip(tip(tooltip_text))
        .child(icon(ic, 13.5).text_color(if active {
            c(TEXT_PRIMARY)
        } else {
            c(TEXT_SECONDARY)
        }))
}

fn slide_paper_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(0.0, 0.0, 0.0, 0.24),
        offset: point(px(0.0), px(8.0)),
        blur_radius: px(24.0),
        spread_radius: px(0.0),
        inset: false,
    }]
}

#[cfg(test)]
mod tests {
    use super::{
        THUMBNAIL_RAIL_DEFAULT_WIDTH, THUMBNAIL_RAIL_MAX_WIDTH, THUMBNAIL_RAIL_MIN_WIDTH,
        clamp_thumbnail_rail_width, compute_slide_canvas_size, compute_thumbnail_card_size,
        format_slide_tooltip, thumbnail_font_px,
    };

    #[test]
    fn fit_canvas_respects_both_width_and_height_constraints() {
        // Wide stage -> constrained by height
        let (w, h) = compute_slide_canvas_size(1400.0, 540.0, 16.0 / 9.0, None);
        assert!((h - 500.0).abs() < 0.5);
        assert!((w - 500.0 * 16.0 / 9.0).abs() < 1.0);

        // Tall narrow stage -> constrained by width
        let (w2, h2) = compute_slide_canvas_size(640.0, 900.0, 16.0 / 9.0, None);
        assert!((w2 - 600.0).abs() < 0.5);
        assert!((h2 - 600.0 * 9.0 / 16.0).abs() < 1.0);

        // Explicit zoom scales 960px base cleanly
        let (w3, h3) = compute_slide_canvas_size(640.0, 500.0, 16.0 / 9.0, Some(150));
        assert!((w3 - 1440.0).abs() < 0.5);
        assert!((h3 - 810.0).abs() < 0.5);
    }

    #[test]
    fn thumbnail_font_scales_proportionally_without_stage_min_floor() {
        let thumb_pt_scale = (THUMBNAIL_RAIL_DEFAULT_WIDTH - 24.0) / 960.0;
        let title_px = thumbnail_font_px(32.0, thumb_pt_scale);
        let body_px = thumbnail_font_px(14.0, thumb_pt_scale);
        assert!(title_px > 4.5 && title_px < 6.0);
        assert!(body_px >= 2.5 && body_px < title_px);
    }

    #[test]
    fn thumbnail_rail_width_clamps_and_cards_scale_proportionally() {
        assert_eq!(
            clamp_thumbnail_rail_width(80.0, 1200.0),
            THUMBNAIL_RAIL_MIN_WIDTH
        );
        assert_eq!(
            clamp_thumbnail_rail_width(600.0, 1200.0),
            THUMBNAIL_RAIL_MAX_WIDTH
        );
        // Narrow viewport reserves at least 320px for the main stage.
        assert_eq!(clamp_thumbnail_rail_width(350.0, 520.0), 200.0);

        let (w_narrow, h_narrow) = compute_thumbnail_card_size(176.0, 16.0 / 9.0);
        let (w_wide, h_wide) = compute_thumbnail_card_size(320.0, 16.0 / 9.0);
        assert!(w_wide > w_narrow && h_wide > h_narrow);
        assert!(((w_wide / h_wide) - 16.0 / 9.0).abs() < 0.05);
    }

    #[test]
    fn slide_tooltip_shows_full_title_or_page_number_fallback() {
        assert_eq!(
            format_slide_tooltip(1, Some("  VRRP 工作原理：先选出一个 MASTER  ")),
            "第 2 页 · VRRP 工作原理：先选出一个 MASTER"
        );
        assert_eq!(format_slide_tooltip(0, Some("   ")), "第 1 页");
        assert_eq!(format_slide_tooltip(2, None), "第 3 页");
    }
}
