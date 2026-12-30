//! Native PowerPoint (`.pptx` / `.ppsx` / `.ppt`) preview engine.
//!
//! Hybrid architecture:
//! 1. **Instant pure-Rust OOXML parser** ([`parse_pptx_file`]): parses slide dimensions, theme
//!    color schemes (with tint/shade/lumMod/lumOff transforms), slide master/layout placeholder
//!    geometry & backgrounds, grouped shapes, styled rich-text boxes, embedded media images,
//!    tables, chart summaries, and speaker notes with zero external dependencies.
//! 2. **High-fidelity 1:1 native slide renderer** ([`render_ppt_high_fidelity`]): lazily invokes
//!    installed local engines (Windows PowerPoint/WPS COM or LibreOffice; macOS/Linux LibreOffice
//!    with `pdftoppm`/PDFKit) to export pixel-accurate PNG slides with deterministic disk caching,
//!    including legacy binary `.ppt` decks.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use aio_platform::env::{configure_hidden_command, resolve_wsl_symlink_host_path};
use anyhow::{Context, Result, bail};
use roxmltree::{Document, Node};
use zip::ZipArchive;

use crate::paths::strip_windows_extended_prefix;

/// Maximum `.pptx` archive size read into memory for pure-Rust parsing (128 MiB).
const MAX_PPTX_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum single XML entry size inside a `.pptx` archive (16 MiB) — guards against zip bombs.
const MAX_XML_ENTRY_BYTES: usize = 16 * 1024 * 1024;
/// Maximum cumulative XML bytes decompressed across a single `.pptx` archive (128 MiB).
const MAX_TOTAL_XML_BYTES: usize = 128 * 1024 * 1024;
/// Maximum single embedded image extracted to disk cache (32 MiB).
const MAX_MEDIA_ENTRY_BYTES: usize = 32 * 1024 * 1024;
/// Maximum cumulative embedded media bytes extracted across a single `.pptx` archive (256 MiB).
const MAX_TOTAL_MEDIA_BYTES: usize = 256 * 1024 * 1024;
/// Maximum slide count parsed from a single presentation (guards against malformed decks).
const MAX_PPT_SLIDES: usize = 500;
/// Cap initial `Vec::with_capacity` when reading ZIP entries so forged ZIP headers cannot OOM.
const MAX_ZIP_INITIAL_ALLOC: usize = 64 * 1024;
/// Timeout for local Office / LibreOffice / PDF rasterization subprocesses.
const HD_RENDER_TIMEOUT: Duration = Duration::from_secs(45);
/// Bounded cache policy for `<temp>/aio-ppt-cache`.
const MAX_PPT_CACHE_BUCKETS: usize = 32;
const MAX_PPT_CACHE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Default PowerPoint widescreen (16:9) canvas in EMUs (`960 x 540 pt` at 12700 EMU/pt).
const DEFAULT_SLIDE_CX_EMU: f64 = 12_192_000.0;
const DEFAULT_SLIDE_CY_EMU: f64 = 6_858_000.0;
const EMUS_PER_PT: f64 = 12_700.0;

struct BudgetedZip<R> {
    inner: ZipArchive<R>,
    xml_remaining: usize,
    media_remaining: usize,
}

impl<R> BudgetedZip<R> {
    fn new(inner: ZipArchive<R>) -> Self {
        Self {
            inner,
            xml_remaining: MAX_TOTAL_XML_BYTES,
            media_remaining: MAX_TOTAL_MEDIA_BYTES,
        }
    }
}

#[derive(Clone, Copy)]
enum ZipBudgetKind {
    Xml,
    Media,
}

struct DirCleanupGuard(Option<PathBuf>);
impl DirCleanupGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}
impl Drop for DirCleanupGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PptFormat {
    Pptx,
    LegacyPpt,
}

/// Returns the PowerPoint format for `path`, if it has a supported presentation extension.
pub fn ppt_format_of(path: &Path) -> Option<PptFormat> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "pptx" | "ppsx" => Some(PptFormat::Pptx),
        "ppt" | "pps" => Some(PptFormat::LegacyPpt),
        _ => None,
    }
}

pub fn is_ppt_path(path: &Path) -> bool {
    ppt_format_of(path).is_some()
}

