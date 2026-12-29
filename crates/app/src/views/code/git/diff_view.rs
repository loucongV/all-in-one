//! IntelliJ IDEA-grade Diff viewer for `CodeWorkbenchView`.
//!
//! Features:
//! - Side-by-Side (default) with IDEA's center-spine layout (`Left Code | Left Line# |
//!   Connector & `>>` Revert Hunk | Right Line# | Right Code`) plus Unified mode toggle.
//! - Full-file context by default (matching IDEA) with optional Collapse Unchanged folding
//!   and Ignore Whitespace (`-w`).
//! - Background Tree-sitter syntax highlighting (`aio-code::HighlightEngine` + Islands Dark)
//!   merged with word/token-level inline diff highlights (IDEA calm blue for Modified, rich
//!   blue word accent, calm green for Added, muted rose for Deleted).
//! - Virtualized `uniform_list` scrolling + auto-focus on first difference + `↑`/`↓` (`F7`/
//!   `Shift+F7`) navigation + clickable right-edge proportional Diff Overview Minimap.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use aio_code::ide_core::LanguageId;
use aio_code::{
    CodeKernel, DiffHunk, DiffHunkKind, DiffLineKind, GitFileKind, HighlightSpan, ParsedDiff,
    SideBySideCell, SideBySideRow, theme_token_name,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Context, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, ScrollEvent, SharedString, StatefulInteractiveElement, Styled,
    StyledText, TextLayout, WeakEntity, div, list, px, relative, uniform_list,
};
use gpui_base::input::HighlightStyleResolver;
use gpui_component::ActiveTheme as _;
use gpui_component::Sizable as _;
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::popover::Popover;
use gpui_component::scroll::ScrollableElement as _;

use super::diff_interact::{
    DiffHoveredSymbol, DiffPaneSide, DiffTextPos, DiffTextSelection, apply_diff_overlay_highlights,
    diff_cell_byte_index, hover_symbol_at_byte, selection_range_for_row,
};
use super::{ActiveDiffView, DiffSource, DiffViewMode};
use crate::theme::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, ACCENT_RED, BG_HOVER, BG_PANEL, BORDER_STRONG,
    BORDER_SUBTLE, DIFF_ADD_ACCENT, DIFF_ADD_GUTTER_BG, DIFF_ADD_INLINE_BG, DIFF_ADD_LINE_BG,
    DIFF_DEL_ACCENT, DIFF_DEL_GUTTER_BG, DIFF_DEL_INLINE_BG, DIFF_DEL_LINE_BG, DIFF_EMPTY_SLOT_BG,
    DIFF_FOLD_ROW_BG, DIFF_MOD_ACCENT, DIFF_MOD_GUTTER_BG, DIFF_MOD_INLINE_BG, DIFF_MOD_LINE_BG,
    DIFF_SPINE_BG, EDITOR_BG, IconName, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, c, icon,
    text_caption, tip,
};
use crate::views::code::editor_chrome::CodeContextMenuTarget;
use crate::views::code::lsp::CodeNavMode;
use crate::views::code::{CodeWorkbenchView, editing};

// IDEA Diff layout constants (colors are dynamically resolved via theme::DIFF_* semantic tokens).
/// Matches `gpui_component::input::editor::EDITOR_LINE_HEIGHT` (`1.5`) so Diff lines have the
/// exact same font family, font size, and line pitch as the Code Editor.
pub(crate) const DIFF_EDITOR_LINE_HEIGHT: f32 = 1.5;
const DIFF_SBS_SPINE_WIDTH: f32 = 104.0; // 44 + 16 + 44
const DIFF_UNI_GUTTER_WIDTH: f32 = 112.0; // 44 + 44 + 24
const DIFF_MINIMAP_WIDTH: f32 = 10.0;
const DIFF_CODE_PAD_X: f32 = 24.0;
const DIFF_H_SCROLLBAR_HEIGHT: f32 = 12.0;
const DIFF_FOLD_CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone)]
struct DiffTypography {
    mono_family: SharedString,
    mono_size: Pixels,
    row_height: f32,
}

/// Computes the single-line row height (px) matching `Editor`'s `mono_font_size * 1.5`.
pub(crate) fn diff_row_height_px(mono_font_size_px: f32) -> f32 {
    (mono_font_size_px * DIFF_EDITOR_LINE_HEIGHT)
        .ceil()
        .max(18.0)
}

fn resolve_diff_typography(cx: &App) -> DiffTypography {
    let theme = cx.theme();
    let mono_size = theme.mono_font_size;
    DiffTypography {
        mono_family: theme.mono_font_family.clone(),
        mono_size,
        row_height: diff_row_height_px(f32::from(mono_size)),
    }
}

/// Precomputed syntax + inline word-diff highlighted line ready for zero-cost `StyledText`.
#[derive(Debug, Clone)]
pub struct RenderedCodeLine {
    /// Tab-expanded display text (`" "` for blank lines so GPUI paints full line height).
    pub text: SharedString,
    /// Original source line text prior to tab expansion (`""` for blank lines).
    pub raw_text: SharedString,
    pub highlights: Vec<(Range<usize>, HighlightStyle)>,
}

impl RenderedCodeLine {
    pub fn is_blank(&self) -> bool {
        self.raw_text.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct RenderedSbsCell {
    pub line_no: Option<u32>,
    /// 0-based line index inside `RenderedDiffData::{left_doc, right_doc}`.
    pub doc_line: u32,
    pub kind: DiffLineKind,
    pub code: RenderedCodeLine,
}

#[derive(Debug, Clone)]
pub struct RenderedSbsRow {
    pub left: Option<RenderedSbsCell>,
    pub right: Option<RenderedSbsCell>,
    pub hunk_id: Option<usize>,
    pub is_hunk_start: bool,
    pub hunk_kind: Option<DiffHunkKind>,
}

#[derive(Debug, Clone)]
pub struct RenderedUniRow {
    pub kind: DiffLineKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    /// 0-based line index inside `left_doc` (for Deleted rows) or `right_doc` (otherwise).
    pub doc_line: u32,
    pub code: RenderedCodeLine,
    pub hunk_id: Option<usize>,
    pub is_hunk_start: bool,
    pub hunk_kind: Option<DiffHunkKind>,
}

#[derive(Debug, Clone)]
pub struct RenderedHunkMeta {
    pub id: usize,
    pub kind: DiffHunkKind,
    pub sbs_range: Range<usize>,
    pub uni_range: Range<usize>,
    pub new_start_line: u32,
}

/// Complete precomputed diff payload built on a background worker thread.
#[derive(Debug, Clone)]
pub struct RenderedDiffData {
    pub sbs_rows: Vec<RenderedSbsRow>,
    pub uni_rows: Vec<RenderedUniRow>,
    pub hunks: Vec<RenderedHunkMeta>,
    pub language: LanguageId,
    pub tab_size: usize,
    pub left_doc: Arc<String>,
    pub right_doc: Arc<String>,
    /// Maximum monospace display columns across left & right Side-by-Side code cells.
    pub max_sbs_line_cols: usize,
    /// Maximum monospace display columns across Unified code rows.
    pub max_uni_line_cols: usize,
}

/// Estimates monospace display columns (counting East Asian / CJK / fullwidth chars as 2 columns)
/// so horizontal scroll extents stay accurate for mixed ASCII + Chinese Markdown/comments.
fn display_columns(text: &str) -> usize {
    text.chars().map(|ch| if is_wide_char(ch) { 2 } else { 1 }).sum()
}

fn is_wide_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x2FFFD
    )
}

/// Computes the visible code-pane width (px) for one code column given the total Diff body width.
pub(crate) fn diff_pane_code_width_px(viewport_w: f32, mode: DiffViewMode) -> f32 {
    if viewport_w <= 0.0 {
        return 0.0;
    }
    match mode {
        DiffViewMode::SideBySide => {
            ((viewport_w - DIFF_SBS_SPINE_WIDTH - DIFF_MINIMAP_WIDTH) * 0.5 - DIFF_CODE_PAD_X)
                .max(120.0)
        }
        DiffViewMode::Unified => {
            (viewport_w - DIFF_UNI_GUTTER_WIDTH - DIFF_MINIMAP_WIDTH - DIFF_CODE_PAD_X).max(120.0)
        }
    }
}

/// Computes the maximum horizontal scroll distance (px) required to view the longest diff line.
pub(crate) fn compute_max_h_scroll_px(
    viewport_w: f32,
    mode: DiffViewMode,
    max_cols: usize,
    mono_px: f32,
) -> f32 {
    let pane_w = diff_pane_code_width_px(viewport_w, mode);
    if pane_w <= 0.0 || max_cols == 0 {
        return 0.0;
    }
    // Typical monospace advance is ~0.60–0.62 * font_size per ASCII column; add small breathing
    // margin so the final character of wide CJK/ASCII lines is never clipped at max scroll.
    let char_px = (mono_px * 0.64).max(7.2);
    let content_w = max_cols as f32 * char_px + 28.0;
    (content_w - pane_w).max(0.0)
}

#[derive(Debug, Clone)]
enum DisplayRow {
    Content(usize),
    Folded {
        fold_id: usize,
        hidden_count: usize,
        first_line: Option<u32>,
        last_line: Option<u32>,
    },
}

/// Runs Tree-sitter syntax highlighting on both full file sides, expands tabs cleanly,
/// and merges per-line syntax styles with word-level inline diff highlights off the UI thread.
pub(crate) fn build_rendered_diff(
    diff: &ParsedDiff,
    rel_path: &str,
    kernel: &CodeKernel,
    theme: &HighlightTheme,
) -> Arc<RenderedDiffData> {
    // 1. Collect clean Side-by-Side pairs (skipping raw `@@ ... @@` headers for IDEA continuity).
    let mut raw_pairs: Vec<(Option<&SideBySideCell>, Option<&SideBySideCell>, Option<usize>)> =
        Vec::with_capacity(diff.side_by_side.len());
    for row in &diff.side_by_side {
        if let SideBySideRow::Pair {
            left,
            right,
            hunk_id,
        } = row
        {
            raw_pairs.push((left.as_ref(), right.as_ref(), *hunk_id));
        }
    }

    // 2. Reconstruct full left & right document strings so tree-sitter parses complete syntax
    //    (multi-line comments, generics, strings, annotations) accurately across lines.
    let mut left_doc = String::new();
    let mut left_offsets: Vec<Option<(usize, usize)>> = Vec::with_capacity(raw_pairs.len());
    let mut left_doc_lines: Vec<Option<u32>> = Vec::with_capacity(raw_pairs.len());
    let mut left_line_counter = 0u32;
    let mut right_doc = String::new();
    let mut right_offsets: Vec<Option<(usize, usize)>> = Vec::with_capacity(raw_pairs.len());
    let mut right_doc_lines: Vec<Option<u32>> = Vec::with_capacity(raw_pairs.len());
    let mut right_line_counter = 0u32;

    for (left, right, _) in &raw_pairs {
        if let Some(cell) = left {
            let start = left_doc.len();
            left_doc.push_str(&cell.text);
            let end = left_doc.len();
            left_doc.push('\n');
            left_offsets.push(Some((start, end)));
            left_doc_lines.push(Some(left_line_counter));
            left_line_counter += 1;
        } else {
            left_offsets.push(None);
            left_doc_lines.push(None);
        }
        if let Some(cell) = right {
            let start = right_doc.len();
            right_doc.push_str(&cell.text);
            let end = right_doc.len();
            right_doc.push('\n');
            right_offsets.push(Some((start, end)));
            right_doc_lines.push(Some(right_line_counter));
            right_line_counter += 1;
        } else {
            right_offsets.push(None);
            right_doc_lines.push(None);
        }
    }

    let first_line = right_doc
        .lines()
        .next()
        .or_else(|| left_doc.lines().next());
    let lang = kernel.detect_language(Path::new(rel_path), first_line);
    let tab_size = editing::tab_size_for_language(&lang).tab_size.max(2);

    let left_spans = if !left_doc.is_empty() {
        kernel.highlight_document(&lang, &left_doc)
    } else {
        Vec::new()
    };
    let right_spans = if !right_doc.is_empty() {
        kernel.highlight_document(&lang, &right_doc)
    } else {
        Vec::new()
    };

    // Map old/new line numbers -> syntax span slices & doc_line indices for Unified mode reuse.
    let mut old_line_spans: std::collections::HashMap<u32, (usize, usize)> =
        std::collections::HashMap::with_capacity(raw_pairs.len());
    let mut new_line_spans: std::collections::HashMap<u32, (usize, usize)> =
        std::collections::HashMap::with_capacity(raw_pairs.len());
    let mut old_line_doc_line: std::collections::HashMap<u32, u32> =
        std::collections::HashMap::with_capacity(raw_pairs.len());
    let mut new_line_doc_line: std::collections::HashMap<u32, u32> =
        std::collections::HashMap::with_capacity(raw_pairs.len());
    for (idx, (left, right, _)) in raw_pairs.iter().enumerate() {
        if let (Some(cell), Some(off)) = (left, left_offsets[idx])
            && let Some(ln) = cell.line_no
        {
            old_line_spans.insert(ln, off);
            if let Some(dl) = left_doc_lines[idx] {
                old_line_doc_line.insert(ln, dl);
            }
        }
        if let (Some(cell), Some(off)) = (right, right_offsets[idx])
            && let Some(ln) = cell.line_no
        {
            new_line_spans.insert(ln, off);
            if let Some(dl) = right_doc_lines[idx] {
                new_line_doc_line.insert(ln, dl);
            }
        }
    }

    // 3. Build rendered Side-by-Side rows + hunk row ranges.
    let hunk_kinds: Vec<DiffHunkKind> = diff.hunks.iter().map(|h| h.kind).collect();
    let mut sbs_hunk_ranges: Vec<Option<Range<usize>>> = vec![None; diff.hunks.len()];
    let mut sbs_rows = Vec::with_capacity(raw_pairs.len());
    let mut seen_sbs_hunks = HashSet::new();

    for (idx, (left, right, hunk_id)) in raw_pairs.iter().enumerate() {
        let is_hunk_start = hunk_id.is_some_and(|hid| seen_sbs_hunks.insert(hid));
        let hunk_kind = hunk_id.and_then(|hid| hunk_kinds.get(hid).copied());
        if let Some(hid) = *hunk_id
            && let Some(slot) = sbs_hunk_ranges.get_mut(hid)
        {
            match slot {
                Some(r) => r.end = idx + 1,
                None => *slot = Some(idx..idx + 1),
            }
        }

        let r_left = left.map(|cell| {
            let line_syntax = left_offsets[idx]
                .map(|(s, e)| slice_spans_for_line(&left_spans, s, e))
                .unwrap_or_default();
            let inline_bg = inline_bg_for(cell.kind, true);
            RenderedSbsCell {
                line_no: cell.line_no,
                doc_line: left_doc_lines[idx].unwrap_or(0),
                kind: cell.kind,
                code: render_highlighted_line(
                    &cell.text,
                    tab_size,
                    &line_syntax,
                    &cell.inline_highlights,
                    inline_bg,
                    theme,
                ),
            }
        });
        let r_right = right.map(|cell| {
            let line_syntax = right_offsets[idx]
                .map(|(s, e)| slice_spans_for_line(&right_spans, s, e))
                .unwrap_or_default();
            let inline_bg = inline_bg_for(cell.kind, false);
            RenderedSbsCell {
                line_no: cell.line_no,
                doc_line: right_doc_lines[idx].unwrap_or(0),
                kind: cell.kind,
                code: render_highlighted_line(
                    &cell.text,
                    tab_size,
                    &line_syntax,
                    &cell.inline_highlights,
                    inline_bg,
                    theme,
                ),
            }
        });

        sbs_rows.push(RenderedSbsRow {
            left: r_left,
            right: r_right,
            hunk_id: *hunk_id,
            is_hunk_start,
            hunk_kind,
        });
    }

    // 4. Build rendered Unified rows (skipping raw `@@` headers) + hunk row ranges.
    let mut uni_hunk_ranges: Vec<Option<Range<usize>>> = vec![None; diff.hunks.len()];
    let mut uni_rows = Vec::with_capacity(diff.unified.len());
    let mut seen_uni_hunks = HashSet::new();

    for row in &diff.unified {
        if row.kind == DiffLineKind::Header {
            continue;
        }
        let uni_idx = uni_rows.len();
        let is_hunk_start = row.hunk_id.is_some_and(|hid| seen_uni_hunks.insert(hid));
        let hunk_kind = row.hunk_id.and_then(|hid| hunk_kinds.get(hid).copied());
        if let Some(hid) = row.hunk_id
            && let Some(slot) = uni_hunk_ranges.get_mut(hid)
        {
            match slot {
                Some(r) => r.end = uni_idx + 1,
                None => *slot = Some(uni_idx..uni_idx + 1),
            }
        }

        let (line_syntax, doc_line) = match row.kind {
            DiffLineKind::Deleted => (
                row.old_line
                    .and_then(|ln| old_line_spans.get(&ln).copied())
                    .map(|(s, e)| slice_spans_for_line(&left_spans, s, e))
                    .unwrap_or_default(),
                row.old_line
                    .and_then(|ln| old_line_doc_line.get(&ln).copied())
                    .unwrap_or_else(|| row.old_line.unwrap_or(1).saturating_sub(1)),
            ),
            _ => (
                row.new_line
                    .and_then(|ln| new_line_spans.get(&ln).copied())
                    .map(|(s, e)| slice_spans_for_line(&right_spans, s, e))
                    .unwrap_or_default(),
                row.new_line
                    .and_then(|ln| new_line_doc_line.get(&ln).copied())
                    .unwrap_or_else(|| row.new_line.unwrap_or(1).saturating_sub(1)),
            ),
        };
        let inline_bg = match row.kind {
            DiffLineKind::Deleted => Some(DIFF_DEL_INLINE_BG),
            DiffLineKind::Added => Some(DIFF_ADD_INLINE_BG),
            DiffLineKind::Modified => Some(DIFF_MOD_INLINE_BG),
            _ => None,
        };
        uni_rows.push(RenderedUniRow {
            kind: row.kind,
            old_line: row.old_line,
            new_line: row.new_line,
            doc_line,
            code: render_highlighted_line(
                &row.text,
                tab_size,
                &line_syntax,
                &row.inline_highlights,
                inline_bg,
                theme,
            ),
            hunk_id: row.hunk_id,
            is_hunk_start,
            hunk_kind,
        });
    }

    let hunks = diff
        .hunks
        .iter()
        .enumerate()
        .map(|(id, h)| RenderedHunkMeta {
            id,
            kind: h.kind,
            sbs_range: sbs_hunk_ranges[id].clone().unwrap_or(0..0),
            uni_range: uni_hunk_ranges[id].clone().unwrap_or(0..0),
            new_start_line: h.new_start_line.max(1),
        })
        .collect();

    let mut max_sbs_line_cols = 0usize;
    for row in &sbs_rows {
        if let Some(cell) = &row.left {
            max_sbs_line_cols = max_sbs_line_cols.max(display_columns(&cell.code.text));
        }
        if let Some(cell) = &row.right {
            max_sbs_line_cols = max_sbs_line_cols.max(display_columns(&cell.code.text));
        }
    }
    let max_uni_line_cols = uni_rows
        .iter()
        .map(|row| display_columns(&row.code.text))
        .max()
        .unwrap_or(0);

    Arc::new(RenderedDiffData {
        sbs_rows,
        uni_rows,
        hunks,
        language: lang,
        tab_size,
        left_doc: Arc::new(left_doc),
        right_doc: Arc::new(right_doc),
        max_sbs_line_cols,
        max_uni_line_cols,
    })
}

fn inline_bg_for(kind: DiffLineKind, is_left: bool) -> Option<u32> {
    match kind {
        DiffLineKind::Modified => Some(DIFF_MOD_INLINE_BG),
        DiffLineKind::Added => Some(DIFF_ADD_INLINE_BG),
        DiffLineKind::Deleted => Some(DIFF_DEL_INLINE_BG),
        DiffLineKind::Context | DiffLineKind::Header => {
            let _ = is_left;
            None
        }
    }
}

/// Extracts syntax highlight spans overlapping `[line_start, line_end)`, shifted to 0-based line offsets.
fn slice_spans_for_line(
    spans: &[HighlightSpan],
    line_start: usize,
    line_end: usize,
) -> Vec<(Range<usize>, &'static str)> {
    if line_start >= line_end || spans.is_empty() {
        return Vec::new();
    }
    let first = spans.partition_point(|sp| sp.bytes.end <= line_start);
    let mut out = Vec::new();
    for sp in &spans[first..] {
        if sp.bytes.start >= line_end {
            break;
        }
        let s = sp.bytes.start.max(line_start) - line_start;
        let e = sp.bytes.end.min(line_end) - line_start;
        if e > s {
            out.push((s..e, theme_token_name(sp.kind)));
        }
    }
    out
}

/// Expands `\t` to spaces aligned on `tab_size` columns and returns `(expanded_text, offset_map)`
/// where `offset_map` is `None` (zero allocation identity mapping) when `raw` has no tabs.
fn expand_tabs_with_map(raw: &str, tab_size: usize) -> (String, Option<Vec<usize>>) {
    if !raw.contains('\t') {
        return (raw.to_owned(), None);
    }
    let mut expanded = String::with_capacity(raw.len() + 16);
    let mut map = vec![0usize; raw.len() + 1];
    let mut col = 0usize;
    for (byte_idx, ch) in raw.char_indices() {
        let exp_start = expanded.len();
        let ch_len = ch.len_utf8();
        map[byte_idx..byte_idx + ch_len].fill(exp_start);
        if ch == '\t' {
            let spaces = tab_size - (col % tab_size);
            for _ in 0..spaces {
                expanded.push(' ');
            }
            col += spaces;
        } else {
            expanded.push(ch);
            col += 1;
        }
    }
    map[raw.len()] = expanded.len();
    (expanded, Some(map))
}