pub fn is_ppt_path_str(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let clean = trimmed.split('#').next().unwrap_or(trimmed);
    ppt_format_of(Path::new(clean)).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PptColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl PptColor {
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    pub const DARK_TEXT: Self = Self::rgb(30, 41, 59);
    pub const MUTED_TEXT: Self = Self::rgb(100, 116, 139);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_u32_rgba(self) -> u32 {
        ((self.r as u32) << 24)
            | ((self.g as u32) << 16)
            | ((self.b as u32) << 8)
            | (self.a as u32)
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        let h = hex.trim().trim_start_matches('#');
        if h.len() != 6 {
            return None;
        }
        let r = u8::from_str_radix(&h[0..2], 16).ok()?;
        let g = u8::from_str_radix(&h[2..4], 16).ok()?;
        let b = u8::from_str_radix(&h[4..6], 16).ok()?;
        Some(Self::rgb(r, g, b))
    }

    /// Relative luminance (`0.0..=1.0`) for picking high-contrast default text colors.
    pub fn is_dark(self) -> bool {
        let lum =
            0.2126 * (self.r as f32) + 0.7152 * (self.g as f32) + 0.0722 * (self.b as f32);
        lum < 128.0
    }
}

/// Normalized bounding rectangle relative to the slide canvas (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PptRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PptRect {
    pub fn is_visible(self) -> bool {
        self.w > 0.0005 && self.h > 0.0005
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PptAlign {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PptVerticalAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

/// Text body margins in PowerPoint points (`<a:bodyPr lIns/rIns/tIns/bIns>`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PptTextInsets {
    pub left_pt: f32,
    pub right_pt: f32,
    pub top_pt: f32,
    pub bottom_pt: f32,
}

impl Default for PptTextInsets {
    fn default() -> Self {
        // OOXML ECMA-376 default insets: 0.1 in left/right (7.2 pt), 0.05 in top/bottom (3.6 pt).
        Self {
            left_pt: 7.2,
            right_pt: 7.2,
            top_pt: 3.6,
            bottom_pt: 3.6,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PptArrowDirection {
    Right,
    Left,
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PptShapeKind {
    #[default]
    Rect,
    RoundRect,
    Ellipse,
    Line {
        flip_h: bool,
        flip_v: bool,
        arrow_start: bool,
        arrow_end: bool,
    },
    Arrow(PptArrowDirection),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptRun {
    pub text: String,
    pub font_size_pt: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: Option<PptColor>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptParagraph {
    pub align: PptAlign,
    pub level: u8,
    pub bullet: Option<String>,
    pub space_before_pt: f32,
    pub space_after_pt: f32,
    pub line_spacing_mult: f32,
    pub runs: Vec<PptRun>,
}

impl PptParagraph {
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for run in &self.runs {
            out.push_str(&run.text);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptTableCell {
    pub paragraphs: Vec<PptParagraph>,
    pub fill: Option<PptColor>,
    pub grid_span: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptTableRow {
    pub cells: Vec<PptTableCell>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PptElement {
    Shape {
        rect: PptRect,
        kind: PptShapeKind,
        fill: Option<PptColor>,
        stroke: Option<PptColor>,
        stroke_pt: f32,
        vertical_align: PptVerticalAlign,
        insets: PptTextInsets,
        no_wrap: bool,
        paragraphs: Vec<PptParagraph>,
    },
    Image {
        rect: PptRect,
        path: PathBuf,
    },
    Table {
        rect: PptRect,
        col_weights: Vec<f32>,
        rows: Vec<PptTableRow>,
    },
    ChartPlaceholder {
        rect: PptRect,
        title: String,
        series_summary: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum PptBackground {
    Solid(PptColor),
    Image(PathBuf),
}

impl Default for PptBackground {
    fn default() -> Self {
        Self::Solid(PptColor::WHITE)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptSlide {
    pub index: usize,
    pub title: String,
    pub background: PptBackground,
    pub elements: Vec<PptElement>,
    pub notes: Option<String>,
    pub has_images: bool,
    pub has_tables: bool,
    pub has_charts: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PptDeck {
    pub slide_width_pt: f32,
    pub slide_height_pt: f32,
    pub slides: Vec<PptSlide>,
}

impl PptDeck {
    pub fn aspect_ratio(&self) -> f32 {
        if self.slide_height_pt <= 1.0 {
            16.0 / 9.0
        } else {
            (self.slide_width_pt / self.slide_height_pt).clamp(0.5, 3.0)
        }
    }
}

/// Parses a `.pptx` / `.ppsx` deck from disk into a structured [`PptDeck`] and extracts embedded
/// slide images into a deterministic local cache directory.
pub fn parse_pptx_file(path: &Path) -> Result<PptDeck> {
    let effective = resolve_wsl_symlink_host_path(path);
    let meta =
        fs::metadata(&effective).with_context(|| format!("无法访问 PPT 文件: {}", path.display()))?;
    if !meta.is_file() {
        bail!("不是普通文件: {}", path.display());
    }
    if meta.len() > MAX_PPTX_BYTES {
        bail!(
            "PPT 文件过大 ({:.1} MiB)，超过 128 MiB 解析限制",
            meta.len() as f64 / (1024.0 * 1024.0)
        );
    }

    let cache_dir = ppt_cache_root_for_file(&effective, &meta)?;
    let media_dir = cache_dir.join("media");
    let file = File::open(&effective)
        .with_context(|| format!("无法打开 PPT 文件: {}", path.display()))?;
    let archive =
        ZipArchive::new(file).with_context(|| "文件不是有效的 PPTX 压缩包（可能已损坏或加密）")?;
    let mut budgeted = BudgetedZip::new(archive);

    parse_pptx_archive(&mut budgeted, Some(&media_dir))
}

/// Parses a `.pptx` from raw in-memory bytes (used by tests and callers without disk media cache).
pub fn parse_pptx_bytes(bytes: &[u8], media_dir: Option<&Path>) -> Result<PptDeck> {
    if bytes.len() as u64 > MAX_PPTX_BYTES {
        bail!(
            "PPT 数据过大 ({:.1} MiB)，超过 128 MiB 解析限制",
            bytes.len() as f64 / (1024.0 * 1024.0)
        );
    }
    let archive = ZipArchive::new(Cursor::new(bytes))
        .with_context(|| "内容不是有效的 PPTX 压缩包")?;
    let mut budgeted = BudgetedZip::new(archive);
    parse_pptx_archive(&mut budgeted, media_dir)
}

fn parse_pptx_archive<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    media_dir: Option<&Path>,
) -> Result<PptDeck> {
    let pres_xml = read_zip_text(archive, "ppt/presentation.xml")
        .context("缺少 ppt/presentation.xml，无法识别为 PPTX 演示文稿")?;
    let pres_rels = parse_relationships(archive, "ppt/_rels/presentation.xml.rels");

    let pres_doc = Document::parse(&pres_xml).context("解析 ppt/presentation.xml 失败")?;
    let (slide_cx, slide_cy) = parse_slide_size(&pres_doc);
    let mut slide_targets = parse_slide_order(&pres_doc, &pres_rels);
    if slide_targets.len() > MAX_PPT_SLIDES {
        slide_targets.truncate(MAX_PPT_SLIDES);
    }

    let theme_colors = parse_theme_colors(archive, &pres_rels);
    let mut extracted_media: HashMap<String, PathBuf> = HashMap::new();
    let mut layout_cache: HashMap<String, LayoutInfo> = HashMap::new();
    let mut master_cache: HashMap<String, MasterInfo> = HashMap::new();

    let mut slides = Vec::with_capacity(slide_targets.len());
    for (idx, slide_path) in slide_targets.iter().enumerate() {
        let Some(slide_xml) = read_zip_text(archive, slide_path).ok() else {
            continue;
        };
        let rels_path = rels_path_for_part(slide_path);
        let slide_rels = parse_relationships(archive, &rels_path);

        // Resolve layout & master inheritance for placeholder frames and slide background
        // without cloning cached `LayoutInfo` / `MasterInfo` per slide.
        let layout_target = slide_rels
            .values()
            .find(|r| r.rel_type.ends_with("/slideLayout"))
            .map(|r| resolve_zip_target(slide_path, &r.target));

        let master_target = if let Some(ref lp) = layout_target {
            if !layout_cache.contains_key(lp) {
                let info = parse_layout_info(
                    archive,
                    lp,
                    &theme_colors,
                    media_dir,
                    &mut extracted_media,
                );
                layout_cache.insert(lp.clone(), info);
            }
            let mp = layout_cache.get(lp).and_then(|l| l.master_path.clone());
            if let Some(ref mpath) = mp
                && !master_cache.contains_key(mpath)
            {
                let mi = parse_master_info(
                    archive,
                    mpath,
                    &theme_colors,
                    media_dir,
                    &mut extracted_media,
                );
                master_cache.insert(mpath.clone(), mi);
            }
            mp
        } else {
            None
        };
        let layout_info = layout_target.as_deref().and_then(|lp| layout_cache.get(lp));
        let master_info = master_target.as_deref().and_then(|mp| master_cache.get(mp));

        let Ok(slide_doc) = Document::parse(&slide_xml) else {
            continue;
        };
        let background = extract_background(
            &slide_doc,
            slide_path,
            &slide_rels,
            &theme_colors,
            archive,
            media_dir,
            &mut extracted_media,
        )
        .or_else(|| layout_info.and_then(|l| l.background.clone()))
        .or_else(|| master_info.and_then(|m| m.background.clone()))
        .unwrap_or_default();

        let dark_bg = match &background {
            PptBackground::Solid(c) => c.is_dark(),
            PptBackground::Image(_) => false,
        };

        let mut elements = Vec::new();
        let mut title = String::new();
        if let Some(sp_tree) = slide_doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "spTree")
        {
            let ctx = SlideParseCtx {
                slide_path,
                slide_rels: &slide_rels,
                theme: &theme_colors,
                layout: layout_info,
                master: master_info,
                slide_cx,
                slide_cy,
                dark_bg,
            };
            collect_sp_tree_elements(
                sp_tree,
                Transform2D::identity(slide_cx, slide_cy),
                &ctx,
                archive,
                media_dir,
                &mut extracted_media,
                &mut elements,
                &mut title,
            );
        }

        if title.is_empty() {
            title = infer_slide_title(&elements)
                .unwrap_or_else(|| format!("第 {} 页", idx + 1));
        }

        let notes = slide_rels
            .values()
            .find(|r| r.rel_type.ends_with("/notesSlide"))
            .map(|r| resolve_zip_target(slide_path, &r.target))
            .and_then(|np| parse_notes_slide(archive, &np));

        let has_images = elements.iter().any(|e| matches!(e, PptElement::Image { .. }));
        let has_tables = elements.iter().any(|e| matches!(e, PptElement::Table { .. }));
        let has_charts = elements
            .iter()
            .any(|e| matches!(e, PptElement::ChartPlaceholder { .. }));

        slides.push(PptSlide {
            index: idx,
            title,
            background,
            elements,
            notes,
            has_images,
            has_tables,
            has_charts,
        });
    }

    if slides.is_empty() {
        bail!("未在演示文稿中解析到任何幻灯片页面");
    }

    Ok(PptDeck {
        slide_width_pt: (slide_cx / EMUS_PER_PT) as f32,
        slide_height_pt: (slide_cy / EMUS_PER_PT) as f32,
        slides,
    })
}

/// Renders every slide of a `.pptx` or legacy `.ppt` file into crisp 1:1 PNG images using a local
/// native engine, caching results on disk keyed by `(path, mtime, file_size)`.
pub fn render_ppt_high_fidelity(path: &Path) -> Result<Vec<PathBuf>> {
    let effective = resolve_wsl_symlink_host_path(path);
    let meta =
        fs::metadata(&effective).with_context(|| format!("无法访问 PPT 文件: {}", path.display()))?;
    if !meta.is_file() {
        bail!("不是普通文件: {}", path.display());
    }

    let cache_dir = ppt_cache_root_for_file(&effective, &meta)?;
    let slides_dir = cache_dir.join("hd-slides");
    let cached = collect_sorted_pngs(&slides_dir);
    if !cached.is_empty() {
        return Ok(cached);
    }

    static HD_STAGING_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = HD_STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let staging_dir = cache_dir.join(format!("hd-staging-{}-{seq}", std::process::id()));
    fs::create_dir_all(&staging_dir).context("创建高保真渲染临时目录失败")?;
    let mut staging_guard = DirCleanupGuard(Some(staging_dir.clone()));

    let render_result = render_via_available_engine(&effective, &staging_dir);
    match render_result {
        Ok(pngs) if !pngs.is_empty() => {
            if fs::rename(&staging_dir, &slides_dir).is_ok() {
                staging_guard.disarm();
            } else if collect_sorted_pngs(&slides_dir).is_empty() {
                let _ = fs::remove_dir_all(&slides_dir);
                if fs::rename(&staging_dir, &slides_dir).is_ok() {
                    staging_guard.disarm();
                } else {
                    fs::create_dir_all(&slides_dir)?;
                    for src in pngs {
                        if let Some(name) = src.file_name() {
                            fs::copy(&src, slides_dir.join(name))
                                .context("复制高保真幻灯片缓存失败")?;
                        }
                    }
                }
            }
            let final_pngs = collect_sorted_pngs(&slides_dir);
            if final_pngs.is_empty() {
                bail!("高保真引擎已完成转换，但未生成幻灯片图片");
            }
            Ok(final_pngs)
        }
        Ok(_) => bail!("高保真引擎未能导出任何幻灯片图片"),
        Err(err) => Err(err),
    }
}

fn render_via_available_engine(input_path: &Path, out_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut errors: Vec<String> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        // On Windows, PowerPoint / WPS COM exports 1:1 native PNG slides with exact Office fonts
        // and no intermediate PDF rasterizer dependency. Try LibreOffice next if Office COM fails.
        match render_via_windows_office_com(input_path, out_dir) {
            Ok(pngs) if !pngs.is_empty() => return Ok(pngs),
            Ok(_) => errors.push("PowerPoint/WPS COM 未导出页面".to_owned()),
            Err(e) => errors.push(format!("PowerPoint/WPS: {e}")),
        }
    }

    if let Some(soffice) = find_soffice_binary() {
        match render_via_libreoffice(&soffice, input_path, out_dir) {
            Ok(pngs) if !pngs.is_empty() => return Ok(pngs),
            Ok(_) => errors.push("LibreOffice 未生成页面图片".to_owned()),
            Err(e) => errors.push(format!("LibreOffice: {e}")),
        }
    } else {
        errors.push("未检测到 LibreOffice (soffice)".to_owned());
    }

    bail!(
        "当前设备未检测到可用的高保真 PPT 渲染引擎（{}）。可安装 LibreOffice（或 Windows 安装 PowerPoint / WPS），或点击右上角「外部打开」。",
        errors.join("；")
    )
}

fn find_soffice_binary() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/Applications/LibreOffice.app/Contents/MacOS/soffice",
            "/opt/homebrew/bin/soffice",
            "/usr/local/bin/soffice",
            "soffice",
        ]
    } else if cfg!(target_os = "windows") {
        &[
            r"C:\Program Files\LibreOffice\program\soffice.exe",
            r"C:\Program Files (x86)\LibreOffice\program\soffice.exe",
            "soffice.exe",
            "soffice",
        ]
    } else {
        &["soffice", "libreoffice", "/usr/bin/soffice", "/usr/local/bin/soffice"]
    };

    for cand in candidates {
        let p = Path::new(cand);
        if p.is_absolute() {
            if p.is_file() {
                return Some(p.to_path_buf());
            }
            continue;
        }
        if let Some(found) = find_in_path(cand) {
            return Some(found);
        }
    }
    None
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Runs a headless conversion subprocess with `Stdio::null()` stdin, hidden console on Windows,
/// bounded pipe draining, and a hard timeout that kills & reaps stuck processes.
fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
    label: &str,
) -> Result<std::process::Output> {
    configure_hidden_command(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("启动 {label} 失败"))?;

    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.by_ref().take(512 * 1024).read_to_end(&mut buf);
            let mut sink = std::io::sink();
            let _ = std::io::copy(&mut pipe, &mut sink);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.by_ref().take(512 * 1024).read_to_end(&mut buf);
            let mut sink = std::io::sink();
            let _ = std::io::copy(&mut pipe, &mut sink);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{label} 执行超时（超过 {} 秒）", timeout.as_secs());
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err).with_context(|| format!("等待 {label} 退出失败"));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

fn render_via_libreoffice(soffice: &Path, input_path: &Path, out_dir: &Path) -> Result<Vec<PathBuf>> {
    let pdf_dir = out_dir.join("pdf");
    let profile_dir = out_dir.join("lo-profile");
    fs::create_dir_all(&pdf_dir)?;
    fs::create_dir_all(&profile_dir)?;

    let clean_input = PathBuf::from(strip_windows_extended_prefix(&input_path.to_string_lossy()));
    // Copy to a short ASCII local filename inside staging dir so LibreOffice never stumbles on
    // WSL UNC paths or non-ASCII edge cases on Windows.
    let ext = clean_input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("pptx");
    let local_input = out_dir.join(format!("deck.{ext}"));
    fs::copy(&clean_input, &local_input).context("复制演示文稿到临时目录失败")?;

    let profile_url = file_url_for_path(&profile_dir);
    let mut cmd = Command::new(soffice);
    cmd.arg(format!("-env:UserInstallation={profile_url}"))
        .arg("--headless")
        .arg("--norestore")
        .arg("--nolockcheck")
        .arg("--convert-to")
        .arg("pdf")
        .arg("--outdir")
        .arg(&pdf_dir)
        .arg(&local_input);
    let output = run_command_with_timeout(&mut cmd, HD_RENDER_TIMEOUT, "LibreOffice")?;
    let _ = fs::remove_file(&local_input);
    let _ = fs::remove_dir_all(&profile_dir);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("LibreOffice 转换 PDF 失败: {}", stderr.trim());
    }

    let pdf_path = pdf_dir.join("deck.pdf");
    if !pdf_path.is_file() {
        bail!("LibreOffice 未输出 deck.pdf");
    }

    let pngs = rasterize_pdf_to_pngs(&pdf_path, out_dir)?;
    let _ = fs::remove_dir_all(&pdf_dir);
    Ok(pngs)
}

fn rasterize_pdf_to_pngs(pdf_path: &Path, out_dir: &Path) -> Result<Vec<PathBuf>> {
    let mut errors = Vec::new();
    // 1. Prefer `pdftoppm` (poppler-utils) if installed on any OS.
    if let Some(pdftoppm) = find_in_path(if cfg!(windows) { "pdftoppm.exe" } else { "pdftoppm" })
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| PathBuf::from("/opt/homebrew/bin/pdftoppm"))
                .filter(|p| p.is_file())
        })
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| PathBuf::from("/usr/local/bin/pdftoppm"))
                .filter(|p| p.is_file())
        })
    {
        let prefix = out_dir.join("slide");
        let mut cmd = Command::new(pdftoppm);
        cmd.arg("-png")
            .arg("-r")
            .arg("150")
            .arg(pdf_path)
            .arg(&prefix);
        match run_command_with_timeout(&mut cmd, HD_RENDER_TIMEOUT, "pdftoppm") {
            Ok(out) if out.status.success() => {
                let pngs = collect_sorted_pngs(out_dir);
                if !pngs.is_empty() {
                    return Ok(pngs);
                }
                errors.push("pdftoppm 未输出图片".to_owned());
            }
            Ok(out) => errors.push(format!(
                "pdftoppm: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => errors.push(format!("pdftoppm: {err}")),
        }
    }

    // 2. macOS built-in fallback: CoreGraphics / PDFKit via `swift` (ships on macOS without poppler).
    #[cfg(target_os = "macos")]
    {
        let script = r#"
import Foundation
import PDFKit
import AppKit

let args = CommandLine.arguments
guard args.count >= 3 else { exit(2) }
let pdfUrl = URL(fileURLWithPath: args[1])
let outDir = URL(fileURLWithPath: args[2])
guard let doc = PDFDocument(url: pdfUrl) else { exit(3) }
for i in 0..<doc.pageCount {
    guard let page = doc.page(at: i) else { continue }
    let bounds = page.bounds(for: .mediaBox)
    let scale: CGFloat = 2.0
    let w = max(Int(bounds.width * scale), 1)
    let h = max(Int(bounds.height * scale), 1)
    guard let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: h,
        bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
    ) else { continue }
    NSGraphicsContext.saveGraphicsState()
    if let ctx = NSGraphicsContext(bitmapImageRep: rep) {
        NSGraphicsContext.current = ctx
        let cg = ctx.cgContext
        cg.setFillColor(NSColor.white.cgColor)
        cg.fill(CGRect(x: 0, y: 0, width: CGFloat(w), height: CGFloat(h)))
        cg.scaleBy(x: scale, y: scale)
        page.draw(with: .mediaBox, to: cg)
    }
    NSGraphicsContext.restoreGraphicsState()
    if let data = rep.representation(using: .png, properties: [:]) {
        let name = String(format: "slide-%03d.png", i + 1)
        try? data.write(to: outDir.appendingPathComponent(name))
    }
}
"#;
        let mut cmd = Command::new("swift");
        cmd.arg("-e").arg(script).arg(pdf_path).arg(out_dir);
        match run_command_with_timeout(&mut cmd, HD_RENDER_TIMEOUT, "macOS PDFKit") {
            Ok(out) if out.status.success() => {
                let pngs = collect_sorted_pngs(out_dir);
                if !pngs.is_empty() {
                    return Ok(pngs);
                }
                errors.push("macOS PDFKit 未输出图片".to_owned());
            }
            Ok(out) => errors.push(format!(
                "macOS PDFKit: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => errors.push(format!("macOS PDFKit: {err}")),
        }
    }

    // 3. Fallback to `mutool` (MuPDF) if installed.
    if let Some(mutool) = find_in_path(if cfg!(windows) { "mutool.exe" } else { "mutool" }) {
        let pattern = out_dir.join("slide-%03d.png");
        let mut cmd = Command::new(mutool);
        cmd.arg("draw")
            .arg("-r")
            .arg("150")
            .arg("-o")
            .arg(&pattern)
            .arg(pdf_path);
        match run_command_with_timeout(&mut cmd, HD_RENDER_TIMEOUT, "mutool") {
            Ok(out) if out.status.success() => {
                let pngs = collect_sorted_pngs(out_dir);
                if !pngs.is_empty() {
                    return Ok(pngs);
                }
                errors.push("mutool 未输出图片".to_owned());
            }
            Ok(out) => errors.push(format!(
                "mutool: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )),
            Err(err) => errors.push(format!("mutool: {err}")),
        }
    }

    if errors.is_empty() {
        bail!("未找到 PDF 转图片工具（请安装 poppler / pdftoppm）")
    }
    bail!("PDF 转图片失败（{}）", errors.join("；"))
}

#[cfg(target_os = "windows")]
fn render_via_windows_office_com(input_path: &Path, out_dir: &Path) -> Result<Vec<PathBuf>> {
    let clean_input = PathBuf::from(strip_windows_extended_prefix(&input_path.to_string_lossy()));
    let ext = clean_input
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("pptx");
    // Stage onto Windows local disk so Office/WPS COM never fails on WSL UNC paths.
    let local_input = out_dir.join(format!("deck.{ext}"));
    fs::copy(&clean_input, &local_input).context("复制演示文稿到本地临时目录失败")?;

    let export_dir = out_dir.join("com-export");
    fs::create_dir_all(&export_dir)?;

    let ps_script = r#"
param([string]$InputFile, [string]$OutDir)
$ErrorActionPreference = 'Stop'
$app = $null
foreach ($prog in @('PowerPoint.Application', 'KWPP.Application', 'Wpp.Application')) {
    try {
        $app = New-Object -ComObject $prog
        break
    } catch {}
}
if ($null -eq $app) {
    throw '未检测到 Microsoft PowerPoint 或 WPS 演示'
}
$pres = $null
try {
    $pres = $app.Presentations.Open($InputFile, $true, $false, $false)
    $sw = [double]$pres.PageSetup.SlideWidth
    $sh = [double]$pres.PageSetup.SlideHeight
    if ($sw -gt 1 -and $sh -gt 1) {
        $w = 1600
        $h = [int][Math]::Max(200, [Math]::Round($w * $sh / $sw))
        $pres.Export($OutDir, 'PNG', $w, $h)
    } else {
        $pres.Export($OutDir, 'PNG')
    }
} finally {
    if ($null -ne $pres) { try { $pres.Close() } catch {} }
    try {
        if ($app.Presentations.Count -eq 0) { $app.Quit() }
    } catch {}
}
"#;
    let script_path = out_dir.join("export_ppt.ps1");
    fs::write(&script_path, ps_script)?;

    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-InputFormat",
        "None",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(&script_path)
    .arg(&local_input)
    .arg(&export_dir);
    let output = run_command_with_timeout(&mut cmd, HD_RENDER_TIMEOUT, "PowerShell COM 导出 PPT")?;

    let _ = fs::remove_file(&script_path);
    let _ = fs::remove_file(&local_input);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("{}", stderr.trim());
    }

    let exported = collect_sorted_pngs(&export_dir);
    for (idx, src) in exported.iter().enumerate() {
        let dst = out_dir.join(format!("slide-{:03}.png", idx + 1));
        fs::rename(src, &dst)
            .or_else(|_| fs::copy(src, &dst).map(|_| ()))
            .with_context(|| format!("整理导出的第 {} 页幻灯片失败", idx + 1))?;
    }
    let _ = fs::remove_dir_all(&export_dir);
    Ok(collect_sorted_pngs(out_dir))
}

fn file_url_for_path(path: &Path) -> String {
    let clean = strip_windows_extended_prefix(&path.to_string_lossy());
    let normalized = clean.replace('\\', "/");
    if normalized.starts_with('/') {
        format!("file://{normalized}")
    } else {
        format!("file:///{normalized}")
    }
}

fn ppt_cache_root_for_file(path: &Path, meta: &fs::Metadata) -> Result<PathBuf> {
    let mut hasher = DefaultHasher::new();
    path.to_string_lossy().hash(&mut hasher);
    meta.len().hash(&mut hasher);
    let mtime_ms = ide_vfs::mtime_ms(meta).to_bits();
    mtime_ms.hash(&mut hasher);
    let key = format!("{:016x}", hasher.finish());
    let cache_base = std::env::temp_dir().join("aio-ppt-cache");
    let root = cache_base.join(&key);
    fs::create_dir_all(&root).context("创建 PPT 预览缓存目录失败")?;
    prune_ppt_cache_buckets(&cache_base, &key);
    Ok(root)
}

fn dir_size_bounded(dir: &Path, depth: usize) -> u64 {
    if depth > 3 {
        return 0;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.is_dir() {
            total = total.saturating_add(dir_size_bounded(&entry.path(), depth + 1));
        }
    }
    total
}

fn prune_ppt_cache_buckets(cache_base: &Path, keep_key: &str) {
    let Ok(rd) = fs::read_dir(cache_base) else {
        return;
    };
    let mut kept_bytes = 0u64;
    let mut buckets: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let size = dir_size_bounded(&p, 0);
        if p.file_name().and_then(|n| n.to_str()) == Some(keep_key) {
            kept_bytes = kept_bytes.saturating_add(size);
            continue;
        }
        let mtime = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .unwrap_or(UNIX_EPOCH);
        buckets.push((mtime, size, p));
    }
    let mut total_bytes = kept_bytes.saturating_add(buckets.iter().map(|(_, s, _)| *s).sum());
    if buckets.len() < MAX_PPT_CACHE_BUCKETS && total_bytes <= MAX_PPT_CACHE_TOTAL_BYTES {
        return;
    }
    buckets.sort_by_key(|(mtime, _, _)| *mtime);
    let mut remaining = buckets.len();
    for (_, size, old_dir) in buckets {
        if remaining < MAX_PPT_CACHE_BUCKETS && total_bytes <= MAX_PPT_CACHE_TOTAL_BYTES {
            break;
        }
        let _ = fs::remove_dir_all(old_dir);
        remaining = remaining.saturating_sub(1);
        total_bytes = total_bytes.saturating_sub(size);
    }
}

fn collect_sorted_pngs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        })
        .collect();
    // Sort naturally by numeric suffix so `Slide2.PNG` comes before `Slide10.PNG`.
    files.sort_by_key(|p| {
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let digits: String = stem.chars().filter(|c| c.is_ascii_digit()).collect();
        let num = digits.parse::<u64>().unwrap_or(u64::MAX);
        (num, stem.to_ascii_lowercase())
    });
    files
}

// ============================================================================
// OOXML Parsing Helpers
// ============================================================================

#[derive(Debug, Clone)]
struct Relationship {
    rel_type: String,
    target: String,
}

#[derive(Debug, Clone, Default)]
struct PlaceholderFrame {
    x: f64,
    y: f64,
    cx: f64,
    cy: f64,
    default_font_pt: Option<f32>,
}

#[derive(Debug, Clone, Default)]
struct LayoutInfo {
    background: Option<PptBackground>,
    placeholders_by_idx: HashMap<String, PlaceholderFrame>,
    placeholders_by_type: HashMap<String, PlaceholderFrame>,
    master_path: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct MasterInfo {
    background: Option<PptBackground>,
    placeholders_by_type: HashMap<String, PlaceholderFrame>,
}

#[derive(Debug, Clone, Copy)]
struct Transform2D {
    offset_x: f64,
    offset_y: f64,
    scale_x: f64,
    scale_y: f64,
    child_origin_x: f64,
    child_origin_y: f64,
}

impl Transform2D {
    fn identity(_slide_cx: f64, _slide_cy: f64) -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            child_origin_x: 0.0,
            child_origin_y: 0.0,
        }
    }

    fn map_emu_rect(self, x: f64, y: f64, cx: f64, cy: f64, slide_cx: f64, slide_cy: f64) -> PptRect {
        let gx = self.offset_x + (x - self.child_origin_x) * self.scale_x;
        let gy = self.offset_y + (y - self.child_origin_y) * self.scale_y;
        let gw = cx * self.scale_x;
        let gh = cy * self.scale_y;
        PptRect {
            x: (gx / slide_cx) as f32,
            y: (gy / slide_cy) as f32,
            w: (gw / slide_cx) as f32,
            h: (gh / slide_cy) as f32,
        }
    }

    fn compose_group(
        self,
        outer: (f64, f64, f64, f64),
        child: (f64, f64, f64, f64),
    ) -> Self {
        let (gx, gy, gcx, gcy) = outer;
        let (ch_x, ch_y, ch_cx, ch_cy) = child;
        let mapped_x = self.offset_x + (gx - self.child_origin_x) * self.scale_x;
        let mapped_y = self.offset_y + (gy - self.child_origin_y) * self.scale_y;
        let mapped_cx = gcx * self.scale_x;
        let mapped_cy = gcy * self.scale_y;
        let sx = if ch_cx.abs() > 1.0 {
            mapped_cx / ch_cx
        } else {
            self.scale_x
        };
        let sy = if ch_cy.abs() > 1.0 {
            mapped_cy / ch_cy
        } else {
            self.scale_y
        };
        Self {
            offset_x: mapped_x,
            offset_y: mapped_y,
            scale_x: sx,
            scale_y: sy,
            child_origin_x: ch_x,
            child_origin_y: ch_y,
        }
    }
}

struct SlideParseCtx<'a> {
    slide_path: &'a str,
    slide_rels: &'a HashMap<String, Relationship>,
    theme: &'a HashMap<String, PptColor>,
    layout: Option<&'a LayoutInfo>,
    master: Option<&'a MasterInfo>,
    slide_cx: f64,
    slide_cy: f64,
    dark_bg: bool,
}

fn read_zip_bytes<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    name: &str,
    max_bytes: usize,
    kind: ZipBudgetKind,
) -> Result<Vec<u8>> {
    let remaining = match kind {
        ZipBudgetKind::Xml => archive.xml_remaining,
        ZipBudgetKind::Media => archive.media_remaining,
    };
    let effective_max = max_bytes.min(remaining);
    if effective_max == 0 {
        bail!("PPTX 压缩包累计解压体积超过安全上限");
    }
    let mut entry = archive
        .inner
        .by_name(name)
        .with_context(|| format!("ZIP 中缺少 {name}"))?;
    // Cap initial allocation so a forged ZIP header claiming gigabytes never triggers OOM.
    let cap = (entry.size() as usize)
        .min(effective_max)
        .min(MAX_ZIP_INITIAL_ALLOC);
    let mut buf = Vec::with_capacity(cap);
    entry
        .by_ref()
        .take((effective_max + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > effective_max {
        bail!("ZIP 条目 {name} 超过大小上限");
    }
    match kind {
        ZipBudgetKind::Xml => archive.xml_remaining = archive.xml_remaining.saturating_sub(buf.len()),
        ZipBudgetKind::Media => {
            archive.media_remaining = archive.media_remaining.saturating_sub(buf.len())
        }
    }
    Ok(buf)
}

fn read_zip_text<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    name: &str,
) -> Result<String> {
    let bytes = read_zip_bytes(archive, name, MAX_XML_ENTRY_BYTES, ZipBudgetKind::Xml)?;
    String::from_utf8(bytes).or_else(|e| Ok(String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

fn rels_path_for_part(part_path: &str) -> String {
    match part_path.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part_path}.rels"),
    }
}

fn resolve_zip_target(base_part: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_owned();
    }
    let mut stack: Vec<&str> = base_part
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    stack.join("/")
}

fn parse_relationships<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    rels_path: &str,
) -> HashMap<String, Relationship> {
    let mut map = HashMap::new();
    let Ok(xml) = read_zip_text(archive, rels_path) else {
        return map;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return map;
    };
    for node in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
    {
        if let (Some(id), Some(target)) = (node.attribute("Id"), node.attribute("Target")) {
            let rel_type = node.attribute("Type").unwrap_or("").to_owned();
            map.insert(
                id.to_owned(),
                Relationship {
                    rel_type,
                    target: target.to_owned(),
                },
            );
        }
    }
    map
}

fn parse_slide_size(pres_doc: &Document) -> (f64, f64) {
    if let Some(sz) = pres_doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "sldSz")
    {
        let cx = sz
            .attribute("cx")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(DEFAULT_SLIDE_CX_EMU);
        let cy = sz
            .attribute("cy")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(DEFAULT_SLIDE_CY_EMU);
        return (cx, cy);
    }
    (DEFAULT_SLIDE_CX_EMU, DEFAULT_SLIDE_CY_EMU)
}