/// Builds a `RenderedCodeLine` by expanding tabs and merging syntax foreground styles
/// with optional inline word-diff background highlights across exact byte boundaries.
fn render_highlighted_line(
    raw_text: &str,
    tab_size: usize,
    syntax_spans: &[(Range<usize>, &'static str)],
    inline_ranges: &[Range<usize>],
    inline_bg: Option<u32>,
    theme: &HighlightTheme,
) -> RenderedCodeLine {
    let (expanded, offset_map) = expand_tabs_with_map(raw_text, tab_size);
    let raw_shared = SharedString::from(raw_text.to_owned());
    if expanded.is_empty() {
        return RenderedCodeLine {
            text: SharedString::from(" "),
            raw_text: raw_shared,
            highlights: Vec::new(),
        };
    }

    let map_range = |r: &Range<usize>| -> Option<Range<usize>> {
        let (s, e) = match offset_map.as_deref() {
            Some(map) => (*map.get(r.start)?, *map.get(r.end)?),
            None => (r.start, r.end),
        };
        (e > s && e <= expanded.len()).then_some(s..e)
    };

    let mapped_syntax: Vec<(Range<usize>, HighlightStyle)> = syntax_spans
        .iter()
        .filter_map(|(r, token)| {
            let mr = map_range(r)?;
            let style = theme.style(token)?;
            Some((mr, style))
        })
        .collect();

    let mapped_inline: Vec<Range<usize>> = if inline_bg.is_some() {
        inline_ranges.iter().filter_map(map_range).collect()
    } else {
        Vec::new()
    };

    if mapped_syntax.is_empty() && mapped_inline.is_empty() {
        return RenderedCodeLine {
            text: SharedString::from(expanded),
            raw_text: raw_shared,
            highlights: Vec::new(),
        };
    }

    // Collect all boundary breakpoints so every output segment has a single merged HighlightStyle.
    let mut bounds: Vec<usize> = Vec::with_capacity(
        (mapped_syntax.len() + mapped_inline.len()) * 2 + 2,
    );
    for (r, _) in &mapped_syntax {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    for r in &mapped_inline {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    bounds.sort_unstable();
    bounds.dedup();

    let inline_bg_hsla = inline_bg.map(c);
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut syn_idx = 0usize;
    let mut inl_idx = 0usize;

    for win in bounds.windows(2) {
        let (seg_start, seg_end) = (win[0], win[1]);
        if seg_start >= seg_end {
            continue;
        }
        while syn_idx < mapped_syntax.len() && mapped_syntax[syn_idx].0.end <= seg_start {
            syn_idx += 1;
        }
        while inl_idx < mapped_inline.len() && mapped_inline[inl_idx].end <= seg_start {
            inl_idx += 1;
        }
        let syn_style = mapped_syntax
            .get(syn_idx)
            .filter(|(r, _)| r.start <= seg_start && r.end >= seg_end)
            .map(|(_, st)| *st);
        let has_inline = mapped_inline
            .get(inl_idx)
            .is_some_and(|r| r.start <= seg_start && r.end >= seg_end);

        if syn_style.is_none() && !has_inline {
            continue;
        }
        let mut style = syn_style.unwrap_or_default();
        if has_inline {
            style.background_color = inline_bg_hsla;
        }
        highlights.push((seg_start..seg_end, style));
    }

    RenderedCodeLine {
        text: SharedString::from(expanded),
        raw_text: raw_shared,
        highlights,
    }
}

/// Builds the visible display row index list, folding long unchanged blocks when enabled.
fn build_display_rows(
    total_rows: usize,
    hunk_ranges: &[Range<usize>],
    collapse_unchanged: bool,
    expanded_folds: &HashSet<usize>,
    line_no_at: impl Fn(usize) -> Option<u32>,
) -> Vec<DisplayRow> {
    if !collapse_unchanged || hunk_ranges.is_empty() {
        return (0..total_rows).map(DisplayRow::Content).collect();
    }

    // Build merged visible intervals: `[hunk.start - ctx, hunk.end + ctx)`.
    let mut visible: Vec<Range<usize>> = Vec::with_capacity(hunk_ranges.len());
    for hr in hunk_ranges {
        if hr.is_empty() {
            continue;
        }
        let s = hr.start.saturating_sub(DIFF_FOLD_CONTEXT_LINES);
        let e = (hr.end + DIFF_FOLD_CONTEXT_LINES).min(total_rows);
        if let Some(last) = visible.last_mut()
            && s <= last.end
        {
            last.end = last.end.max(e);
        } else {
            visible.push(s..e);
        }
    }

    let mut out = Vec::with_capacity(total_rows.min(512));
    let mut cursor = 0usize;
    let mut fold_id = 0usize;

    for vis in visible {
        if vis.start > cursor {
            let hidden = vis.start - cursor;
            if hidden <= 3 || expanded_folds.contains(&fold_id) {
                for ix in cursor..vis.start {
                    out.push(DisplayRow::Content(ix));
                }
            } else {
                out.push(DisplayRow::Folded {
                    fold_id,
                    hidden_count: hidden,
                    first_line: line_no_at(cursor),
                    last_line: line_no_at(vis.start.saturating_sub(1)),
                });
            }
            fold_id += 1;
        }
        for ix in vis.start..vis.end {
            out.push(DisplayRow::Content(ix));
        }
        cursor = vis.end;
    }

    if cursor < total_rows {
        let hidden = total_rows - cursor;
        if hidden <= 3 || expanded_folds.contains(&fold_id) {
            for ix in cursor..total_rows {
                out.push(DisplayRow::Content(ix));
            }
        } else {
            out.push(DisplayRow::Folded {
                fold_id,
                hidden_count: hidden,
                first_line: line_no_at(cursor),
                last_line: line_no_at(total_rows.saturating_sub(1)),
            });
        }
    }

    out
}

/// Returns the visible display-row count for `mode`, accounting for collapsed unchanged folds.
pub(crate) fn diff_display_row_count(
    rendered: &RenderedDiffData,
    mode: DiffViewMode,
    collapse_unchanged: bool,
    expanded_folds: &HashSet<usize>,
) -> usize {
    let total = match mode {
        DiffViewMode::SideBySide => rendered.sbs_rows.len(),
        DiffViewMode::Unified => rendered.uni_rows.len(),
    };
    if !collapse_unchanged || rendered.hunks.is_empty() {
        return total;
    }
    let hunk_ranges: Vec<Range<usize>> = rendered
        .hunks
        .iter()
        .map(|hm| match mode {
            DiffViewMode::SideBySide => hm.sbs_range.clone(),
            DiffViewMode::Unified => hm.uni_range.clone(),
        })
        .collect();
    build_display_rows(total, &hunk_ranges, true, expanded_folds, |_| None).len()
}

/// Resolves the display-list index corresponding to a hunk's first row so `scroll_to_item`
/// lands accurately in both Full-File and Collapse-Unchanged modes.
pub(crate) fn display_row_index_for_hunk(
    rendered: &RenderedDiffData,
    mode: DiffViewMode,
    collapse_unchanged: bool,
    expanded_folds: &HashSet<usize>,
    hunk_idx: usize,
) -> Option<usize> {
    let h = rendered.hunks.get(hunk_idx)?;
    let target_content_row = match mode {
        DiffViewMode::SideBySide => h.sbs_range.start,
        DiffViewMode::Unified => h.uni_range.start,
    };
    if !collapse_unchanged {
        return Some(target_content_row);
    }
    let hunk_ranges: Vec<Range<usize>> = rendered
        .hunks
        .iter()
        .map(|hm| match mode {
            DiffViewMode::SideBySide => hm.sbs_range.clone(),
            DiffViewMode::Unified => hm.uni_range.clone(),
        })
        .collect();
    let total = match mode {
        DiffViewMode::SideBySide => rendered.sbs_rows.len(),
        DiffViewMode::Unified => rendered.uni_rows.len(),
    };
    let rows = build_display_rows(total, &hunk_ranges, true, expanded_folds, |_| None);
    rows.iter().position(|r| matches!(r, DisplayRow::Content(ix) if *ix == target_content_row))
}

impl CodeWorkbenchView {
    pub(crate) fn render_git_diff_view(
        &self,
        active: &ActiveDiffView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mode = self.git.diff_mode;
        let soft_wrap = self.git.diff_soft_wrap;
        let collapse_unchanged = self.git.diff_collapse_unchanged;
        let ignore_ws = self.git.diff_ignore_whitespace;
        let hunk_count = active
            .rendered
            .as_ref()
            .map(|r| r.hunks.len())
            .unwrap_or(active.diff.hunks.len());
        let active_hunk = active.active_hunk.filter(|&i| i < hunk_count);
        let diff_counter_text = if hunk_count == 0 {
            "无差异".to_owned()
        } else if let Some(idx) = active_hunk {
            format!("{} / {}", idx + 1, hunk_count)
        } else {
            format!("{hunk_count} 处")
        };

        let multi_repo = self.git.repos.len() > 1;
        let display_path = if multi_repo {
            format!("{} / {}", active.repo_name, active.rel_path)
        } else {
            active.rel_path.clone()
        };
        let can_revert_hunk = active.source.can_revert_hunk();
        let is_deleted = active.source.is_deleted();
        let rollback_entry = matches!(active.source, DiffSource::WorkingTree { .. })
            .then(|| self.git.find_change(&active.repo_root, &active.rel_path).cloned())
            .flatten();
        let rollback_repo = active.repo_root.clone();

        let left_rev_label = if !active.diff.left_label.is_empty() {
            active.diff.left_label.clone()
        } else {
            match &active.source {
                DiffSource::WorkingTree { .. } => "HEAD".to_owned(),
                DiffSource::Stash { stash_ref } => format!("{stash_ref} 基准"),
                DiffSource::Commit { .. } => "父提交".to_owned(),
            }
        };
        let right_rev_label = if !active.diff.right_label.is_empty() {
            active.diff.right_label.clone()
        } else {
            match &active.source {
                DiffSource::WorkingTree { .. } => "当前工作区".to_owned(),
                DiffSource::Stash { stash_ref } => stash_ref.clone(),
                DiffSource::Commit { short_hash, .. } => short_hash.clone(),
            }
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.diff_end_selection(cx);
                }),
            )
            .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, _, cx| {
                let ctrl_only = (ev.modifiers.control || ev.modifiers.platform)
                    && !ev.modifiers.alt
                    && !ev.modifiers.shift;
                if !ctrl_only {
                    this.diff_set_ctrl_hover(None, cx);
                }
            }))
            // Row 1: Calm, streamlined Diff Toolbar (transparent inside island_surface, never overflows)
            .child({
                let weak_view = cx.entity().downgrade();
                let rollback_entry_menu = rollback_entry.clone();
                let rollback_repo_menu = rollback_repo.clone();
                div()
                    .h(px(crate::theme::SUBBAR_HEIGHT))
                    .w_full()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(c(BORDER_SUBTLE))
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child({
                        let has_other_files = self.diff_file_nav_count() > 1;
                        let can_nav_hunk = hunk_count > 0 || has_other_files;
                        let at_first_hunk = active.active_hunk == Some(0) || hunk_count == 0;
                        let at_last_hunk = hunk_count == 0
                            || active.active_hunk.is_some_and(|i| i + 1 >= hunk_count);
                        let prev_tip = if at_first_hunk && has_other_files {
                            "上一处差异 · 跳至上一文件 (Shift+F7 / Alt+↑)"
                        } else {
                            "上一处差异 (Shift+F7 / Alt+↑)"
                        };
                        let next_tip = if at_last_hunk && has_other_files {
                            "下一处差异 · 跳至下一文件 (F7 / Alt+↓)"
                        } else {
                            "下一处差异 (F7 / Alt+↓)"
                        };
                        // Left: Prev/Next Difference + compact monospace counter
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .child(
                                crate::ui::ghost_pill_trigger("code-diff-prev-hunk", false)
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .justify_center()
                                    .tooltip(tip(prev_tip))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.diff_jump_hunk(-1, cx);
                                    }))
                                    .child(icon(IconName::ArrowUp, 14.0).text_color(c(
                                        if can_nav_hunk {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        },
                                    ))),
                            )
                            .child(
                                crate::ui::ghost_pill_trigger("code-diff-next-hunk", false)
                                    .w(px(26.0))
                                    .h(px(26.0))
                                    .justify_center()
                                    .tooltip(tip(next_tip))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.diff_jump_hunk(1, cx);
                                    }))
                                    .child(icon(IconName::ArrowDown, 14.0).text_color(c(
                                        if can_nav_hunk {
                                            TEXT_PRIMARY
                                        } else {
                                            TEXT_MUTED
                                        },
                                    ))),
                            )
                            .when(!active.loading && active.error.is_none(), |row| {
                                row.child(
                                    div()
                                        .px_1p5()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(text_caption())
                                        .text_color(c(TEXT_SECONDARY))
                                        .whitespace_nowrap()
                                        .child(diff_counter_text),
                                )
                            })
                    })
                    .child(
                        // Right: +A -D stats + unified compact action capsule + Close
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .flex_shrink_0()
                            .when(!active.loading && active.error.is_none(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(text_caption())
                                        .child(
                                            div()
                                                .text_color(c(ACCENT_GREEN))
                                                .child(format!("+{}", active.diff.additions)),
                                        )
                                        .child(
                                            div()
                                                .text_color(c(ACCENT_RED))
                                                .child(format!("-{}", active.diff.deletions)),
                                        ),
                                )
                            })
                            .child(
                                crate::ui::toolbar_group()
                                    .child(
                                        crate::ui::toolbar_group_item(
                                            "code-diff-soft-wrap",
                                            soft_wrap,
                                        )
                                        .w(px(26.0))
                                        .tooltip(tip(if soft_wrap {
                                            "关闭自动换行（切换为单行横向滚动）"
                                        } else {
                                            "开启自动换行（完整展示超长行）"
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_diff_soft_wrap(cx);
                                        }))
                                        .child(icon(IconName::TextWrap, 14.0)),
                                    )
                                    .child(crate::ui::toolbar_group_divider())
                                    .when(!is_deleted, |g| {
                                        g.child(
                                            crate::ui::toolbar_group_item(
                                                "code-diff-open-source",
                                                false,
                                            )
                                            .w(px(26.0))
                                            .tooltip(tip("跳转到源码 (F4)"))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.diff_jump_to_source(window, cx);
                                            }))
                                            .child(icon(IconName::FileCode, 14.0)),
                                        )
                                        .child(crate::ui::toolbar_group_divider())
                                    })
                                    .child(
                                        Popover::new("code-diff-more-popover")
                                            .anchor(Anchor::TopRight)
                                            .appearance(false)
                                            .trigger(
                                                Button::new("code-diff-more-btn")
                                                    .ghost()
                                                    .xsmall()
                                                    .compact()
                                                    .w(px(26.0))
                                                    .h(px(22.0))
                                                    .tooltip("视图与操作")
                                                    .child(
                                                        icon(IconName::Ellipsis, 14.0)
                                                            .text_color(c(TEXT_SECONDARY)),
                                                    ),
                                            )
                                            .content(move |_, _window, cx| {
                                                let pop = cx.entity();
                                                let v_sbs = weak_view.clone();
                                                let v_uni = weak_view.clone();
                                                let v_wrap = weak_view.clone();
                                                let v_fold = weak_view.clone();
                                                let v_ws = weak_view.clone();
                                                let v_rb = weak_view.clone();
                                                let pop_sbs = pop.clone();
                                                let pop_uni = pop.clone();
                                                let pop_wrap = pop.clone();
                                                let pop_fold = pop.clone();
                                                let pop_ws = pop.clone();
                                                let pop_rb = pop;
                                                let rb_entry = rollback_entry_menu.clone();
                                                let rb_repo = rollback_repo_menu.clone();

                                                crate::ui::menu_panel()
                                                    .min_w(px(210.0))
                                                    .mt_1()
                                                    .child(crate::ui::menu_section_header(
                                                        "对比布局",
                                                        None,
                                                    ))
                                                    .child(
                                                        crate::ui::menu_item_row(
                                                            "code-diff-menu-sbs",
                                                            mode == DiffViewMode::SideBySide,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_sbs.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v_sbs.update(cx, |this, cx| {
                                                                this.set_diff_view_mode(
                                                                    DiffViewMode::SideBySide,
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(crate::ui::menu_label(
                                                            IconName::Columns2,
                                                            TEXT_SECONDARY,
                                                            "并排对比",
                                                        ))
                                                        .when(
                                                            mode == DiffViewMode::SideBySide,
                                                            |d| {
                                                                d.child(
                                                                    icon(IconName::Check, 14.0)
                                                                        .text_color(c(ACCENT_BLUE)),
                                                                )
                                                            },
                                                        ),
                                                    )
                                                    .child(
                                                        crate::ui::menu_item_row(
                                                            "code-diff-menu-uni",
                                                            mode == DiffViewMode::Unified,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_uni.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v_uni.update(cx, |this, cx| {
                                                                this.set_diff_view_mode(
                                                                    DiffViewMode::Unified,
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(crate::ui::menu_label(
                                                            IconName::Rows2,
                                                            TEXT_SECONDARY,
                                                            "单栏对照",
                                                        ))
                                                        .when(
                                                            mode == DiffViewMode::Unified,
                                                            |d| {
                                                                d.child(
                                                                    icon(IconName::Check, 14.0)
                                                                        .text_color(c(ACCENT_BLUE)),
                                                                )
                                                            },
                                                        ),
                                                    )
                                                    .child(crate::ui::menu_divider())
                                                    .child(
                                                        crate::ui::menu_item_row(
                                                            "code-diff-menu-wrap",
                                                            false,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_wrap.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v_wrap.update(cx, |this, cx| {
                                                                this.toggle_diff_soft_wrap(cx);
                                                            });
                                                        })
                                                        .child(crate::ui::menu_label(
                                                            IconName::TextWrap,
                                                            TEXT_SECONDARY,
                                                            "自动换行",
                                                        ))
                                                        .when(soft_wrap, |d| {
                                                            d.child(
                                                                icon(IconName::Check, 14.0)
                                                                    .text_color(c(ACCENT_BLUE)),
                                                            )
                                                        }),
                                                    )
                                                    .child(
                                                        crate::ui::menu_item_row(
                                                            "code-diff-menu-fold",
                                                            false,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_fold.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v_fold.update(cx, |this, cx| {
                                                                this.toggle_diff_collapse_unchanged(
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(crate::ui::menu_label(
                                                            IconName::ChevronsDownUp,
                                                            TEXT_SECONDARY,
                                                            "仅看变更上下文",
                                                        ))
                                                        .when(collapse_unchanged, |d| {
                                                            d.child(
                                                                icon(IconName::Check, 14.0)
                                                                    .text_color(c(ACCENT_BLUE)),
                                                            )
                                                        }),
                                                    )
                                                    .child(
                                                        crate::ui::menu_item_row(
                                                            "code-diff-menu-ws",
                                                            false,
                                                        )
                                                        .on_click(move |_, window, cx| {
                                                            pop_ws.update(cx, |st, cx| {
                                                                st.dismiss(window, cx);
                                                            });
                                                            let _ = v_ws.update(cx, |this, cx| {
                                                                this.toggle_diff_ignore_whitespace(
                                                                    cx,
                                                                );
                                                            });
                                                        })
                                                        .child(crate::ui::menu_label(
                                                            IconName::Space,
                                                            TEXT_SECONDARY,
                                                            "忽略空白差异",
                                                        ))
                                                        .when(ignore_ws, |d| {
                                                            d.child(
                                                                icon(IconName::Check, 14.0)
                                                                    .text_color(c(ACCENT_BLUE)),
                                                            )
                                                        }),
                                                    )
                                                    .when_some(rb_entry, |menu, entry| {
                                                        menu.child(crate::ui::menu_divider()).child(
                                                            crate::ui::menu_danger_row(
                                                                "code-diff-menu-rollback",
                                                            )
                                                            .on_click(move |_, window, cx| {
                                                                pop_rb.update(cx, |st, cx| {
                                                                    st.dismiss(window, cx);
                                                                });
                                                                let _ = v_rb.update(
                                                                    cx,
                                                                    |this, cx| {
                                                                        this.git_rollback_entries(
                                                                            rb_repo.clone(),
                                                                            vec![entry.clone()],
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                );
                                                            })
                                                            .child(crate::ui::menu_label(
                                                                IconName::Undo2,
                                                                ACCENT_RED,
                                                                "回滚整个文件改动",
                                                            )),
                                                        )
                                                    })
                                            }),
                                    ),
                            )
                            .child(
                                crate::ui::icon_action_trigger("code-diff-close-btn", false)
                                    .tooltip(tip("关闭 Diff 视图 (Esc)"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_diff_view(cx);
                                    }))
                                    .child(icon(IconName::X, 14.0)),
                            ),
                    )
            })
            // Notice banner (mirrors Code Editor pane so Diff copy / nav / revert notices stay visible)
            .when_some(self.notice.as_ref(), |d, (msg, is_err)| {
                let err = *is_err;
                let full_notice = SharedString::from(msg.clone());
                d.child(
                    div()
                        .w_full()
                        .flex_shrink_0()
                        .px_3()
                        .py_1()
                        .bg(c(if err {
                            crate::theme::ACCENT_RED_BG
                        } else {
                            crate::theme::BG_CARD
                        }))
                        .border_b_1()
                        .border_color(c(BORDER_SUBTLE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .id("code-diff-notice-text")
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(text_caption())
                                .text_color(if err {
                                    c(ACCENT_RED)
                                } else {
                                    c(TEXT_SECONDARY)
                                })
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(full_notice.clone())
                                        .build(window, cx)
                                })
                                .child(msg.clone()),
                        )
                        .child(
                            div()
                                .id("code-diff-notice-dismiss")
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notice = None;
                                    cx.notify();
                                }))
                                .child(icon(IconName::X, 11.0).text_color(c(TEXT_MUTED))),
                        ),
                )
            })
            // Row 2: IDEA Revision / File Sub-header bar
            .child(self.render_revision_subbar(
                mode,
                &left_rev_label,
                &right_rev_label,
                &display_path,
            ))
            // Main Diff Canvas
            .child(if active.loading {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::theme::text_ui())
                    .text_color(c(TEXT_MUTED))
                    .child("正在加载并解析语法高亮 Diff...")
                    .into_any_element()
            } else if let Some(ref err) = active.error {
                div()
                    .flex_1()
                    .p_6()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(icon(IconName::TriangleAlert, 20.0).text_color(c(ACCENT_AMBER)))
                    .child(
                        div()
                            .text_size(crate::theme::text_ui())
                            .text_color(c(TEXT_SECONDARY))
                            .child(err.clone()),
                    )
                    .into_any_element()
            } else if active.diff.is_binary {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::theme::text_ui())
                    .text_color(c(TEXT_MUTED))
                    .child("二进制文件，暂不支持文本 Diff 对比")
                    .into_any_element()
            } else if active.diff.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(crate::theme::text_ui())
                    .text_color(c(TEXT_MUTED))
                    .child("文件内容无文本差异")
                    .into_any_element()
            } else if let Some(ref rendered) = active.rendered {
                match mode {
                    DiffViewMode::SideBySide => self.render_side_by_side_body(
                        active,
                        Arc::clone(rendered),
                        can_revert_hunk,
                        collapse_unchanged,
                        active_hunk,
                        cx,
                    ),
                    DiffViewMode::Unified => self.render_unified_body(
                        active,
                        Arc::clone(rendered),
                        can_revert_hunk,
                        collapse_unchanged,
                        active_hunk,
                        cx,
                    ),
                }
            } else {
                div().flex_1().into_any_element()
            })
    }

    fn render_revision_subbar(
        &self,
        mode: DiffViewMode,
        left_label: &str,
        right_label: &str,
        display_path: &str,
    ) -> AnyElement {
        let left_tip = format!("{left_label} · {display_path}");
        let right_tip = format!("{right_label} · {display_path}");
        let uni_tip = display_path.to_owned();
        match mode {
            DiffViewMode::SideBySide => div()
                .h(px(26.0))
                .w_full()
                .flex_shrink_0()
                .bg(c(BG_PANEL))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_center()
                .child(
                    div()
                        .id("code-diff-rev-left")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(left_tip.clone())
                                .build(window, cx)
                        })
                        .child(icon(IconName::GitCommitHorizontal, 12.0).text_color(c(TEXT_MUTED)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(crate::theme::text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(left_label.to_owned()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(display_path.to_owned()),
                        ),
                )
                // Center spine spacer matching `DIFF_SBS_SPINE_WIDTH` (`44px + 16px + 44px = 104px`)
                .child(
                    div()
                        .w(px(DIFF_SBS_SPINE_WIDTH))
                        .h_full()
                        .flex_shrink_0()
                        .bg(c(DIFF_SPINE_BG))
                        .border_x_1()
                        .border_color(c(BORDER_SUBTLE)),
                )
                .child(
                    div()
                        .id("code-diff-rev-right")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .tooltip(move |window, cx| {
                            gpui_component::tooltip::Tooltip::new(right_tip.clone())
                                .build(window, cx)
                        })
                        .child(icon(IconName::FileDiff, 12.0).text_color(c(ACCENT_BLUE)))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(crate::theme::text_caption())
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c(TEXT_PRIMARY))
                                .child(right_label.to_owned()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::theme::text_caption())
                                .text_color(c(TEXT_MUTED))
                                .child(display_path.to_owned()),
                        ),
                )
                // Minimap spacer matching `DIFF_MINIMAP_WIDTH`
                .child(div().w(px(DIFF_MINIMAP_WIDTH)).flex_shrink_0())
                .into_any_element(),
            DiffViewMode::Unified => div()
                .id("code-diff-rev-unified")
                .h(px(26.0))
                .w_full()
                .flex_shrink_0()
                .bg(c(BG_PANEL))
                .border_b_1()
                .border_color(c(BORDER_SUBTLE))
                .px_3()
                .flex()
                .items_center()
                .gap_2()
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(uni_tip.clone()).build(window, cx)
                })
                .child(icon(IconName::FileDiff, 12.0).text_color(c(ACCENT_BLUE)))
                .child(
                    div()
                        .truncate()
                        .text_size(crate::theme::text_caption())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c(TEXT_PRIMARY))
                        .child(display_path.to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(crate::theme::text_caption())
                        .text_color(c(TEXT_MUTED))
                        .child(format!("{left_label}  →  {right_label}")),
                )
                .into_any_element(),
        }
    }

    fn render_side_by_side_body(
        &self,
        active: &ActiveDiffView,
        rendered: Arc<RenderedDiffData>,
        can_revert_hunk: bool,
        collapse_unchanged: bool,
        active_hunk: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let soft_wrap = self.git.diff_soft_wrap;
        let typo = resolve_diff_typography(cx);
        let display_rows = collapse_unchanged.then(|| {
            let hunk_ranges: Vec<Range<usize>> =
                rendered.hunks.iter().map(|h| h.sbs_range.clone()).collect();
            Arc::new(build_display_rows(
                rendered.sbs_rows.len(),
                &hunk_ranges,
                true,
                &active.expanded_folds,
                |ix| {
                    rendered.sbs_rows.get(ix).and_then(|r| {
                        r.right
                            .as_ref()
                            .and_then(|c| c.line_no)
                            .or_else(|| r.left.as_ref().and_then(|c| c.line_no))
                    })
                },
            ))
        });
        let row_count = display_rows
            .as_ref()
            .map_or(rendered.sbs_rows.len(), |r| r.len());
        let rendered_for_list = Arc::clone(&rendered);
        let selection = active.selection;
        let hovered_symbol = active.hovered_ctrl_symbol.clone();
        let weak_view = cx.entity().downgrade();
        let minimap = self.render_diff_minimap(
            &rendered.hunks,
            rendered.sbs_rows.len(),
            true,
            active_hunk,
            cx,
        );

        if soft_wrap {
            let wrap_list = active.sbs_wrap_list.clone();
            if wrap_list.item_count() != row_count {
                wrap_list.reset_with_uniform_height(row_count, px(typo.row_height));
            }
            let wrap_list_sb = wrap_list.clone();
            let typo_wrap = typo.clone();
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            list(wrap_list, move |disp_ix, _window, _cx| {
                                let content_ix = match display_rows.as_deref() {
                                    Some(rows) => match rows.get(disp_ix) {
                                        Some(DisplayRow::Folded {
                                            fold_id,
                                            hidden_count,
                                            first_line,
                                            last_line,
                                        }) => {
                                            return render_folded_row(
                                                "sbs",
                                                *fold_id,
                                                *hidden_count,
                                                *first_line,
                                                *last_line,
                                                typo_wrap.row_height,
                                                weak_view.clone(),
                                            );
                                        }
                                        Some(DisplayRow::Content(ix)) => *ix,
                                        None => return div().into_any_element(),
                                    },
                                    None => disp_ix,
                                };
                                let Some(row) = rendered_for_list.sbs_rows.get(content_ix) else {
                                    return div().into_any_element();
                                };
                                let is_active_hunk =
                                    row.hunk_id.is_some() && row.hunk_id == active_hunk;
                                render_idea_sbs_row(
                                    content_ix,
                                    row,
                                    &rendered_for_list,
                                    &typo_wrap,
                                    selection,
                                    hovered_symbol.as_ref(),
                                    can_revert_hunk,
                                    is_active_hunk,
                                    true,
                                    0.0,
                                    weak_view.clone(),
                                )
                            })
                            .size_full(),
                        )
                        .vertical_scrollbar(&wrap_list_sb),
                )
                .child(minimap)
                .into_any_element();
        }

        let max_h = self.diff_max_h_scroll(active, cx);
        let h_scroll_px = active.h_scroll_px.clamp(0.0, max_h);
        let typo_uni = typo;
        let list_el = uniform_list(
            "code-git-diff-sbs-list",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, _cx| {
                let live_sel = this.git.active_diff.as_ref().and_then(|d| d.selection);
                let live_hov = this
                    .git
                    .active_diff
                    .as_ref()
                    .and_then(|d| d.hovered_ctrl_symbol.clone());
                range
                    .map(|disp_ix| {
                        let content_ix = match display_rows.as_deref() {
                            Some(rows) => match &rows[disp_ix] {
                                DisplayRow::Folded {
                                    fold_id,
                                    hidden_count,
                                    first_line,
                                    last_line,
                                } => {
                                    return render_folded_row(
                                        "sbs",
                                        *fold_id,
                                        *hidden_count,
                                        *first_line,
                                        *last_line,
                                        typo_uni.row_height,
                                        weak_view.clone(),
                                    );
                                }
                                DisplayRow::Content(ix) => *ix,
                            },
                            None => disp_ix,
                        };
                        let row = &rendered_for_list.sbs_rows[content_ix];
                        let is_active_hunk = row.hunk_id.is_some() && row.hunk_id == active_hunk;
                        render_idea_sbs_row(
                            content_ix,
                            row,
                            &rendered_for_list,
                            &typo_uni,
                            live_sel,
                            live_hov.as_ref(),
                            can_revert_hunk,
                            is_active_hunk,
                            false,
                            h_scroll_px,
                            weak_view.clone(),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&active.sbs_scroll)
        .flex_1()
        .h_full()
        .into_any_element();

        self.wrap_horizontal_scrollable_diff_body(
            active,
            DiffViewMode::SideBySide,
            rendered.max_sbs_line_cols,
            h_scroll_px,
            max_h,
            list_el,
            minimap,
            cx,
        )
    }

    fn render_unified_body(
        &self,
        active: &ActiveDiffView,
        rendered: Arc<RenderedDiffData>,
        can_revert_hunk: bool,
        collapse_unchanged: bool,
        active_hunk: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let soft_wrap = self.git.diff_soft_wrap;
        let typo = resolve_diff_typography(cx);
        let display_rows = collapse_unchanged.then(|| {
            let hunk_ranges: Vec<Range<usize>> =
                rendered.hunks.iter().map(|h| h.uni_range.clone()).collect();
            Arc::new(build_display_rows(
                rendered.uni_rows.len(),
                &hunk_ranges,
                true,
                &active.expanded_folds,
                |ix| {
                    rendered
                        .uni_rows
                        .get(ix)
                        .and_then(|r| r.new_line.or(r.old_line))
                },
            ))
        });
        let row_count = display_rows
            .as_ref()
            .map_or(rendered.uni_rows.len(), |r| r.len());
        let rendered_for_list = Arc::clone(&rendered);
        let selection = active.selection;
        let hovered_symbol = active.hovered_ctrl_symbol.clone();
        let weak_view = cx.entity().downgrade();
        let minimap = self.render_diff_minimap(
            &rendered.hunks,
            rendered.uni_rows.len(),
            false,
            active_hunk,
            cx,
        );

        if soft_wrap {
            let wrap_list = active.uni_wrap_list.clone();
            if wrap_list.item_count() != row_count {
                wrap_list.reset_with_uniform_height(row_count, px(typo.row_height));
            }
            let wrap_list_sb = wrap_list.clone();
            let typo_wrap = typo.clone();
            return div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .child(
                            list(wrap_list, move |disp_ix, _window, _cx| {
                                let content_ix = match display_rows.as_deref() {
                                    Some(rows) => match rows.get(disp_ix) {
                                        Some(DisplayRow::Folded {
                                            fold_id,
                                            hidden_count,
                                            first_line,
                                            last_line,
                                        }) => {
                                            return render_folded_row(
                                                "uni",
                                                *fold_id,
                                                *hidden_count,
                                                *first_line,
                                                *last_line,
                                                typo_wrap.row_height,
                                                weak_view.clone(),
                                            );
                                        }
                                        Some(DisplayRow::Content(ix)) => *ix,
                                        None => return div().into_any_element(),
                                    },
                                    None => disp_ix,
                                };
                                let Some(row) = rendered_for_list.uni_rows.get(content_ix) else {
                                    return div().into_any_element();
                                };
                                let is_active_hunk =
                                    row.hunk_id.is_some() && row.hunk_id == active_hunk;
                                render_idea_uni_row(
                                    content_ix,
                                    row,
                                    &rendered_for_list,
                                    &typo_wrap,
                                    selection,
                                    hovered_symbol.as_ref(),
                                    can_revert_hunk,
                                    is_active_hunk,
                                    true,
                                    0.0,
                                    weak_view.clone(),
                                )
                            })
                            .size_full(),
                        )
                        .vertical_scrollbar(&wrap_list_sb),
                )
                .child(minimap)
                .into_any_element();
        }

        let max_h = self.diff_max_h_scroll(active, cx);
        let h_scroll_px = active.h_scroll_px.clamp(0.0, max_h);
        let typo_uni = typo;
        let list_el = uniform_list(
            "code-git-diff-uni-list",
            row_count,
            cx.processor(move |this, range: Range<usize>, _window, _cx| {
                let live_sel = this.git.active_diff.as_ref().and_then(|d| d.selection);
                let live_hov = this
                    .git
                    .active_diff
                    .as_ref()
                    .and_then(|d| d.hovered_ctrl_symbol.clone());
                range
                    .map(|disp_ix| {
                        let content_ix = match display_rows.as_deref() {
                            Some(rows) => match &rows[disp_ix] {
                                DisplayRow::Folded {
                                    fold_id,
                                    hidden_count,
                                    first_line,
                                    last_line,
                                } => {
                                    return render_folded_row(
                                        "uni",
                                        *fold_id,
                                        *hidden_count,
                                        *first_line,
                                        *last_line,
                                        typo_uni.row_height,
                                        weak_view.clone(),
                                    );
                                }
                                DisplayRow::Content(ix) => *ix,
                            },
                            None => disp_ix,
                        };
                        let row = &rendered_for_list.uni_rows[content_ix];
                        let is_active_hunk = row.hunk_id.is_some() && row.hunk_id == active_hunk;
                        render_idea_uni_row(
                            content_ix,
                            row,
                            &rendered_for_list,
                            &typo_uni,
                            live_sel,
                            live_hov.as_ref(),
                            can_revert_hunk,
                            is_active_hunk,
                            false,
                            h_scroll_px,
                            weak_view.clone(),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&active.uni_scroll)
        .flex_1()
        .h_full()
        .into_any_element();

        self.wrap_horizontal_scrollable_diff_body(
            active,
            DiffViewMode::Unified,
            rendered.max_uni_line_cols,
            h_scroll_px,
            max_h,
            list_el,
            minimap,
            cx,
        )
    }

    /// Wraps a non-wrapped `uniform_list` Diff body with a viewport width probe, `Shift+Wheel` /
    /// trackpad horizontal scrolling, and an interactive bottom horizontal scrollbar whenever any
    /// line exceeds the visible code column width.
    #[allow(clippy::too_many_arguments)]
    fn wrap_horizontal_scrollable_diff_body(
        &self,
        active: &ActiveDiffView,
        mode: DiffViewMode,
        max_cols: usize,
        h_scroll_px: f32,
        max_h: f32,
        list_el: AnyElement,
        minimap: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport_slot = active.viewport_bounds_x.clone();
        let (viewport_origin_x, viewport_w) = active.viewport_bounds_x.get();
        let pane_w = diff_pane_code_width_px(viewport_w, mode);
        let content_w = pane_w + max_h;
        let dragging = active.h_scrollbar_drag.is_some();
        let track_w = (viewport_w - DIFF_MINIMAP_WIDTH - 16.0).max(80.0);
        let thumb_frac = if content_w > 1.0 {
            (pane_w / content_w).clamp(0.08, 1.0)
        } else {
            1.0
        };
        let thumb_w = (track_w * thumb_frac).max(28.0).min(track_w);
        let scrollable_track = (track_w - thumb_w).max(1.0);
        let thumb_left = if max_h > 0.5 {
            (h_scroll_px / max_h).clamp(0.0, 1.0) * scrollable_track
        } else {
            0.0
        };
        let weak_for_probe = cx.entity().downgrade();
        let typo = resolve_diff_typography(cx);
        let mono_px = f32::from(typo.mono_size);
        let row_height = typo.row_height;

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .relative()
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _window, cx| {
                let delta = ev.delta.pixel_delta(px(row_height));
                let dx = f32::from(delta.x);
                let dy = f32::from(delta.y);
                let horiz = if ev.modifiers.shift && dy.abs() > 0.01 {
                    -dy
                } else if dx.abs() > 0.01 {
                    -dx
                } else {
                    0.0
                };
                if horiz.abs() > 0.01 {
                    this.diff_scroll_horizontal_by(horiz, cx);
                    if ev.modifiers.shift {
                        cx.stop_propagation();
                    }
                }
            }))
            .when(dragging, |d| {
                d.on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, cx| {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        if let Some(ref mut a) = this.git.active_diff {
                            a.h_scrollbar_drag = None;
                        }
                        cx.notify();
                        return;
                    }
                    let drag_info = this
                        .git
                        .active_diff
                        .as_ref()
                        .and_then(|a| a.h_scrollbar_drag);
                    if let Some((start_x, start_scroll)) = drag_info
                        && max_h > 0.5
                    {
                        let delta_mouse = f32::from(ev.position.x) - start_x;
                        let target = start_scroll + (delta_mouse / scrollable_track) * max_h;
                        this.diff_set_horizontal_scroll(target, cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseUpEvent, _window, cx| {
                        if let Some(ref mut a) = this.git.active_diff {
                            a.h_scrollbar_drag = None;
                            cx.notify();
                        }
                    }),
                )
            })
            .child(
                gpui::canvas(
                    move |bounds, _window, cx| {
                        let next_origin_x = f32::from(bounds.origin.x);
                        let next_w = f32::from(bounds.size.width);
                        let (prev_origin_x, prev_w) = viewport_slot.get();
                        if (next_w - prev_w).abs() > 1.0 || (next_origin_x - prev_origin_x).abs() > 1.0
                        {
                            viewport_slot.set((next_origin_x, next_w));
                            // Trigger one refresh after first layout measurement so the bottom
                            // horizontal scrollbar appears immediately when lines overflow.
                            let prev_need =
                                compute_max_h_scroll_px(prev_w, mode, max_cols, mono_px) > 0.5;
                            let next_need =
                                compute_max_h_scroll_px(next_w, mode, max_cols, mono_px) > 0.5;
                            if prev_w <= 0.0 || prev_need != next_need {
                                let _ = weak_for_probe.update(cx, |_this, cx| cx.notify());
                            }
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(list_el)
                    .child(minimap),
            )
            .when(max_h > 0.5, |col| {
                col.child(
                    div()
                        .id("code-diff-h-scrollbar-bar")
                        .h(px(DIFF_H_SCROLLBAR_HEIGHT))
                        .w_full()
                        .flex_shrink_0()
                        .bg(c(BG_PANEL))
                        .border_t_1()
                        .border_color(c(BORDER_SUBTLE))
                        .px_2()
                        .pr(px(DIFF_MINIMAP_WIDTH + 8.0))
                        .flex()
                        .items_center()
                        .tooltip(tip("拖动或按住 Shift + 滚轮横向查看超长行"))
                        .child(
                            div()
                                .id("code-diff-h-scrollbar-track")
                                .relative()
                                .w_full()
                                .h(px(6.0))
                                .rounded_full()
                                .bg(c(EDITOR_BG))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                                        let click_x = f32::from(ev.position.x);
                                        let track_left = viewport_origin_x + 8.0;
                                        let rel = (click_x - track_left - thumb_w * 0.5).max(0.0);
                                        let frac = (rel / scrollable_track).clamp(0.0, 1.0);
                                        this.diff_set_horizontal_scroll(frac * max_h, cx);
                                    }),
                                )
                                .child(
                                    div()
                                        .id("code-diff-h-scrollbar-thumb")
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(px(thumb_left))
                                        .w(px(thumb_w))
                                        .rounded_full()
                                        .bg(c(if dragging { ACCENT_BLUE } else { BORDER_STRONG }))
                                        .hover(|s| s.bg(c(TEXT_MUTED)))
                                        .cursor_grab()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(
                                                move |this, ev: &MouseDownEvent, _window, cx| {
                                                    cx.stop_propagation();
                                                    if let Some(ref mut a) = this.git.active_diff {
                                                        a.h_scrollbar_drag = Some((
                                                            f32::from(ev.position.x),
                                                            a.h_scroll_px,
                                                        ));
                                                        cx.notify();
                                                    }
                                                },
                                            ),
                                        ),
                                ),
                        ),
                )
            })
            .into_any_element()
    }

    /// Right-edge proportional Diff Overview Minimap (IDEA signature scrollbar markers).
    fn render_diff_minimap(
        &self,
        hunks: &[RenderedHunkMeta],
        total_rows: usize,
        is_sbs: bool,
        active_hunk: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let total = total_rows.max(1) as f32;
        div()
            .w(px(DIFF_MINIMAP_WIDTH))
            .h_full()
            .flex_shrink_0()
            .relative()
            .bg(c(BG_PANEL))
            .border_l_1()
            .border_color(c(BORDER_SUBTLE))
            .children(hunks.iter().map(|h| {
                let range = if is_sbs { &h.sbs_range } else { &h.uni_range };
                let top_frac = (range.start as f32 / total).clamp(0.0, 0.98);
                let height_frac = ((range.len().max(1) as f32) / total).clamp(0.008, 1.0 - top_frac);
                let color = match h.kind {
                    DiffHunkKind::Modified => DIFF_MOD_ACCENT,
                    DiffHunkKind::Added => DIFF_ADD_ACCENT,
                    DiffHunkKind::Deleted => DIFF_DEL_ACCENT,
                };
                let is_active = active_hunk == Some(h.id);
                let hid = h.id;
                div()
                    .id(("diff-minimap-hunk", hid))
                    .absolute()
                    .left(px(1.0))
                    .right(px(1.0))
                    .top(relative(top_frac))
                    .h(relative(height_frac))
                    .min_h(px(4.0))
                    .rounded(px(1.0))
                    .bg(c(color))
                    .when(!is_active, |d| d.opacity(0.75))
                    .cursor_pointer()
                    .hover(|s| s.opacity(1.0))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(format!(
                            "跳转到第 {} 处差异",
                            hid + 1
                        ))
                        .build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.diff_scroll_to_hunk(hid, cx);
                    }))
            }))
            .into_any_element()
    }
}

fn line_bg_and_gutter(kind: DiffLineKind) -> (u32, u32) {
    match kind {
        DiffLineKind::Modified => (DIFF_MOD_LINE_BG, DIFF_MOD_GUTTER_BG),
        DiffLineKind::Added => (DIFF_ADD_LINE_BG, DIFF_ADD_GUTTER_BG),
        DiffLineKind::Deleted => (DIFF_DEL_LINE_BG, DIFF_DEL_GUTTER_BG),
        DiffLineKind::Context | DiffLineKind::Header => (EDITOR_BG, DIFF_SPINE_BG),
    }
}

fn hunk_accent_color(kind: DiffHunkKind) -> u32 {
    match kind {
        DiffHunkKind::Modified => DIFF_MOD_ACCENT,
        DiffHunkKind::Added => DIFF_ADD_ACCENT,
        DiffHunkKind::Deleted => DIFF_DEL_ACCENT,
    }
}

/// Builds a `StyledText` element with dynamic selection / Ctrl+Hover overlays and captures its
/// `TextLayout` handle for character-accurate mouse hit-testing.
fn build_interactive_code_text(
    code: &RenderedCodeLine,
    side: DiffPaneSide,
    row_ix: usize,
    selection: Option<DiffTextSelection>,
    hovered_symbol: Option<&DiffHoveredSymbol>,
) -> (AnyElement, TextLayout, bool) {
    let sel_range = selection.and_then(|s| {
        selection_range_for_row(&s, side, row_ix, code.text.len(), code.is_blank())
    });
    let hov_range = hovered_symbol
        .filter(|h| h.side == side && h.row_ix == row_ix)
        .map(|h| h.byte_range.clone());
    let has_hover = hov_range.is_some();
    let styled = if sel_range.is_some() || hov_range.is_some() {
        let highlights =
            apply_diff_overlay_highlights(&code.text, &code.highlights, sel_range, hov_range);
        StyledText::new(code.text.clone()).with_highlights(highlights)
    } else if code.highlights.is_empty() {
        StyledText::new(code.text.clone())
    } else {
        StyledText::new(code.text.clone()).with_highlights(code.highlights.iter().cloned())
    };
    let layout = styled.layout().clone();
    (styled.into_any_element(), layout, has_hover)
}