fn parse_slide_order(pres_doc: &Document, pres_rels: &HashMap<String, Relationship>) -> Vec<String> {
    let mut paths = Vec::new();
    for node in pres_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sldId")
    {
        let rid = node
            .attributes()
            .find(|a| a.name() == "id" && a.namespace().is_some())
            .or_else(|| node.attributes().find(|a| a.name() == "r:id"))
            .map(|a| a.value());
        if let Some(rid) = rid
            && let Some(rel) = pres_rels.get(rid)
        {
            paths.push(resolve_zip_target("ppt/presentation.xml", &rel.target));
        }
    }
    paths
}

fn parse_theme_colors<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    pres_rels: &HashMap<String, Relationship>,
) -> HashMap<String, PptColor> {
    let mut map = default_office_theme_colors();
    let theme_path = pres_rels
        .values()
        .find(|r| r.rel_type.ends_with("/theme"))
        .map(|r| resolve_zip_target("ppt/presentation.xml", &r.target))
        .unwrap_or_else(|| "ppt/theme/theme1.xml".to_owned());

    let Ok(xml) = read_zip_text(archive, &theme_path) else {
        return map;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return map;
    };
    let Some(clr_scheme) = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "clrScheme")
    else {
        return map;
    };
    for child in clr_scheme.children().filter(|n| n.is_element()) {
        let name = child.tag_name().name();
        if let Some(color) = child.children().find_map(|c| {
            if !c.is_element() {
                return None;
            }
            match c.tag_name().name() {
                "srgbClr" => c.attribute("val").and_then(PptColor::from_hex),
                "sysClr" => c
                    .attribute("lastClr")
                    .or_else(|| c.attribute("val"))
                    .and_then(PptColor::from_hex),
                _ => None,
            }
        }) {
            map.insert(name.to_owned(), color);
        }
    }
    // Wire standard aliases (`tx1` -> `dk1`, `bg1` -> `lt1`, `tx2` -> `dk2`, `bg2` -> `lt2`).
    for (alias, base) in [("tx1", "dk1"), ("bg1", "lt1"), ("tx2", "dk2"), ("bg2", "lt2")] {
        if let Some(&c) = map.get(base) {
            map.insert(alias.to_owned(), c);
        }
    }
    map
}

fn default_office_theme_colors() -> HashMap<String, PptColor> {
    let pairs = [
        ("dk1", PptColor::rgb(0x1E, 0x29, 0x3B)),
        ("tx1", PptColor::rgb(0x1E, 0x29, 0x3B)),
        ("lt1", PptColor::WHITE),
        ("bg1", PptColor::WHITE),
        ("dk2", PptColor::rgb(0x33, 0x41, 0x55)),
        ("tx2", PptColor::rgb(0x33, 0x41, 0x55)),
        ("lt2", PptColor::rgb(0xF1, 0xF5, 0xF9)),
        ("bg2", PptColor::rgb(0xF1, 0xF5, 0xF9)),
        ("accent1", PptColor::rgb(0x25, 0x63, 0xEB)),
        ("accent2", PptColor::rgb(0xEA, 0x58, 0x0C)),
        ("accent3", PptColor::rgb(0x64, 0x74, 0x8B)),
        ("accent4", PptColor::rgb(0xD9, 0x77, 0x06)),
        ("accent5", PptColor::rgb(0x02, 0x84, 0xC7)),
        ("accent6", PptColor::rgb(0x16, 0xA3, 0x4A)),
        ("hlink", PptColor::rgb(0x25, 0x63, 0xEB)),
        ("folHlink", PptColor::rgb(0x7C, 0x3A, 0xED)),
    ];
    pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn parse_layout_info<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    layout_path: &str,
    theme: &HashMap<String, PptColor>,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
) -> LayoutInfo {
    let mut info = LayoutInfo::default();
    let rels = parse_relationships(archive, &rels_path_for_part(layout_path));
    info.master_path = rels
        .values()
        .find(|r| r.rel_type.ends_with("/slideMaster"))
        .map(|r| resolve_zip_target(layout_path, &r.target));

    let Ok(xml) = read_zip_text(archive, layout_path) else {
        return info;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return info;
    };
    info.background = extract_background(
        &doc,
        layout_path,
        &rels,
        theme,
        archive,
        media_dir,
        extracted_media,
    );
    collect_placeholders(
        &doc,
        &mut info.placeholders_by_idx,
        &mut info.placeholders_by_type,
    );
    info
}