/// Attaches IDEA-grade mouse interaction handlers (drag selection, double/triple-click,
/// Shift+Click, Ctrl+Click code navigation, Ctrl+Hover underline, and right-click context menu)
/// to a single populated Diff code cell container.
#[allow(clippy::too_many_arguments)]
fn attach_diff_cell_interactions(
    container: gpui::Stateful<gpui::Div>,
    side: DiffPaneSide,
    row_ix: usize,
    code: &RenderedCodeLine,
    layout: TextLayout,
    has_hover: bool,
    left_end_byte: usize,
    rendered: &Arc<RenderedDiffData>,
    weak_view: &WeakEntity<CodeWorkbenchView>,
) -> gpui::Stateful<gpui::Div> {
    let text_down = code.text.clone();
    let text_right = code.text.clone();
    let text_move = code.text.clone();
    let is_blank = code.is_blank();
    let layout_down = layout.clone();
    let layout_right = layout.clone();
    let layout_move = layout;
    let weak_down = weak_view.clone();
    let weak_right = weak_view.clone();
    let weak_move = weak_view.clone();
    let rendered_move = Arc::clone(rendered);

    container
        .when(has_hover, |d| d.cursor_pointer())
        .when(!has_hover, |d| d.cursor_text())
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            let ctrl_only = (ev.modifiers.control || ev.modifiers.platform)
                && !ev.modifiers.alt
                && !ev.modifiers.shift;
            if ctrl_only {
                if let Ok(byte_idx) =
                    diff_cell_byte_index(&layout_down, ev.position, &text_down, is_blank, false)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    let _ = weak_down.update(cx, |this, cx| {
                        this.diff_navigate_at(
                            side,
                            row_ix,
                            byte_idx,
                            CodeNavMode::DeclarationOrUsages,
                            window,
                            cx,
                        );
                    });
                }
                return;
            }
            let byte_col =
                match diff_cell_byte_index(&layout_down, ev.position, &text_down, is_blank, true) {
                    Ok(i) | Err(i) => i,
                };
            cx.stop_propagation();
            let _ = weak_down.update(cx, |this, cx| {
                this.diff_begin_selection(
                    side,
                    DiffTextPos { row_ix, byte_col },
                    ev.click_count,
                    ev.modifiers.shift,
                    window,
                    cx,
                );
            });
        })
        .on_mouse_down(MouseButton::Right, move |ev: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let byte_col =
                match diff_cell_byte_index(&layout_right, ev.position, &text_right, is_blank, true)
                {
                    Ok(i) | Err(i) => i,
                };
            let pos = ev.position;
            let _ = weak_right.update(cx, |this, cx| {
                this.diff_prepare_context_click(side, row_ix, byte_col, window, cx);
                let Some(path) = this.active_diff_host_path() else {
                    return;
                };
                let (has_selection, has_caret, is_deleted) = this
                    .git
                    .active_diff
                    .as_ref()
                    .map(|active| {
                        let has_sel = active.selection.is_some_and(|s| !s.is_empty());
                        let has_c = active.selection.is_some();
                        let del = matches!(
                            active.source,
                            DiffSource::WorkingTree {
                                kind: GitFileKind::Deleted
                            }
                        );
                        (has_sel, has_c, del)
                    })
                    .unwrap_or((false, false, false));
                this.open_context_menu(
                    pos,
                    CodeContextMenuTarget::DiffArea {
                        path,
                        has_selection,
                        has_caret,
                        is_deleted,
                    },
                    cx,
                );
            });
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _window, cx| {
            let ctrl_only = (ev.modifiers.control || ev.modifiers.platform)
                && !ev.modifiers.alt
                && !ev.modifiers.shift;
            if ev.pressed_button != Some(MouseButton::Left) && !ctrl_only && !has_hover {
                return;
            }
            let _ = weak_move.update(cx, |this, cx| {
                let dragging_side = this
                    .git
                    .active_diff
                    .as_ref()
                    .and_then(|d| d.selection)
                    .filter(|s| s.dragging)
                    .map(|s| s.side);
                if let Some(d_side) = dragging_side {
                    if ev.pressed_button != Some(MouseButton::Left) {
                        this.diff_end_selection(cx);
                        return;
                    }
                    if d_side == side {
                        let byte_col = match diff_cell_byte_index(
                            &layout_move,
                            ev.position,
                            &text_move,
                            is_blank,
                            true,
                        ) {
                            Ok(i) | Err(i) => i,
                        };
                        this.diff_update_drag_selection(side, row_ix, byte_col, cx);
                    } else if d_side == DiffPaneSide::Left && side == DiffPaneSide::Right {
                        // Pointer crossed right past the center spine while selecting in Left pane:
                        // extend cleanly to the end of the Left line without bleeding into Right.
                        this.diff_update_drag_selection(DiffPaneSide::Left, row_ix, left_end_byte, cx);
                    } else if d_side == DiffPaneSide::Right && side == DiffPaneSide::Left {
                        // Pointer crossed left past the center spine while selecting in Right pane:
                        // clamp cleanly to column 0 of the Right line.
                        this.diff_update_drag_selection(DiffPaneSide::Right, row_ix, 0, cx);
                    }
                    return;
                }

                let ctrl_only = (ev.modifiers.control || ev.modifiers.platform)
                    && !ev.modifiers.alt
                    && !ev.modifiers.shift;
                if ctrl_only {
                    let next = diff_cell_byte_index(
                        &layout_move,
                        ev.position,
                        &text_move,
                        is_blank,
                        false,
                    )
                    .ok()
                    .and_then(|b| hover_symbol_at_byte(&rendered_move, side, row_ix, &text_move, b));
                    this.diff_set_ctrl_hover(next, cx);
                } else if this
                    .git
                    .active_diff
                    .as_ref()
                    .is_some_and(|d| d.hovered_ctrl_symbol.is_some())
                {
                    this.diff_set_ctrl_hover(None, cx);
                }
            });
        })
}