fn parse_master_info<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    master_path: &str,
    theme: &HashMap<String, PptColor>,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
) -> MasterInfo {
    let mut info = MasterInfo::default();
    let rels = parse_relationships(archive, &rels_path_for_part(master_path));
    let Ok(xml) = read_zip_text(archive, master_path) else {
        return info;
    };
    let Ok(doc) = Document::parse(&xml) else {
        return info;
    };
    info.background = extract_background(
        &doc,
        master_path,
        &rels,
        theme,
        archive,
        media_dir,
        extracted_media,
    );
    let mut unused_idx = HashMap::new();
    collect_placeholders(&doc, &mut unused_idx, &mut info.placeholders_by_type);
    info
}

fn collect_placeholders(
    doc: &Document,
    by_idx: &mut HashMap<String, PlaceholderFrame>,
    by_type: &mut HashMap<String, PlaceholderFrame>,
) {
    for sp in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sp")
    {
        let Some(ph) = sp
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "ph")
        else {
            continue;
        };
        let Some((x, y, cx, cy)) = parse_sp_xfrm(sp) else {
            continue;
        };
        let default_font_pt = sp
            .descendants()
            .find(|n| n.is_element() && matches!(n.tag_name().name(), "defRPr" | "rPr"))
            .and_then(|n| n.attribute("sz"))
            .and_then(|s| s.parse::<f32>().ok())
            .map(|sz| sz / 100.0);
        let frame = PlaceholderFrame {
            x,
            y,
            cx,
            cy,
            default_font_pt,
        };
        if let Some(idx) = ph.attribute("idx") {
            by_idx.insert(idx.to_owned(), frame.clone());
        }
        if let Some(ty) = ph.attribute("type") {
            by_type.insert(ty.to_owned(), frame);
        }
    }
}

fn extract_background<R: Read + std::io::Seek>(
    doc: &Document,
    part_path: &str,
    rels: &HashMap<String, Relationship>,
    theme: &HashMap<String, PptColor>,
    archive: &mut BudgetedZip<R>,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
) -> Option<PptBackground> {
    let bg = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "bg")?;
    if let Some(bg_pr) = bg
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "bgPr")
    {
        if let Some(blip_fill) = bg_pr
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "blipFill")
            && let Some(rid) = find_blip_embed_rid(blip_fill)
            && let Some(rel) = rels.get(rid)
            && let Some(media_path) = extract_media_target(
                archive,
                part_path,
                &rel.target,
                media_dir,
                extracted_media,
            )
        {
            return Some(PptBackground::Image(media_path));
        }
        if let Some(color) = extract_fill_color(bg_pr, theme) {
            return Some(PptBackground::Solid(color));
        }
    }
    if let Some(bg_ref) = bg
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "bgRef")
        && let Some(color) = extract_color_from_container(bg_ref, theme)
    {
        return Some(PptBackground::Solid(color));
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn collect_sp_tree_elements<R: Read + std::io::Seek>(
    container: Node,
    transform: Transform2D,
    ctx: &SlideParseCtx<'_>,
    archive: &mut BudgetedZip<R>,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
    out: &mut Vec<PptElement>,
    slide_title: &mut String,
) {
    for child in container.children().filter(|n| n.is_element()) {
        match child.tag_name().name() {
            "grpSp" => {
                let next_tf = parse_group_transform(child, transform);
                collect_sp_tree_elements(
                    child,
                    next_tf,
                    ctx,
                    archive,
                    media_dir,
                    extracted_media,
                    out,
                    slide_title,
                );
            }
            "sp" | "cxnSp" => {
                if let Some((el, maybe_title)) = parse_shape(child, transform, ctx) {
                    if slide_title.is_empty()
                        && let Some(t) = maybe_title
                    {
                        *slide_title = t;
                    }
                    out.push(el);
                }
            }
            "pic" => {
                if let Some(el) =
                    parse_picture(child, transform, ctx, archive, media_dir, extracted_media)
                {
                    out.push(el);
                }
            }
            "graphicFrame" => {
                if let Some(el) = parse_graphic_frame(child, transform, ctx, archive) {
                    out.push(el);
                }
            }
            _ => {}
        }
    }
}

fn parse_group_transform(grp: Node, parent: Transform2D) -> Transform2D {
    let Some(grp_sp_pr) = grp
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "grpSpPr")
    else {
        return parent;
    };
    let Some(xfrm) = grp_sp_pr
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
    else {
        return parent;
    };
    let (gx, gy) = parse_xy(xfrm, "off").unwrap_or((0.0, 0.0));
    let (gcx, gcy) = parse_cx_cy(xfrm, "ext").unwrap_or((0.0, 0.0));
    let (ch_x, ch_y) = parse_xy(xfrm, "chOff").unwrap_or((0.0, 0.0));
    let (ch_cx, ch_cy) = parse_cx_cy(xfrm, "chExt").unwrap_or((gcx, gcy));
    parent.compose_group((gx, gy, gcx, gcy), (ch_x, ch_y, ch_cx, ch_cy))
}

fn parse_shape(
    sp: Node,
    transform: Transform2D,
    ctx: &SlideParseCtx<'_>,
) -> Option<(PptElement, Option<String>)> {
    let ph_node = sp
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "ph");
    let ph_type = ph_node.and_then(|n| n.attribute("type"));
    let ph_idx = ph_node.and_then(|n| n.attribute("idx"));

    // Skip footer slide number / date placeholders when empty or pure boilerplate if desired,
    // keeping explicit text if present.
    let inherited = lookup_placeholder(ph_type, ph_idx, ctx.layout, ctx.master);
    let (x, y, cx, cy) = parse_sp_xfrm(sp).or_else(|| {
        inherited.map(|f| (f.x, f.y, f.cx, f.cy))
    })?;
    let rect = transform.map_emu_rect(x, y, cx, cy, ctx.slide_cx, ctx.slide_cy);
    let sp_pr = sp
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "spPr");
    let is_connector = sp.tag_name().name() == "cxnSp";
    let prst_geom = sp_pr
        .and_then(|pr| {
            pr.children()
                .find(|n| n.is_element() && n.tag_name().name() == "prstGeom")
        })
        .and_then(|g| g.attribute("prst"));
    let is_line_shape = is_connector
        || matches!(
            prst_geom,
            Some(
                "line"
                    | "straightConnector1"
                    | "bentConnector2"
                    | "bentConnector3"
                    | "curvedConnector2"
                    | "curvedConnector3"
            )
        );
    let visible = if is_line_shape {
        rect.w > 0.0005 || rect.h > 0.0005
    } else {
        rect.is_visible()
    };
    if !visible {
        return None;
    }

    let xfrm_node = sp_pr.and_then(|pr| {
        pr.children()
            .find(|n| n.is_element() && n.tag_name().name() == "xfrm")
    });
    let flip_h = xfrm_node
        .and_then(|x| x.attribute("flipH"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let flip_v = xfrm_node
        .and_then(|x| x.attribute("flipV"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let ln_node = sp_pr.and_then(|pr| {
        pr.children()
            .find(|n| n.is_element() && n.tag_name().name() == "ln")
    });
    let arrow_start = ln_node
        .and_then(|ln| {
            ln.children()
                .find(|n| n.is_element() && n.tag_name().name() == "headEnd")
        })
        .and_then(|e| e.attribute("type"))
        .is_some_and(|t| !t.eq_ignore_ascii_case("none"));
    let arrow_end = ln_node
        .and_then(|ln| {
            ln.children()
                .find(|n| n.is_element() && n.tag_name().name() == "tailEnd")
        })
        .and_then(|e| e.attribute("type"))
        .is_some_and(|t| !t.eq_ignore_ascii_case("none"));

    let kind = if is_line_shape {
        PptShapeKind::Line {
            flip_h,
            flip_v,
            arrow_start,
            arrow_end,
        }
    } else {
        match prst_geom {
            Some("roundRect" | "snipRoundRect" | "round2SameRect" | "round1Rect" | "flowChartAlternateProcess") => {
                PptShapeKind::RoundRect
            }
            Some("ellipse" | "oval") => PptShapeKind::Ellipse,
            Some("rightArrow" | "notchedRightArrow" | "stripedRightArrow") => {
                PptShapeKind::Arrow(if flip_h {
                    PptArrowDirection::Left
                } else {
                    PptArrowDirection::Right
                })
            }
            Some("leftArrow") => PptShapeKind::Arrow(if flip_h {
                PptArrowDirection::Right
            } else {
                PptArrowDirection::Left
            }),
            Some("downArrow") => PptShapeKind::Arrow(if flip_v {
                PptArrowDirection::Up
            } else {
                PptArrowDirection::Down
            }),
            Some("upArrow") => PptShapeKind::Arrow(if flip_v {
                PptArrowDirection::Down
            } else {
                PptArrowDirection::Up
            }),
            _ => PptShapeKind::Rect,
        }
    };

    let fill = if is_line_shape {
        None
    } else {
        sp_pr.and_then(|pr| extract_fill_color(pr, ctx.theme)).or_else(|| {
            // Fallback to `<p:style><a:fillRef>` when no explicit fill or `<a:noFill/>` is set.
            let has_no_fill = sp_pr.is_some_and(|pr| {
                pr.children()
                    .any(|n| n.is_element() && n.tag_name().name() == "noFill")
            });
            if has_no_fill {
                return None;
            }
            let style = sp
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "style")?;
            let fill_ref = style
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "fillRef")?;
            let idx = fill_ref
                .attribute("idx")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0);
            if idx == 0 {
                return None;
            }
            extract_color_from_container(fill_ref, ctx.theme)
        })
    };

    let (stroke, stroke_pt) = {
        let explicit_no_stroke = ln_node.is_some_and(|ln| {
            ln.children()
                .any(|n| n.is_element() && n.tag_name().name() == "noFill")
        });
        let explicit_color = ln_node.and_then(|ln| extract_fill_color(ln, ctx.theme));
        let style_color = if explicit_color.is_none() && !explicit_no_stroke {
            sp.children()
                .find(|n| n.is_element() && n.tag_name().name() == "style")
                .and_then(|st| {
                    st.children()
                        .find(|n| n.is_element() && n.tag_name().name() == "lnRef")
                })
                .filter(|lr| {
                    lr.attribute("idx")
                        .and_then(|v| v.parse::<u32>().ok())
                        .unwrap_or(0)
                        > 0
                })
                .and_then(|lr| extract_color_from_container(lr, ctx.theme))
        } else {
            None
        };
        let width_pt = ln_node
            .and_then(|ln| ln.attribute("w"))
            .and_then(|w| w.parse::<f64>().ok())
            .map(|emu| (emu / EMUS_PER_PT).max(0.75) as f32)
            .unwrap_or(if is_line_shape { 1.5 } else { 1.0 });
        (explicit_color.or(style_color), width_pt)
    };

    let is_text_box = sp
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "cNvSpPr")
        .and_then(|n| n.attribute("txBox"))
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

    let tx_body = sp
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "txBody");
    let (vertical_align, insets, no_wrap) = parse_body_pr(
        tx_body,
        !is_text_box && (fill.is_some() || stroke.is_some()),
    );

    let default_pt = inherited.and_then(|f| f.default_font_pt).unwrap_or(match ph_type {
        Some("ctrTitle" | "title") => 32.0,
        Some("subTitle") => 20.0,
        Some("sldNum" | "ftr" | "dt") => 11.0,
        _ => 16.0,
    });
    let default_bold = matches!(ph_type, Some("ctrTitle" | "title"));
    let shape_dark = fill.map_or(ctx.dark_bg, PptColor::is_dark);
    let default_text_color = if shape_dark {
        PptColor::WHITE
    } else {
        PptColor::DARK_TEXT
    };

    let paragraphs = tx_body
        .map(|tx| parse_paragraphs(tx, ctx.theme, default_pt, default_bold, default_text_color))
        .unwrap_or_default();

    // Omit invisible empty placeholder frames with no fill, no stroke, and no text.
    if fill.is_none() && stroke.is_none() && paragraphs.is_empty() && !is_line_shape {
        return None;
    }

    let maybe_title = if matches!(ph_type, Some("ctrTitle" | "title")) {
        let joined = paragraphs
            .iter()
            .map(PptParagraph::plain_text)
            .collect::<Vec<_>>()
            .join(" ");
        let trimmed = joined.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    } else {
        None
    };

    Some((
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
        },
        maybe_title,
    ))
}

fn parse_picture<R: Read + std::io::Seek>(
    pic: Node,
    transform: Transform2D,
    ctx: &SlideParseCtx<'_>,
    archive: &mut BudgetedZip<R>,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
) -> Option<PptElement> {
    let (x, y, cx, cy) = parse_sp_xfrm(pic)?;
    let rect = transform.map_emu_rect(x, y, cx, cy, ctx.slide_cx, ctx.slide_cy);
    if !rect.is_visible() {
        return None;
    }
    let blip_fill = pic
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "blipFill")?;
    let rid = find_blip_embed_rid(blip_fill)?;
    let rel = ctx.slide_rels.get(rid)?;
    let media_path = extract_media_target(
        archive,
        ctx.slide_path,
        &rel.target,
        media_dir,
        extracted_media,
    )?;
    Some(PptElement::Image {
        rect,
        path: media_path,
    })
}

fn parse_graphic_frame<R: Read + std::io::Seek>(
    frame: Node,
    transform: Transform2D,
    ctx: &SlideParseCtx<'_>,
    archive: &mut BudgetedZip<R>,
) -> Option<PptElement> {
    let xfrm = frame
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "xfrm")?;
    let (x, y) = parse_xy(xfrm, "off")?;
    let (cx, cy) = parse_cx_cy(xfrm, "ext")?;
    let rect = transform.map_emu_rect(x, y, cx, cy, ctx.slide_cx, ctx.slide_cy);
    if !rect.is_visible() {
        return None;
    }

    // 1. Native PowerPoint Table (`<a:tbl>`)
    if let Some(tbl) = frame
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "tbl")
    {
        let col_weights: Vec<f32> = tbl
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "gridCol")
            .filter_map(|c| c.attribute("w").and_then(|v| v.parse::<f32>().ok()))
            .collect();
        let mut rows = Vec::new();
        for (row_ix, tr) in tbl
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "tr")
            .enumerate()
        {
            let mut cells = Vec::new();
            for tc in tr
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "tc")
            {
                if tc.attribute("hMerge") == Some("1") || tc.attribute("vMerge") == Some("1") {
                    continue;
                }
                let grid_span = tc
                    .attribute("gridSpan")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1);
                let fill = tc
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "tcPr")
                    .and_then(|pr| extract_fill_color(pr, ctx.theme));
                let dark_cell = fill.map_or(ctx.dark_bg, PptColor::is_dark);
                let default_color = if dark_cell {
                    PptColor::WHITE
                } else {
                    PptColor::DARK_TEXT
                };
                let paragraphs = tc
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "txBody")
                    .map(|tx| {
                        parse_paragraphs(tx, ctx.theme, 12.0, row_ix == 0, default_color)
                    })
                    .unwrap_or_default();
                cells.push(PptTableCell {
                    paragraphs,
                    fill,
                    grid_span,
                });
            }
            if !cells.is_empty() {
                rows.push(PptTableRow { cells });
            }
        }
        if !rows.is_empty() {
            return Some(PptElement::Table {
                rect,
                col_weights,
                rows,
            });
        }
    }

    // 2. Embedded Chart (`<c:chart r:id="..."/>`)
    if let Some(chart_node) = frame
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "chart")
        && let Some(rid) = find_rel_id(chart_node)
        && let Some(rel) = ctx.slide_rels.get(rid)
    {
        let chart_path = resolve_zip_target(ctx.slide_path, &rel.target);
        let (title, series_summary) = parse_chart_summary(archive, &chart_path);
        return Some(PptElement::ChartPlaceholder {
            rect,
            title,
            series_summary,
        });
    }

    // 3. SmartArt / embedded OLE object summary
    let name = frame
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "cNvPr")
        .and_then(|n| n.attribute("name"))
        .unwrap_or("图形 / SmartArt")
        .to_owned();
    Some(PptElement::ChartPlaceholder {
        rect,
        title: name,
        series_summary: vec!["请点击右上角「高保真 1:1」查看完整图形".to_owned()],
    })
}

fn parse_chart_summary<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    chart_path: &str,
) -> (String, Vec<String>) {
    let Ok(xml) = read_zip_text(archive, chart_path) else {
        return ("嵌入式图表".to_owned(), Vec::new());
    };
    let Ok(doc) = Document::parse(&xml) else {
        return ("嵌入式图表".to_owned(), Vec::new());
    };
    let title = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "title")
        .map(|t| {
            t.descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "t")
                .filter_map(|n| n.text())
                .collect::<Vec<_>>()
                .join("")
                .trim()
                .to_owned()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "嵌入式图表".to_owned());

    let mut series = Vec::new();
    for ser in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "ser")
    {
        if let Some(tx) = ser
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "tx")
            && let Some(v) = tx
                .descendants()
                .find(|n| n.is_element() && n.tag_name().name() == "v")
                .and_then(|n| n.text())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            series.push(v.to_owned());
        }
        if series.len() >= 6 {
            break;
        }
    }
    (title, series)
}

fn parse_body_pr(
    tx_body: Option<Node>,
    default_middle: bool,
) -> (PptVerticalAlign, PptTextInsets, bool) {
    let default_align = if default_middle {
        PptVerticalAlign::Middle
    } else {
        PptVerticalAlign::Top
    };
    let mut insets = PptTextInsets::default();
    let Some(body_pr) = tx_body.and_then(|tx| {
        tx.children()
            .find(|n| n.is_element() && n.tag_name().name() == "bodyPr")
    }) else {
        return (default_align, insets, false);
    };

    let vertical_align = match body_pr.attribute("anchor") {
        Some("t") => PptVerticalAlign::Top,
        Some("ctr") => PptVerticalAlign::Middle,
        Some("b") => PptVerticalAlign::Bottom,
        _ => default_align,
    };
    let parse_emu_pt = |attr: &str| {
        body_pr
            .attribute(attr)
            .and_then(|v| v.parse::<f64>().ok())
            .map(|emu| (emu / EMUS_PER_PT).max(0.0) as f32)
    };
    if let Some(v) = parse_emu_pt("lIns") {
        insets.left_pt = v;
    }
    if let Some(v) = parse_emu_pt("rIns") {
        insets.right_pt = v;
    }
    if let Some(v) = parse_emu_pt("tIns") {
        insets.top_pt = v;
    }
    if let Some(v) = parse_emu_pt("bIns") {
        insets.bottom_pt = v;
    }
    let no_wrap = body_pr
        .attribute("wrap")
        .is_some_and(|w| w.eq_ignore_ascii_case("none"));

    (vertical_align, insets, no_wrap)
}

fn parse_spacing_pts(p_pr: Option<Node>, tag: &str) -> f32 {
    p_pr.and_then(|pr| pr.children().find(|n| n.is_element() && n.tag_name().name() == tag))
        .and_then(|spc| {
            spc.children()
                .find(|n| n.is_element() && n.tag_name().name() == "spcPts")
        })
        .and_then(|pts| pts.attribute("val"))
        .and_then(|v| v.parse::<f32>().ok())
        .map(|v| (v / 100.0).clamp(0.0, 48.0))
        .unwrap_or(0.0)
}

fn parse_line_spacing_mult(p_pr: Option<Node>) -> f32 {
    p_pr.and_then(|pr| {
        pr.children()
            .find(|n| n.is_element() && n.tag_name().name() == "lnSpc")
    })
    .and_then(|ln| {
        ln.children()
            .find(|n| n.is_element() && n.tag_name().name() == "spcPct")
    })
    .and_then(|pct| pct.attribute("val"))
    .and_then(|v| v.parse::<f32>().ok())
    .map(|v| (v / 100_000.0).clamp(0.95, 2.5))
    .unwrap_or(1.18)
}