/// Renders one IntelliJ IDEA-style Side-by-Side row with the signature center line-number spine:
/// `[ Left Code ] | [ Left Line# ] [ Center Connector / >> Revert ] [ Right Line# ] | [ Right Code ]`.
#[allow(clippy::too_many_arguments)]
fn render_idea_sbs_row(
    ix: usize,
    row: &RenderedSbsRow,
    rendered: &Arc<RenderedDiffData>,
    typo: &DiffTypography,
    selection: Option<DiffTextSelection>,
    hovered_symbol: Option<&DiffHoveredSymbol>,
    can_revert_hunk: bool,
    is_active_hunk: bool,
    soft_wrap: bool,
    h_scroll_px: f32,
    weak_view: WeakEntity<CodeWorkbenchView>,
) -> AnyElement {
    let left_end_byte = row
        .left
        .as_ref()
        .map(|c| if c.code.is_blank() { 0 } else { c.code.text.len() })
        .unwrap_or(0);

    let (left_bg, left_gutter_bg, left_rail, left_line_no, left_cell_el) = match &row.left {
        Some(cell) => {
            let (bg, gbg) = line_bg_and_gutter(cell.kind);
            let rail = match cell.kind {
                DiffLineKind::Added => Some(DIFF_ADD_ACCENT),
                DiffLineKind::Deleted => Some(DIFF_DEL_ACCENT),
                DiffLineKind::Modified => Some(DIFF_MOD_ACCENT),
                DiffLineKind::Context | DiffLineKind::Header => None,
            };
            let (el, layout, has_hover) = build_interactive_code_text(
                &cell.code,
                DiffPaneSide::Left,
                ix,
                selection,
                hovered_symbol,
            );
            (
                bg,
                gbg,
                rail,
                cell.line_no.map(|n| n.to_string()).unwrap_or_default(),
                Some((el, layout, has_hover, &cell.code)),
            )
        }
        None => (DIFF_EMPTY_SLOT_BG, DIFF_SPINE_BG, None, String::new(), None),
    };

    let (right_bg, right_gutter_bg, right_rail, right_line_no, right_cell_el) = match &row.right {
        Some(cell) => {
            let (bg, gbg) = line_bg_and_gutter(cell.kind);
            let rail = match cell.kind {
                DiffLineKind::Added => Some(DIFF_ADD_ACCENT),
                DiffLineKind::Deleted => Some(DIFF_DEL_ACCENT),
                DiffLineKind::Modified => Some(DIFF_MOD_ACCENT),
                DiffLineKind::Context | DiffLineKind::Header => None,
            };
            let (el, layout, has_hover) = build_interactive_code_text(
                &cell.code,
                DiffPaneSide::Right,
                ix,
                selection,
                hovered_symbol,
            );
            (
                bg,
                gbg,
                rail,
                cell.line_no.map(|n| n.to_string()).unwrap_or_default(),
                Some((el, layout, has_hover, &cell.code)),
            )
        }
        None => (DIFF_EMPTY_SLOT_BG, DIFF_SPINE_BG, None, String::new(), None),
    };

    let center_accent = row.hunk_kind.map(hunk_accent_color);
    let show_revert = can_revert_hunk && row.is_hunk_start && row.hunk_id.is_some();
    let revert_hunk_id = row.hunk_id;

    let build_code_pane = |side: DiffPaneSide,
                           bg: u32,
                           rail: Option<u32>,
                           cell_el: Option<(AnyElement, TextLayout, bool, &RenderedCodeLine)>| {
        let side_key = match side {
            DiffPaneSide::Left => "left",
            DiffPaneSide::Right => "right",
            DiffPaneSide::Unified => "uni",
        };
        let base = div().id(SharedString::from(format!("diff-sbs-{side_key}-{ix}")));
        let styled_pane = if soft_wrap {
            base.flex_1()
                .min_w_0()
                .bg(c(bg))
                .px_3()
                .when_some(rail, |d, rail_col| {
                    d.border_l(px(3.0)).border_color(c(rail_col)).pl(px(9.0))
                })
                .line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                .text_color(c(TEXT_PRIMARY))
                .overflow_x_hidden()
        } else {
            // Keep the 3px semantic diff rail pinned at the pane edge while scrolling the code
            // horizontally inside its clipped viewport so text never bleeds into the center spine.
            base.flex_1()
                .min_w_0()
                .h_full()
                .bg(c(bg))
                .when_some(rail, |d, rail_col| {
                    d.border_l(px(3.0)).border_color(c(rail_col))
                })
                .flex()
                .items_center()
                .overflow_x_hidden()
        };

        if let Some((el, layout, has_hover, code)) = cell_el {
            let populated = if soft_wrap {
                styled_pane.child(div().w_full().min_w_0().child(el))
            } else {
                styled_pane.child(
                    div()
                        .flex_shrink_0()
                        .pl(px(if rail.is_some() { 9.0 } else { 12.0 }))
                        .pr_3()
                        .ml(px(-h_scroll_px))
                        .text_color(c(TEXT_PRIMARY))
                        .whitespace_nowrap()
                        .child(el),
                )
            };
            attach_diff_cell_interactions(
                populated,
                side,
                ix,
                code,
                layout,
                has_hover,
                left_end_byte,
                rendered,
                &weak_view,
            )
        } else {
            // Empty opposite-side filler slot: keep drag-selection fluid when dragging across
            // deleted/added blocks without stalling or mixing panes.
            let weak_fill = weak_view.clone();
            styled_pane.on_mouse_move(move |ev: &MouseMoveEvent, _window, cx| {
                let _ = weak_fill.update(cx, |this, cx| {
                    let dragging_side = this
                        .git
                        .active_diff
                        .as_ref()
                        .and_then(|d| d.selection)
                        .filter(|s| s.dragging)
                        .map(|s| s.side);
                    if let Some(d_side) = dragging_side {
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.diff_end_selection(cx);
                            return;
                        }
                        if d_side == DiffPaneSide::Left && side == DiffPaneSide::Right {
                            this.diff_update_drag_selection(
                                DiffPaneSide::Left,
                                ix,
                                left_end_byte,
                                cx,
                            );
                        } else {
                            this.diff_update_drag_selection(d_side, ix, 0, cx);
                        }
                    } else if this
                        .git
                        .active_diff
                        .as_ref()
                        .is_some_and(|d| d.hovered_ctrl_symbol.is_some())
                    {
                        this.diff_set_ctrl_hover(None, cx);
                    }
                });
            })
        }
    };

    let weak_spine = weak_view.clone();
    let revert_top_pad = ((typo.row_height - 18.0) * 0.5).max(1.0);
    div()
        .id(SharedString::from(format!("diff-sbs-row-{ix}")))
        .w_full()
        .when(soft_wrap, |d| d.min_h(px(typo.row_height)).items_stretch())
        .when(!soft_wrap, |d| d.h(px(typo.row_height)).items_center())
        .font_family(typo.mono_family.clone())
        .text_size(typo.mono_size)
        .line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
        .flex()
        // Left code pane (with 3px left semantic diff rail)
        .child(build_code_pane(
            DiffPaneSide::Left,
            left_bg,
            left_rail,
            left_cell_el,
        ))
        // Center spine: [Left Line# (44px)] [Action/Connector (16px)] [Right Line# (44px)]
        .child(
            div()
                .w(px(DIFF_SBS_SPINE_WIDTH))
                .when(!soft_wrap, |d| d.h_full())
                .flex_shrink_0()
                .border_x_1()
                .border_color(c(BORDER_SUBTLE))
                .flex()
                .items_stretch()
                .on_mouse_move(move |ev: &MouseMoveEvent, _window, cx| {
                    let _ = weak_spine.update(cx, |this, cx| {
                        let dragging_side = this
                            .git
                            .active_diff
                            .as_ref()
                            .and_then(|d| d.selection)
                            .filter(|s| s.dragging)
                            .map(|s| s.side);
                        if let Some(d_side) = dragging_side {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                this.diff_end_selection(cx);
                                return;
                            }
                            let col = if d_side == DiffPaneSide::Left {
                                left_end_byte
                            } else {
                                0
                            };
                            this.diff_update_drag_selection(d_side, ix, col, cx);
                        } else if this
                            .git
                            .active_diff
                            .as_ref()
                            .is_some_and(|d| d.hovered_ctrl_symbol.is_some())
                        {
                            this.diff_set_ctrl_hover(None, cx);
                        }
                    });
                })
                .child(
                    div()
                        .w(px(44.0))
                        .bg(c(left_gutter_bg))
                        .px_1p5()
                        .when(soft_wrap, |d| {
                            d.line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                                .items_start()
                        })
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .flex()
                        .justify_end()
                        .text_color(c(if is_active_hunk && row.left.is_some() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        }))
                        .child(left_line_no),
                )
                .child(
                    div()
                        .w(px(16.0))
                        .bg(c(DIFF_SPINE_BG))
                        .relative()
                        .flex()
                        .when(soft_wrap, |d| d.pt(px(revert_top_pad)).items_start())
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .justify_center()
                        .when_some(center_accent, |strip, accent| {
                            strip.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .w(px(if is_active_hunk { 2.5 } else { 1.5 }))
                                    .bg(c(accent)),
                            )
                        })
                        .when(show_revert, |strip| {
                            let hid = revert_hunk_id.unwrap_or(0);
                            let weak = weak_view.clone();
                            strip.child(
                                div()
                                    .id(SharedString::from(format!("diff-sbs-revert-hunk-{hid}")))
                                    .w(px(14.0))
                                    .h(px(18.0))
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c(BG_HOVER)))
                                    .tooltip(tip("撤销此差异块（还原为左侧版本）"))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(crate::theme::text_micro())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(center_accent.unwrap_or(ACCENT_BLUE)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(move |_, window, cx| {
                                        let _ = weak.update(cx, |this, cx| {
                                            this.diff_revert_hunk(hid, window, cx);
                                        });
                                    })
                                    .child("»"),
                            )
                        }),
                )
                .child(
                    div()
                        .w(px(44.0))
                        .bg(c(right_gutter_bg))
                        .px_1p5()
                        .when(soft_wrap, |d| {
                            d.line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                                .items_start()
                        })
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .flex()
                        .justify_end()
                        .text_color(c(if is_active_hunk && row.right.is_some() {
                            TEXT_PRIMARY
                        } else {
                            TEXT_MUTED
                        }))
                        .child(right_line_no),
                ),
        )
        // Right code pane (with 3px left semantic diff rail)
        .child(build_code_pane(
            DiffPaneSide::Right,
            right_bg,
            right_rail,
            right_cell_el,
        ))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_idea_uni_row(
    ix: usize,
    row: &RenderedUniRow,
    rendered: &Arc<RenderedDiffData>,
    typo: &DiffTypography,
    selection: Option<DiffTextSelection>,
    hovered_symbol: Option<&DiffHoveredSymbol>,
    can_revert_hunk: bool,
    is_active_hunk: bool,
    soft_wrap: bool,
    h_scroll_px: f32,
    weak_view: WeakEntity<CodeWorkbenchView>,
) -> AnyElement {
    let (bg, gutter_bg) = line_bg_and_gutter(row.kind);
    let (sign, sign_color, rail_color) = match row.kind {
        DiffLineKind::Added => ("+", DIFF_ADD_ACCENT, Some(DIFF_ADD_ACCENT)),
        DiffLineKind::Deleted => ("-", DIFF_DEL_ACCENT, Some(DIFF_DEL_ACCENT)),
        DiffLineKind::Modified => ("~", DIFF_MOD_ACCENT, Some(DIFF_MOD_ACCENT)),
        DiffLineKind::Context | DiffLineKind::Header => (" ", TEXT_MUTED, None),
    };
    let show_revert = can_revert_hunk && row.is_hunk_start && row.hunk_id.is_some();
    let revert_top_pad = ((typo.row_height - 18.0) * 0.5).max(1.0);
    let (code_el, layout, has_hover) = build_interactive_code_text(
        &row.code,
        DiffPaneSide::Unified,
        ix,
        selection,
        hovered_symbol,
    );
    let code_base = div().id(SharedString::from(format!("diff-uni-code-{ix}")));
    let code_pane = if soft_wrap {
        code_base
            .flex_1()
            .min_w_0()
            .px_3()
            .line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
            .text_color(c(TEXT_PRIMARY))
            .overflow_x_hidden()
            .child(div().w_full().min_w_0().child(code_el))
    } else {
        code_base
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_x_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .px_3()
                    .ml(px(-h_scroll_px))
                    .text_color(c(TEXT_PRIMARY))
                    .whitespace_nowrap()
                    .child(code_el),
            )
    };
    let interactive_code_pane = attach_diff_cell_interactions(
        code_pane,
        DiffPaneSide::Unified,
        ix,
        &row.code,
        layout,
        has_hover,
        0,
        rendered,
        &weak_view,
    );

    let weak_gutter = weak_view.clone();
    div()
        .id(SharedString::from(format!("diff-uni-row-{ix}")))
        .w_full()
        .when(soft_wrap, |d| d.min_h(px(typo.row_height)).items_stretch())
        .when(!soft_wrap, |d| d.h(px(typo.row_height)).items_center())
        .bg(c(bg))
        .when_some(rail_color, |d, rc| {
            d.border_l(px(3.0)).border_color(c(rc))
        })
        .when(rail_color.is_none(), |d| d.pl(px(3.0)))
        .font_family(typo.mono_family.clone())
        .text_size(typo.mono_size)
        .line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
        .flex()
        .child(
            div()
                .flex()
                .flex_shrink_0()
                .when(!soft_wrap, |d| d.h_full())
                .on_mouse_move(move |ev: &MouseMoveEvent, _window, cx| {
                    let _ = weak_gutter.update(cx, |this, cx| {
                        let dragging = this
                            .git
                            .active_diff
                            .as_ref()
                            .and_then(|d| d.selection)
                            .is_some_and(|s| s.dragging && s.side == DiffPaneSide::Unified);
                        if dragging {
                            if ev.pressed_button != Some(MouseButton::Left) {
                                this.diff_end_selection(cx);
                                return;
                            }
                            this.diff_update_drag_selection(DiffPaneSide::Unified, ix, 0, cx);
                        } else if this
                            .git
                            .active_diff
                            .as_ref()
                            .is_some_and(|d| d.hovered_ctrl_symbol.is_some())
                        {
                            this.diff_set_ctrl_hover(None, cx);
                        }
                    });
                })
                .child(
                    div()
                        .w(px(44.0))
                        .flex_shrink_0()
                        .bg(c(gutter_bg))
                        .px_1p5()
                        .when(soft_wrap, |d| {
                            d.line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                                .items_start()
                        })
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .flex()
                        .justify_end()
                        .text_color(c(if is_active_hunk { TEXT_PRIMARY } else { TEXT_MUTED }))
                        .child(row.old_line.map(|n| n.to_string()).unwrap_or_default()),
                )
                .child(
                    div()
                        .w(px(44.0))
                        .flex_shrink_0()
                        .bg(c(gutter_bg))
                        .px_1p5()
                        .border_r_1()
                        .border_color(c(BORDER_SUBTLE))
                        .when(soft_wrap, |d| {
                            d.line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                                .items_start()
                        })
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .flex()
                        .justify_end()
                        .text_color(c(if is_active_hunk { TEXT_PRIMARY } else { TEXT_MUTED }))
                        .child(row.new_line.map(|n| n.to_string()).unwrap_or_default()),
                )
                .child(
                    div()
                        .w(px(24.0))
                        .flex_shrink_0()
                        .bg(c(gutter_bg))
                        .when(soft_wrap, |d| {
                            d.when(show_revert, |s| s.pt(px(revert_top_pad)))
                                .line_height(relative(DIFF_EDITOR_LINE_HEIGHT))
                                .items_start()
                        })
                        .when(!soft_wrap, |d| d.h_full().items_center())
                        .flex()
                        .justify_center()
                        .child(if show_revert {
                            let hid = row.hunk_id.unwrap_or(0);
                            let weak = weak_view.clone();
                            div()
                                .id(SharedString::from(format!("diff-uni-revert-hunk-{hid}")))
                                .w(px(18.0))
                                .h(px(18.0))
                                .rounded_sm()
                                .cursor_pointer()
                                .hover(|s| s.bg(c(BG_HOVER)))
                                .tooltip(tip("撤销此差异块（还原为旧版本）"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(crate::theme::text_micro())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c(row
                                    .hunk_kind
                                    .map(hunk_accent_color)
                                    .unwrap_or(ACCENT_BLUE)))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(move |_, window, cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        this.diff_revert_hunk(hid, window, cx);
                                    });
                                })
                                .child("»")
                                .into_any_element()
                        } else {
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(sign_color))
                                .child(sign)
                                .into_any_element()
                        }),
                ),
        )
        .child(interactive_code_pane)
        .into_any_element()
}