fn parse_paragraphs(
    tx_body: Node,
    theme: &HashMap<String, PptColor>,
    default_font_pt: f32,
    default_bold: bool,
    default_color: PptColor,
) -> Vec<PptParagraph> {
    let mut out = Vec::new();
    let mut auto_num_counter: u32 = 0;

    for p in tx_body
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "p")
    {
        let p_pr = p
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "pPr");
        let align = match p_pr.and_then(|n| n.attribute("algn")) {
            Some("ctr") => PptAlign::Center,
            Some("r") => PptAlign::Right,
            _ => PptAlign::Left,
        };
        let level = p_pr
            .and_then(|n| n.attribute("lvl"))
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0);
        let bullet = parse_bullet(p_pr, &mut auto_num_counter);
        let space_before_pt = parse_spacing_pts(p_pr, "spcBef");
        let space_after_pt = parse_spacing_pts(p_pr, "spcAft");
        let line_spacing_mult = parse_line_spacing_mult(p_pr);

        let def_r_pr = p_pr.and_then(|pr| {
            pr.children()
                .find(|n| n.is_element() && n.tag_name().name() == "defRPr")
        });
        let p_default_font_pt = def_r_pr
            .and_then(|n| n.attribute("sz"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|sz| sz / 100.0)
            .unwrap_or(default_font_pt);
        let p_default_bold = def_r_pr
            .and_then(|n| n.attribute("b"))
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(default_bold);
        let p_default_color = def_r_pr
            .and_then(|n| extract_fill_color(n, theme))
            .unwrap_or(default_color);

        let mut runs = Vec::new();
        for child in p.children().filter(|n| n.is_element()) {
            match child.tag_name().name() {
                "r" | "fld" => {
                    let r_pr = child
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "rPr");
                    let text = child
                        .children()
                        .find(|n| n.is_element() && n.tag_name().name() == "t")
                        .and_then(|n| n.text())
                        .unwrap_or("");
                    if text.is_empty() {
                        continue;
                    }
                    let font_size_pt = r_pr
                        .and_then(|n| n.attribute("sz"))
                        .and_then(|v| v.parse::<f32>().ok())
                        .map(|sz| sz / 100.0)
                        .unwrap_or(p_default_font_pt);
                    let bold = r_pr
                        .and_then(|n| n.attribute("b"))
                        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                        .unwrap_or(p_default_bold);
                    let italic = r_pr
                        .and_then(|n| n.attribute("i"))
                        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                        .unwrap_or(false);
                    let color = r_pr
                        .and_then(|n| extract_fill_color(n, theme))
                        .or(Some(p_default_color));
                    runs.push(PptRun {
                        text: text.to_owned(),
                        font_size_pt,
                        bold,
                        italic,
                        color,
                    });
                }
                "br" => {
                    runs.push(PptRun {
                        text: "\n".to_owned(),
                        font_size_pt: p_default_font_pt,
                        bold: p_default_bold,
                        italic: false,
                        color: Some(p_default_color),
                    });
                }
                _ => {}
            }
        }
        if !runs.is_empty() {
            out.push(PptParagraph {
                align,
                level,
                bullet,
                space_before_pt,
                space_after_pt,
                line_spacing_mult,
                runs,
            });
        }
    }
    out
}

fn parse_bullet(p_pr: Option<Node>, auto_num_counter: &mut u32) -> Option<String> {
    let pr = p_pr?;
    if pr
        .children()
        .any(|n| n.is_element() && n.tag_name().name() == "buNone")
    {
        *auto_num_counter = 0;
        return None;
    }
    if let Some(bu_char) = pr
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "buChar")
    {
        let ch = bu_char.attribute("char").unwrap_or("•");
        // Map Wingdings / Symbol bullet codepoints cleanly to standard Unicode bullet.
        let normalized = if ch.chars().any(|c| (c as u32) >= 0xF000) {
            "•"
        } else {
            ch
        };
        return Some(format!("{normalized} "));
    }
    if pr
        .children()
        .any(|n| n.is_element() && n.tag_name().name() == "buAutoNum")
    {
        *auto_num_counter += 1;
        return Some(format!("{}. ", *auto_num_counter));
    }
    None
}

fn parse_notes_slide<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    notes_path: &str,
) -> Option<String> {
    let xml = read_zip_text(archive, notes_path).ok()?;
    let doc = Document::parse(&xml).ok()?;
    let mut lines = Vec::new();
    for sp in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sp")
    {
        let ph_type = sp
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "ph")
            .and_then(|n| n.attribute("type"));
        if matches!(ph_type, Some("sldNum" | "sldImg" | "hdr" | "ftr" | "dt")) {
            continue;
        }
        for p in sp
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "p")
        {
            let text: String = p
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "t")
                .filter_map(|n| n.text())
                .collect();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_owned());
            }
        }
    }
    let joined = lines.join("\n");
    (!joined.is_empty()).then_some(joined)
}

fn lookup_placeholder<'a>(
    ph_type: Option<&str>,
    ph_idx: Option<&str>,
    layout: Option<&'a LayoutInfo>,
    master: Option<&'a MasterInfo>,
) -> Option<&'a PlaceholderFrame> {
    if let Some(idx) = ph_idx
        && let Some(frame) = layout.and_then(|l| l.placeholders_by_idx.get(idx))
    {
        return Some(frame);
    }
    if let Some(ty) = ph_type {
        if let Some(frame) = layout.and_then(|l| l.placeholders_by_type.get(ty)) {
            return Some(frame);
        }
        if let Some(frame) = master.and_then(|m| m.placeholders_by_type.get(ty)) {
            return Some(frame);
        }
    }
    None
}

fn parse_sp_xfrm(node: Node) -> Option<(f64, f64, f64, f64)> {
    let sp_pr = node
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "spPr")?;
    let xfrm = sp_pr
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "xfrm")?;
    let (x, y) = parse_xy(xfrm, "off")?;
    let (cx, cy) = parse_cx_cy(xfrm, "ext")?;
    Some((x, y, cx, cy))
}

fn parse_xy(xfrm: Node, tag: &str) -> Option<(f64, f64)> {
    let node = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)?;
    let x = node.attribute("x")?.parse::<f64>().ok()?;
    let y = node.attribute("y")?.parse::<f64>().ok()?;
    Some((x, y))
}

fn parse_cx_cy(xfrm: Node, tag: &str) -> Option<(f64, f64)> {
    let node = xfrm
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == tag)?;
    let cx = node.attribute("cx")?.parse::<f64>().ok()?;
    let cy = node.attribute("cy")?.parse::<f64>().ok()?;
    Some((cx, cy))
}

fn find_blip_embed_rid<'a>(blip_fill: Node<'a, 'a>) -> Option<&'a str> {
    let blip = blip_fill
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "blip")?;
    blip.attributes()
        .find(|a| a.name() == "embed" || a.name() == "r:embed")
        .map(|a| a.value())
}

fn find_rel_id<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == "id" && a.namespace().is_some())
        .or_else(|| node.attributes().find(|a| a.name() == "r:id"))
        .map(|a| a.value())
}

fn extract_media_target<R: Read + std::io::Seek>(
    archive: &mut BudgetedZip<R>,
    base_part: &str,
    target: &str,
    media_dir: Option<&Path>,
    extracted_media: &mut HashMap<String, PathBuf>,
) -> Option<PathBuf> {
    let zip_path = resolve_zip_target(base_part, target);
    if let Some(existing) = extracted_media.get(&zip_path) {
        return Some(existing.clone());
    }
    let ext = Path::new(&zip_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    // GPUI renders PNG/JPEG/GIF/WebP/BMP/SVG natively; skip WMF/EMF vector blobs gracefully.
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
    ) {
        return None;
    }
    let media_dir = media_dir?;
    fs::create_dir_all(media_dir).ok()?;
    let file_name = Path::new(&zip_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("media.{ext}"));
    // Isolate each `zip_path` inside a short hash subdirectory so distinct non-ASCII or nested
    // media entries (`图1.png` vs `表1.png`) never collide while preserving the clean filename.
    let mut hasher = DefaultHasher::new();
    zip_path.hash(&mut hasher);
    let bucket_dir = media_dir.join(format!("{:08x}", hasher.finish() as u32));
    fs::create_dir_all(&bucket_dir).ok()?;
    let safe_name = sanitize_cache_filename(&file_name);
    let out_path = bucket_dir.join(safe_name);
    if !out_path.is_file() {
        let bytes = read_zip_bytes(
            archive,
            &zip_path,
            MAX_MEDIA_ENTRY_BYTES,
            ZipBudgetKind::Media,
        )
        .ok()?;
        static MEDIA_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = MEDIA_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = bucket_dir.join(format!(".tmp-{}-{seq}.{ext}", std::process::id()));
        if fs::write(&tmp_path, &bytes).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return None;
        }
        if fs::rename(&tmp_path, &out_path).is_err() && !out_path.is_file() {
            let _ = fs::write(&out_path, &bytes);
            let _ = fs::remove_file(&tmp_path);
        }
    }
    extracted_media.insert(zip_path, out_path.clone());
    Some(out_path)
}

fn sanitize_cache_filename(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.starts_with('.') {
        s.insert_str(0, "img_");
    }
    s
}

fn extract_fill_color(container: Node, theme: &HashMap<String, PptColor>) -> Option<PptColor> {
    if container
        .children()
        .any(|n| n.is_element() && n.tag_name().name() == "noFill")
    {
        return None;
    }
    if let Some(solid) = container
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "solidFill")
    {
        return extract_color_from_container(solid, theme);
    }
    if let Some(grad) = container
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "gradFill")
        && let Some(first_stop) = grad
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name() == "gs")
    {
        return extract_color_from_container(first_stop, theme);
    }
    None
}

fn extract_color_from_container(
    container: Node,
    theme: &HashMap<String, PptColor>,
) -> Option<PptColor> {
    for child in container.children().filter(|n| n.is_element()) {
        let base = match child.tag_name().name() {
            "srgbClr" => child.attribute("val").and_then(PptColor::from_hex),
            "schemeClr" => child
                .attribute("val")
                .and_then(|v| theme.get(v).copied()),
            "sysClr" => child
                .attribute("lastClr")
                .or_else(|| child.attribute("val"))
                .and_then(PptColor::from_hex),
            _ => None,
        };
        if let Some(color) = base {
            return Some(apply_ooxml_color_transforms(color, child));
        }
    }
    None
}

fn apply_ooxml_color_transforms(mut color: PptColor, color_node: Node) -> PptColor {
    let mut r = color.r as f32 / 255.0;
    let mut g = color.g as f32 / 255.0;
    let mut b = color.b as f32 / 255.0;
    let mut a = color.a as f32 / 255.0;

    for tf in color_node.children().filter(|n| n.is_element()) {
        let Some(val) = tf
            .attribute("val")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v / 100_000.0)
        else {
            continue;
        };
        match tf.tag_name().name() {
            "alpha" => a = val.clamp(0.0, 1.0),
            "lumMod" => {
                r *= val;
                g *= val;
                b *= val;
            }
            "lumOff" => {
                r += val;
                g += val;
                b += val;
            }
            "tint" => {
                r = r * val + (1.0 - val);
                g = g * val + (1.0 - val);
                b = b * val + (1.0 - val);
            }
            "shade" => {
                r *= val;
                g *= val;
                b *= val;
            }
            _ => {}
        }
    }

    color.r = (r.clamp(0.0, 1.0) * 255.0).round() as u8;
    color.g = (g.clamp(0.0, 1.0) * 255.0).round() as u8;
    color.b = (b.clamp(0.0, 1.0) * 255.0).round() as u8;
    color.a = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    color
}