fn render_folded_row(
    prefix: &'static str,
    fold_id: usize,
    hidden_count: usize,
    first_line: Option<u32>,
    last_line: Option<u32>,
    row_height: f32,
    weak_view: WeakEntity<CodeWorkbenchView>,
) -> AnyElement {
    let range_hint = match (first_line, last_line) {
        (Some(a), Some(b)) => format!("第 {a}–{b} 行 · "),
        _ => String::new(),
    };
    div()
        .id(SharedString::from(format!("diff-{prefix}-fold-{fold_id}")))
        .w_full()
        .h(px(row_height))
        .bg(c(DIFF_FOLD_ROW_BG))
        .border_y_1()
        .border_color(c(BORDER_SUBTLE))
        .cursor_pointer()
        .hover(|s| s.bg(c(BG_HOVER)))
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .text_size(crate::theme::text_caption())
        .text_color(c(TEXT_MUTED))
        .on_click(move |_, _, cx| {
            let _ = weak_view.update(cx, |this, cx| {
                this.expand_diff_fold(fold_id, cx);
            });
        })
        .child(icon(IconName::ChevronsUpDown, 11.0).text_color(c(TEXT_MUTED)))
        .child(format!(
            "··· {range_hint}折叠了 {hidden_count} 行未改动代码（点击展开）···"
        ))
        .into_any_element()
}

/// Helper to read a `DiffHunk` from the active diff for single-hunk revert.
pub(crate) fn find_active_hunk(active: &ActiveDiffView, hunk_id: usize) -> Option<DiffHunk> {
    active.diff.hunks.get(hunk_id).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_columns_counts_cjk_wide_chars_as_two_columns() {
        assert_eq!(display_columns(""), 0);
        assert_eq!(display_columns("hello"), 5);
        assert_eq!(display_columns("中文abc"), 7);
        assert_eq!(display_columns("| 现象 / 报错信息 |"), 19);
    }

    #[test]
    fn diff_row_height_px_matches_editor_line_height_across_font_sizes() {
        assert_eq!(diff_row_height_px(12.0), 18.0);
        assert_eq!(diff_row_height_px(13.0), 20.0);
        assert_eq!(diff_row_height_px(14.0), 21.0);
        assert_eq!(diff_row_height_px(16.0), 24.0);
        // Never collapses below readable minimum even for tiny inputs.
        assert_eq!(diff_row_height_px(8.0), 18.0);
    }

    #[test]
    fn compute_max_h_scroll_px_scales_for_long_lines_in_sbs_and_unified() {
        // Short lines fit cleanly in both modes with zero horizontal overflow.
        assert_eq!(
            compute_max_h_scroll_px(1200.0, DiffViewMode::SideBySide, 40, 14.0),
            0.0
        );
        assert_eq!(
            compute_max_h_scroll_px(1200.0, DiffViewMode::Unified, 100, 14.0),
            0.0
        );
        // Long 220-col line overflows both modes, and SideBySide requires more horizontal travel
        // than Unified at the same viewport width because each pane is half-width.
        let sbs_max = compute_max_h_scroll_px(1200.0, DiffViewMode::SideBySide, 220, 14.0);
        let uni_max = compute_max_h_scroll_px(1200.0, DiffViewMode::Unified, 220, 14.0);
        assert!(sbs_max > uni_max && uni_max > 0.0);
        // Larger editor mono font requires strictly wider horizontal scroll travel.
        let sbs_large = compute_max_h_scroll_px(1200.0, DiffViewMode::SideBySide, 220, 16.0);
        assert!(sbs_large > sbs_max);
    }
}