fn infer_slide_title(elements: &[PptElement]) -> Option<String> {
    for el in elements {
        if let PptElement::Shape { paragraphs, .. } = el {
            for p in paragraphs {
                let text = p.plain_text();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.chars().take(60).collect());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn build_synthetic_pptx() -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();

            let entries: &[(&str, &[u8])] = &[
                (
                    "ppt/presentation.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId1"/>
    <p:sldId id="257" r:id="rId2"/>
  </p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>
</Relationships>"#,
                ),
                (
                    "ppt/theme/theme1.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <a:themeElements>
    <a:clrScheme name="Custom">
      <a:dk1><a:srgbClr val="112233"/></a:dk1>
      <a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>
      <a:accent1><a:srgbClr val="3B82F6"/></a:accent1>
    </a:clrScheme>
  </a:themeElements>
</a:theme>"#,
                ),
                (
                    "ppt/slideLayouts/slideLayout1.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sldLayout xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
             xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
        <p:spPr><a:xfrm><a:off x="609600" y="342900"/><a:ext cx="10972800" cy="1028700"/></a:xfrm></p:spPr>
      </p:sp>
    </p:spTree>
  </p:cSld>
</p:sldLayout>"#,
                ),
                (
                    "ppt/slides/_rels/slide1.xml.rels",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rIdLayout" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>
  <Relationship Id="rIdNotes" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide1.xml"/>
  <Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.png"/>
</Relationships>"#,
                ),
                (
                    "ppt/slides/slide1.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:cSld>
    <p:bg><p:bgPr><a:solidFill><a:srgbClr val="0F172A"/></a:solidFill></p:bgPr></p:bg>
    <p:spTree>
      <p:sp>
        <p:nvSpPr><p:cNvPr id="2" name="Title 1"/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
        <p:txBody>
          <a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="3600" b="1"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:rPr><a:t>季度架构评审</a:t></a:r></a:p>
        </p:txBody>
      </p:sp>
      <p:pic>
        <p:blipFill><a:blip r:embed="rIdImg"/></p:blipFill>
        <p:spPr><a:xfrm><a:off x="1219200" y="2057400"/><a:ext cx="4876800" cy="3429000"/></a:xfrm></p:spPr>
      </p:pic>
    </p:spTree>
  </p:cSld>
</p:sld>"#.as_bytes(),
                ),
                (
                    "ppt/notesSlides/notesSlide1.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
         xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:nvPr><p:ph type="body"/></p:nvPr></p:nvSpPr>
      <p:txBody><a:p><a:r><a:t>开场先回顾 Q3 核心指标。</a:t></a:r></a:p></p:txBody>
    </p:sp>
    <p:sp>
      <p:nvSpPr><p:nvPr><p:ph type="sldNum"/></p:nvPr></p:nvSpPr>
      <p:txBody><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:notes>"#.as_bytes(),
                ),
                (
                    "ppt/slides/slide2.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:graphicFrame>
      <p:xfrm><a:off x="609600" y="1371600"/><a:ext cx="10972800" cy="3429000"/></p:xfrm>
      <a:graphic><a:graphicData><a:tbl>
        <a:tblGrid><a:gridCol w="4000000"/><a:gridCol w="6000000"/></a:tblGrid>
        <a:tr>
          <a:tc><a:txBody><a:p><a:r><a:t>模块</a:t></a:r></a:p></a:txBody></a:tc>
          <a:tc><a:txBody><a:p><a:r><a:t>状态</a:t></a:r></a:p></a:txBody></a:tc>
        </a:tr>
        <a:tr>
          <a:tc><a:txBody><a:p><a:r><a:t>推理网关</a:t></a:r></a:p></a:txBody></a:tc>
          <a:tc><a:txBody><a:p><a:r><a:t>已上线</a:t></a:r></a:p></a:txBody></a:tc>
        </a:tr>
      </a:tbl></a:graphicData></a:graphic>
    </p:graphicFrame>
  </p:spTree></p:cSld>
</p:sld>"#.as_bytes(),
                ),
                // Minimal 1x1 PNG header bytes for media extraction test
                ("ppt/media/image1.png", b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"),
            ];

            for (name, content) in entries {
                zip.start_file(*name, opts).unwrap();
                zip.write_all(content).unwrap();
            }
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn parses_slides_theme_colors_inherited_placeholders_images_tables_and_notes() {
        let bytes = build_synthetic_pptx();
        let tmp = tempfile::tempdir().unwrap();
        let deck = parse_pptx_bytes(&bytes, Some(tmp.path())).unwrap();

        assert_eq!(deck.slides.len(), 2);
        assert!((deck.aspect_ratio() - (16.0 / 9.0)).abs() < 0.01);

        let s1 = &deck.slides[0];
        assert_eq!(s1.title, "季度架构评审");
        assert_eq!(s1.background, PptBackground::Solid(PptColor::rgb(0x0F, 0x17, 0x2A)));
        assert_eq!(s1.notes.as_deref(), Some("开场先回顾 Q3 核心指标。"));
        assert!(s1.has_images);
        assert_eq!(s1.elements.len(), 2);

        // Title inherited bounding box from slideLayout1 and theme accent1 color.
        match &s1.elements[0] {
            PptElement::Shape { rect, paragraphs, .. } => {
                assert!((rect.x - 0.05).abs() < 0.01);
                assert!((rect.w - 0.90).abs() < 0.01);
                assert_eq!(paragraphs[0].align, PptAlign::Center);
                assert_eq!(
                    paragraphs[0].runs[0].color,
                    Some(PptColor::rgb(0x3B, 0x82, 0xF6))
                );
                assert_eq!(paragraphs[0].runs[0].font_size_pt, 36.0);
                assert!(paragraphs[0].runs[0].bold);
            }
            other => panic!("expected Shape, got {other:?}"),
        }

        // Media extracted cleanly to cache dir.
        match &s1.elements[1] {
            PptElement::Image { path, .. } => {
                assert!(path.is_file());
                assert!(path.ends_with("image1.png"));
            }
            other => panic!("expected Image, got {other:?}"),
        }

        let s2 = &deck.slides[1];
        assert!(s2.has_tables);
        match &s2.elements[0] {
            PptElement::Table { col_weights, rows, .. } => {
                assert_eq!(col_weights.len(), 2);
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].cells[0].paragraphs[0].plain_text(), "模块");
                assert_eq!(rows[1].cells[1].paragraphs[0].plain_text(), "已上线");
            }
            other => panic!("expected Table, got {other:?}"),
        }
    }

    #[test]
    fn ppt_extension_and_natural_png_sorting_work_consistently() {
        assert_eq!(ppt_format_of(Path::new("/a/b/deck.PPTX")), Some(PptFormat::Pptx));
        assert_eq!(ppt_format_of(Path::new("report.ppt")), Some(PptFormat::LegacyPpt));
        assert_eq!(ppt_format_of(Path::new("notes.md")), None);
        assert!(is_ppt_path_str("/home/dev/demo.pptx#page=2"));
        assert!(!is_ppt_path_str("README.md"));

        let tmp = tempfile::tempdir().unwrap();
        for name in ["Slide10.PNG", "Slide2.PNG", "Slide1.PNG", "ignore.txt"] {
            fs::write(tmp.path().join(name), b"x").unwrap();
        }
        let sorted: Vec<String> = collect_sorted_pngs(tmp.path())
            .into_iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(sorted, vec!["Slide1.PNG", "Slide2.PNG", "Slide10.PNG"]);
    }

    #[test]
    fn parses_body_pr_insets_vertical_alignment_small_fonts_and_vertical_arrow_lines() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default();
            let entries: &[(&str, &[u8])] = &[
                (
                    "ppt/presentation.xml",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
                xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst>
  <p:sldSz cx="12192000" cy="6858000"/>
</p:presentation>"#,
                ),
                (
                    "ppt/_rels/presentation.xml.rels",
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
</Relationships>"#,
                ),
                (
                    "ppt/slides/slide1.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"
       xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:cNvPr id="2" name="Banner"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
      <p:spPr>
        <a:xfrm><a:off x="609600" y="1371600"/><a:ext cx="10972800" cy="457200"/></a:xfrm>
        <a:prstGeom prst="roundRect"/>
        <a:solidFill><a:srgbClr val="EBF3FF"/></a:solidFill>
      </p:spPr>
      <p:txBody>
        <a:bodyPr anchor="ctr" tIns="0" bIns="0" lIns="127000" rIns="127000"/>
        <a:p><a:pPr algn="ctr"/><a:r><a:rPr sz="1100"/><a:t>小字号说明</a:t></a:r></a:p>
      </p:txBody>
    </p:sp>
    <p:sp>
      <p:nvSpPr><p:cNvPr id="3" name="VLine"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
      <p:spPr>
        <a:xfrm><a:off x="2438400" y="3429000"/><a:ext cx="0" cy="685800"/></a:xfrm>
        <a:prstGeom prst="line"/>
        <a:ln w="19050"><a:solidFill><a:srgbClr val="2563EB"/></a:solidFill><a:tailEnd type="triangle"/></a:ln>
      </p:spPr>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#.as_bytes(),
                ),
            ];
            for (name, content) in entries {
                zip.start_file(*name, opts).unwrap();
                zip.write_all(content).unwrap();
            }
            zip.finish().unwrap();
        }
        let deck = parse_pptx_bytes(&cursor.into_inner(), None).unwrap();
        let els = &deck.slides[0].elements;
        assert_eq!(els.len(), 2);
        match &els[0] {
            PptElement::Shape {
                vertical_align,
                insets,
                paragraphs,
                ..
            } => {
                assert_eq!(*vertical_align, PptVerticalAlign::Middle);
                assert_eq!(insets.top_pt, 0.0);
                assert_eq!(insets.bottom_pt, 0.0);
                assert!((insets.left_pt - 10.0).abs() < 0.1);
                assert_eq!(paragraphs[0].runs[0].font_size_pt, 11.0);
            }
            other => panic!("expected Shape, got {other:?}"),
        }
        match &els[1] {
            PptElement::Shape {
                kind:
                    PptShapeKind::Line {
                        arrow_end,
                        arrow_start,
                        ..
                    },
                stroke,
                ..
            } => {
                assert!(*arrow_end);
                assert!(!*arrow_start);
                assert_eq!(*stroke, Some(PptColor::rgb(0x25, 0x63, 0xEB)));
            }
            other => panic!("expected vertical arrow Line, got {other:?}"),
        }
    }
}
