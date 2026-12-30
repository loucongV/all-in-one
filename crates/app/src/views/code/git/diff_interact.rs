//! IntelliJ IDEA-grade Diff text selection, clipboard copy, Ctrl+Hover feedback,
//! and LSP/ProjectIndex code navigation for `CodeWorkbenchView`'s Git Diff viewer.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use aio_code::ide_core::LanguageId;
use aio_code::{DiffLineKind, GitFileKind, navigable_identifier_on_line};
use gpui::{
    ClipboardItem, Context, HighlightStyle, Pixels, Point, TextLayout, UnderlineStyle, Window,
    point, px,
};

use super::diff_view::{RenderedCodeLine, RenderedDiffData};
use super::{ActiveDiffView, DiffSource, DiffViewMode};
use crate::theme::{ACCENT_BLUE, EDITOR_SELECTION, c};
use crate::views::code::lsp::CodeNavMode;
use crate::views::code::{
    CodeSnippetRef, CodeWorkbenchEvent, CodeWorkbenchView, EditorPane, format_clean_host_path,
    strip_workspace_prefix,
};

const MAX_DIFF_QUOTE_BYTES: usize = 12_000;

/// Which code column inside the Diff viewer owns a text selection, caret, or Ctrl-hover cue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffPaneSide {
    Left,
    Right,
    Unified,
}

/// Character location inside a rendered diff code row (UTF-8 byte offset within `RenderedCodeLine.text`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct DiffTextPos {
    pub row_ix: usize,
    pub byte_col: usize,
}

/// Pane-scoped text selection (or collapsed caret when `anchor == focus`) inside the Diff viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiffTextSelection {
    pub side: DiffPaneSide,
    pub anchor: DiffTextPos,
    pub focus: DiffTextPos,
    pub dragging: bool,
}

impl DiffTextSelection {
    pub fn collapsed(side: DiffPaneSide, row_ix: usize, byte_col: usize, dragging: bool) -> Self {
        let pos = DiffTextPos { row_ix, byte_col };
        Self {
            side,
            anchor: pos,
            focus: pos,
            dragging,
        }
    }

    pub fn ordered(&self) -> (DiffTextPos, DiffTextPos) {
        if self.anchor <= self.focus {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.focus
    }

    pub fn contains(&self, side: DiffPaneSide, pos: DiffTextPos) -> bool {
        if self.side != side || self.is_empty() {
            return false;
        }
        let (start, end) = self.ordered();
        pos >= start && pos <= end
    }
}

/// Navigable symbol currently highlighted under `Ctrl+Hover` / `Cmd+Hover` in Diff View.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHoveredSymbol {
    pub side: DiffPaneSide,
    pub row_ix: usize,
    pub byte_range: Range<usize>,
}

/// Resolved source snapshot + 0-based LSP coordinates for jumping from a Diff code position.
#[derive(Debug, Clone)]
pub(crate) struct DiffNavTarget {
    pub host_path: PathBuf,
    pub doc_text: Arc<String>,
    pub language: LanguageId,
    pub line_0based: u32,
    pub utf16_col: u32,
    /// True when `doc_text` and `line_0based` correspond 1:1 with the live working-tree file on
    /// disk, so live LSP (`jdtls` / `rust-analyzer` / `tsserver`) can be queried directly.
    pub matches_working_tree: bool,
}

/// Clamps `byte_idx` to the nearest valid UTF-8 character boundary at or before `byte_idx`.
pub(crate) fn clamp_char_boundary(text: &str, byte_idx: usize) -> usize {
    let mut ix = byte_idx.min(text.len());
    while ix > 0 && !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}

/// Maps a UTF-8 byte offset in tab-expanded display text back to the corresponding UTF-8 byte
/// offset in `raw` (original source line before tab expansion).
pub(crate) fn display_byte_to_raw_byte(raw: &str, tab_size: usize, display_byte: usize) -> usize {
    if raw.is_empty() || display_byte == 0 {
        return 0;
    }
    if !raw.contains('\t') {
        return clamp_char_boundary(raw, display_byte);
    }
    let tab_w = tab_size.max(2);
    let mut disp_bytes = 0usize;
    let mut disp_col = 0usize;
    for (raw_idx, ch) in raw.char_indices() {
        if disp_bytes >= display_byte {
            return raw_idx;
        }
        if ch == '\t' {
            let spaces = tab_w - (disp_col % tab_w);
            if display_byte < disp_bytes + spaces {
                // Snap clicks past the midpoint of an expanded tab to the end of the tab.
                return if display_byte - disp_bytes >= spaces.div_ceil(2) {
                    raw_idx + 1
                } else {
                    raw_idx
                };
            }
            disp_bytes += spaces;
            disp_col += spaces;
        } else {
            let ch_len = ch.len_utf8();
            if display_byte < disp_bytes + ch_len {
                return raw_idx;
            }
            disp_bytes += ch_len;
            disp_col += 1;
        }
    }
    raw.len()
}

/// Converts a UTF-8 byte offset within a single line to its UTF-16 code unit column (LSP column).
pub(crate) fn utf8_byte_to_utf16_col(line: &str, byte_col: usize) -> u32 {
    let safe = clamp_char_boundary(line, byte_col);
    line[..safe].encode_utf16().count() as u32
}

/// Converts a UTF-16 column range `[start_u16, end_u16)` within a single line into a UTF-8 byte range.
#[cfg(test)]
pub(crate) fn utf16_range_to_utf8_bytes(
    line: &str,
    start_u16: u32,
    end_u16: u32,
) -> Option<Range<usize>> {
    if end_u16 <= start_u16 {
        return None;
    }
    let mut u16_pos = 0u32;
    let mut start_byte = None;
    let mut end_byte = None;
    for (byte_idx, ch) in line.char_indices() {
        if start_byte.is_none() && u16_pos >= start_u16 {
            start_byte = Some(byte_idx);
        }
        if end_byte.is_none() && u16_pos >= end_u16 {
            end_byte = Some(byte_idx);
            break;
        }
        u16_pos = u16_pos.saturating_add(ch.len_utf16() as u32);
    }
    let s = start_byte?;
    let e = end_byte.unwrap_or(if u16_pos >= end_u16 { line.len() } else { s });
    (e > s && line.is_char_boundary(s) && line.is_char_boundary(e)).then_some(s..e)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordCharClass {
    Ident,
    Cjk,
    Whitespace,
    Punct,
}

fn classify_word_char(ch: char) -> WordCharClass {
    if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
        WordCharClass::Ident
    } else if ch.is_whitespace() {
        WordCharClass::Whitespace
    } else if ch.is_alphanumeric() {
        WordCharClass::Cjk
    } else {
        WordCharClass::Punct
    }
}

/// Computes the double-click word/identifier byte range around `byte_col` in `text`.
pub(crate) fn word_range_at_byte(text: &str, byte_col: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let idx = clamp_char_boundary(text, byte_col);
    let (pivot_start, pivot_ch) = if idx < text.len() {
        let ch = text[idx..].chars().next().unwrap_or(' ');
        (idx, ch)
    } else if let Some((prev_idx, ch)) = text.char_indices().next_back() {
        (prev_idx, ch)
    } else {
        return 0..0;
    };
    let target_class = classify_word_char(pivot_ch);

    let mut start = pivot_start;
    for (i, ch) in text[..pivot_start].char_indices().rev() {
        if classify_word_char(ch) == target_class {
            start = i;
        } else {
            break;
        }
    }
    let tail_start = pivot_start + pivot_ch.len_utf8();
    let mut end = tail_start;
    for (rel_i, ch) in text[tail_start..].char_indices() {
        if classify_word_char(ch) == target_class {
            end = tail_start + rel_i + ch.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

/// Returns the highlighted display-byte range for `row_ix` on `side`, or `None` if unselected.
pub(crate) fn selection_range_for_row(
    sel: &DiffTextSelection,
    side: DiffPaneSide,
    row_ix: usize,
    display_len: usize,
    is_blank: bool,
) -> Option<Range<usize>> {
    if sel.side != side || sel.is_empty() || display_len == 0 {
        return None;
    }
    let (start, end) = sel.ordered();
    if row_ix < start.row_ix || row_ix > end.row_ix {
        return None;
    }
    if is_blank {
        // Highlight the placeholder space only when strictly inside a multi-line selection so
        // blank lines remain visually continuous during drag-select.
        return (row_ix > start.row_ix && row_ix < end.row_ix).then_some(0..display_len);
    }
    let s = if row_ix == start.row_ix {
        start.byte_col.min(display_len)
    } else {
        0
    };
    let e = if row_ix == end.row_ix {
        end.byte_col.min(display_len)
    } else {
        display_len
    };
    (e > s).then_some(s..e)
}

/// Merges dynamic selection background and/or `Ctrl+Hover` blue underline on top of a row's
/// precomputed syntax + inline word-diff highlights, guaranteeing sorted non-overlapping UTF-8 spans.
pub(crate) fn apply_diff_overlay_highlights(
    text: &str,
    base: &[(Range<usize>, HighlightStyle)],
    selection_range: Option<Range<usize>>,
    hover_range: Option<Range<usize>>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let sel = selection_range.and_then(|r| {
        let s = clamp_char_boundary(text, r.start);
        let e = clamp_char_boundary(text, r.end);
        (e > s).then_some(s..e)
    });
    let hov = hover_range.and_then(|r| {
        let s = clamp_char_boundary(text, r.start);
        let e = clamp_char_boundary(text, r.end);
        (e > s).then_some(s..e)
    });
    if sel.is_none() && hov.is_none() {
        return base.to_vec();
    }

    let mut bounds = Vec::with_capacity(base.len() * 2 + 6);
    for (r, _) in base {
        bounds.push(r.start.min(text.len()));
        bounds.push(r.end.min(text.len()));
    }
    if let Some(ref r) = sel {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    if let Some(ref r) = hov {
        bounds.push(r.start);
        bounds.push(r.end);
    }
    bounds.sort_unstable();
    bounds.dedup();

    let sel_bg = c(EDITOR_SELECTION);
    let hover_color = c(ACCENT_BLUE);
    let hover_underline = UnderlineStyle {
        thickness: px(1.0),
        color: Some(hover_color),
        wavy: false,
    };

    let mut out = Vec::with_capacity(bounds.len());
    let mut base_idx = 0usize;
    for win in bounds.windows(2) {
        let (seg_start, seg_end) = (win[0], win[1]);
        if seg_start >= seg_end {
            continue;
        }
        while base_idx < base.len() && base[base_idx].0.end <= seg_start {
            base_idx += 1;
        }
        let base_style = base
            .get(base_idx)
            .filter(|(r, _)| r.start <= seg_start && r.end >= seg_end)
            .map(|(_, st)| *st);
        let in_sel = sel
            .as_ref()
            .is_some_and(|r| r.start <= seg_start && r.end >= seg_end);
        let in_hov = hov
            .as_ref()
            .is_some_and(|r| r.start <= seg_start && r.end >= seg_end);

        if base_style.is_none() && !in_sel && !in_hov {
            continue;
        }
        let mut style = base_style.unwrap_or_default();
        if in_sel {
            style.background_color = Some(sel_bg);
        }
        if in_hov {
            style.color = Some(hover_color);
            style.underline = Some(hover_underline);
        }
        out.push((seg_start..seg_end, style));
    }
    out
}

/// Maps a mouse position inside a rendered diff code cell to a UTF-8 byte offset within `display_text`.
///
/// - When `closest == true` (drag selection / click caret), uses nearest character boundary so
///   dragging past the midpoint of the final character selects it cleanly.
/// - When `closest == false` (`Ctrl+Hover` / `Ctrl+Click`), returns `Ok(ix)` only when the pointer
///   is directly over rendered glyphs, avoiding false navigation triggers in trailing whitespace.
pub(crate) fn diff_cell_byte_index(
    layout: &TextLayout,
    position: Point<Pixels>,
    display_text: &str,
    is_blank: bool,
    closest: bool,
) -> Result<usize, usize> {
    if is_blank || display_text.is_empty() {
        return Err(0);
    }
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let layouts = layout.line_layouts();
    let raw_res = if let Some(first) = layouts.first() {
        let visual_lines = (first.wrap_boundaries.len() + 1) as f32;
        let max_rel_y = (visual_lines * f32::from(line_height) - 0.5).max(0.5);
        let rel_y = f32::from(position.y - bounds.origin.y).clamp(0.5, max_rel_y);
        let rel = point(position.x - bounds.origin.x, px(rel_y));
        if closest {
            first.closest_index_for_position(rel, line_height)
        } else {
            first.index_for_position(rel, line_height)
        }
    } else {
        let clamped_y = if bounds.size.height > px(1.0) {
            position
                .y
                .clamp(bounds.top() + px(0.5), bounds.bottom() - px(0.5))
        } else {
            bounds.top()
        };
        layout.index_for_position(point(position.x, clamped_y))
    };
    match raw_res {
        Ok(ix) => Ok(clamp_char_boundary(display_text, ix)),
        Err(ix) => Err(clamp_char_boundary(display_text, ix)),
    }
}

/// Resolves the `Ctrl+Hover` underline range for a navigable identifier under `byte_idx`.
pub(crate) fn hover_symbol_at_byte(
    rendered: &RenderedDiffData,
    side: DiffPaneSide,
    row_ix: usize,
    display_text: &str,
    byte_idx: usize,
) -> Option<DiffHoveredSymbol> {
    if display_text.is_empty() || byte_idx >= display_text.len() {
        return None;
    }
    let safe_byte = clamp_char_boundary(display_text, byte_idx);
    let char_col = display_text[..safe_byte].chars().count() as u32;
    let (start_char, end_char) =
        navigable_identifier_on_line(display_text, char_col, &rendered.language)?;
    let byte_range = char_range_to_utf8_bytes(display_text, start_char, end_char)?;
    Some(DiffHoveredSymbol {
        side,
        row_ix,
        byte_range,
    })
}

fn char_range_to_utf8_bytes(
    text: &str,
    start_char: u32,
    end_char: u32,
) -> Option<std::ops::Range<usize>> {
    if end_char <= start_char {
        return None;
    }
    let start_idx = start_char as usize;
    let end_idx = end_char as usize;
    let mut start_byte = None;
    let mut end_byte = None;
    for (c_idx, (b_idx, ch)) in text.char_indices().enumerate() {
        if c_idx == start_idx {
            start_byte = Some(b_idx);
        }
        if c_idx + 1 == end_idx {
            end_byte = Some(b_idx + ch.len_utf8());
            break;
        }
    }
    let s = start_byte?;
    let e = end_byte.unwrap_or(text.len());
    (e > s && e <= text.len()).then_some(s..e)
}

fn diff_code_line_at(
    rendered: &RenderedDiffData,
    side: DiffPaneSide,
    row_ix: usize,
) -> Option<&RenderedCodeLine> {
    match side {
        DiffPaneSide::Left => rendered
            .sbs_rows
            .get(row_ix)
            .and_then(|r| r.left.as_ref())
            .map(|c| &c.code),
        DiffPaneSide::Right => rendered
            .sbs_rows
            .get(row_ix)
            .and_then(|r| r.right.as_ref())
            .map(|c| &c.code),
        DiffPaneSide::Unified => rendered.uni_rows.get(row_ix).map(|r| &r.code),
    }
}

fn diff_line_no_at(
    rendered: &RenderedDiffData,
    side: DiffPaneSide,
    row_ix: usize,
) -> Option<u32> {
    match side {
        DiffPaneSide::Left => rendered
            .sbs_rows
            .get(row_ix)
            .and_then(|r| r.left.as_ref())
            .and_then(|c| c.line_no),
        DiffPaneSide::Right => rendered
            .sbs_rows
            .get(row_ix)
            .and_then(|r| r.right.as_ref())
            .and_then(|c| c.line_no),
        DiffPaneSide::Unified => rendered
            .uni_rows
            .get(row_ix)
            .and_then(|r| r.new_line.or(r.old_line)),
    }
}

fn slice_raw_line_for_display_range(
    code: &RenderedCodeLine,
    tab_size: usize,
    disp_start: usize,
    disp_end: usize,
) -> &str {
    if code.is_blank() {
        return "";
    }
    let raw = code.raw_text.as_ref();
    let s = display_byte_to_raw_byte(raw, tab_size, disp_start);
    let e = display_byte_to_raw_byte(raw, tab_size, disp_end).max(s);
    &raw[s..e]
}

/// Extracts clipboard text for a pane-scoped Diff selection (or the caret's current line when the
/// selection is collapsed, matching IntelliJ IDEA's `Ctrl+C` behavior).
///
/// Returns `(text, selected_line_count, copied_whole_line_from_caret)`.
pub(crate) fn extract_diff_selected_text(
    rendered: &RenderedDiffData,
    sel: &DiffTextSelection,
) -> Option<(String, usize, bool)> {
    let tab_size = rendered.tab_size;
    if sel.is_empty() {
        let code = diff_code_line_at(rendered, sel.side, sel.focus.row_ix)?;
        return Some((code.raw_text.to_string(), 1, true));
    }

    let (start, end) = sel.ordered();
    let max_row = match sel.side {
        DiffPaneSide::Left | DiffPaneSide::Right => rendered.sbs_rows.len(),
        DiffPaneSide::Unified => rendered.uni_rows.len(),
    };
    if max_row == 0 || start.row_ix >= max_row {
        return None;
    }
    let last_row = end.row_ix.min(max_row - 1);

    let mut lines: Vec<&str> = Vec::with_capacity(last_row - start.row_ix + 1);
    for row_ix in start.row_ix..=last_row {
        let Some(code) = diff_code_line_at(rendered, sel.side, row_ix) else {
            // Skip opposite-side empty filler slots in Side-by-Side mode.
            continue;
        };
        let disp_len = code.text.len();
        let s = if row_ix == start.row_ix {
            start.byte_col.min(disp_len)
        } else {
            0
        };
        let e = if row_ix == last_row {
            end.byte_col.min(disp_len)
        } else {
            disp_len
        };
        if start.row_ix == last_row {
            let slice = slice_raw_line_for_display_range(code, tab_size, s, e);
            if slice.is_empty() {
                return None;
            }
            lines.push(slice);
        } else {
            // When dragging stops at column 0 of the trailing row, avoid appending a phantom empty
            // line unless the user selected across into text on that line.
            if row_ix == last_row && e == 0 {
                continue;
            }
            lines.push(slice_raw_line_for_display_range(code, tab_size, s, e));
        }
    }

    if lines.is_empty() {
        return None;
    }
    let count = lines.len();
    Some((lines.join("\n"), count, false))
}

/// Builds a `DiffTextSelection` spanning all content rows of `side`.
pub(crate) fn select_all_selection_for_side(
    rendered: &RenderedDiffData,
    side: DiffPaneSide,
) -> Option<DiffTextSelection> {
    let total = match side {
        DiffPaneSide::Left | DiffPaneSide::Right => rendered.sbs_rows.len(),
        DiffPaneSide::Unified => rendered.uni_rows.len(),
    };
    let first_row = (0..total).find(|&ix| diff_code_line_at(rendered, side, ix).is_some())?;
    let last_row = (0..total)
        .rev()
        .find(|&ix| diff_code_line_at(rendered, side, ix).is_some())?;
    let end_col = diff_code_line_at(rendered, side, last_row)
        .map(|c| if c.is_blank() { 0 } else { c.text.len() })
        .unwrap_or(0);
    Some(DiffTextSelection {
        side,
        anchor: DiffTextPos {
            row_ix: first_row,
            byte_col: 0,
        },
        focus: DiffTextPos {
            row_ix: last_row,
            byte_col: end_col,
        },
        dragging: false,
    })
}

/// Resolves the navigation source document, 0-based line, and UTF-16 column for a Diff code cell.
pub(crate) fn resolve_diff_nav_target(
    active: &ActiveDiffView,
    rendered: &RenderedDiffData,
    host_path: PathBuf,
    side: DiffPaneSide,
    row_ix: usize,
    display_byte_col: usize,
) -> Option<DiffNavTarget> {
    let is_working_tree = matches!(
        active.source,
        DiffSource::WorkingTree {
            kind: GitFileKind::Modified
                | GitFileKind::Added
                | GitFileKind::Renamed
                | GitFileKind::Copied
                | GitFileKind::Untracked
        }
    );

    match side {
        DiffPaneSide::Right => {
            let cell = rendered.sbs_rows.get(row_ix)?.right.as_ref()?;
            if cell.code.is_blank() {
                return None;
            }
            let raw_byte =
                display_byte_to_raw_byte(&cell.code.raw_text, rendered.tab_size, display_byte_col);
            let utf16_col = utf8_byte_to_utf16_col(&cell.code.raw_text, raw_byte);
            let matches_working_tree = is_working_tree
                && cell
                    .line_no
                    .is_some_and(|ln| ln.saturating_sub(1) == cell.doc_line);
            Some(DiffNavTarget {
                host_path,
                doc_text: Arc::clone(&rendered.right_doc),
                language: rendered.language.clone(),
                line_0based: cell.doc_line,
                utf16_col,
                matches_working_tree,
            })
        }
        DiffPaneSide::Left => {
            let row = rendered.sbs_rows.get(row_ix)?;
            let left_cell = row.left.as_ref()?;
            if left_cell.code.is_blank() {
                return None;
            }
            let raw_byte = display_byte_to_raw_byte(
                &left_cell.code.raw_text,
                rendered.tab_size,
                display_byte_col,
            );
            let utf16_col = utf8_byte_to_utf16_col(&left_cell.code.raw_text, raw_byte);
            // For unchanged context lines in a WorkingTree diff, route to the identical live
            // working-tree line so LSP (`jdtls` / `rust-analyzer` / `tsserver`) resolves external
            // dependencies and exact overloads directly.
            if is_working_tree
                && left_cell.kind == DiffLineKind::Context
                && let Some(right_cell) = row.right.as_ref()
                && right_cell
                    .line_no
                    .is_some_and(|ln| ln.saturating_sub(1) == right_cell.doc_line)
            {
                return Some(DiffNavTarget {
                    host_path,
                    doc_text: Arc::clone(&rendered.right_doc),
                    language: rendered.language.clone(),
                    line_0based: right_cell.doc_line,
                    utf16_col,
                    matches_working_tree: true,
                });
            }
            Some(DiffNavTarget {
                host_path,
                doc_text: Arc::clone(&rendered.left_doc),
                language: rendered.language.clone(),
                line_0based: left_cell.doc_line,
                utf16_col,
                matches_working_tree: false,
            })
        }
        DiffPaneSide::Unified => {
            let row = rendered.uni_rows.get(row_ix)?;
            if row.code.is_blank() {
                return None;
            }
            let raw_byte =
                display_byte_to_raw_byte(&row.code.raw_text, rendered.tab_size, display_byte_col);
            let utf16_col = utf8_byte_to_utf16_col(&row.code.raw_text, raw_byte);
            if row.kind == DiffLineKind::Deleted {
                Some(DiffNavTarget {
                    host_path,
                    doc_text: Arc::clone(&rendered.left_doc),
                    language: rendered.language.clone(),
                    line_0based: row.doc_line,
                    utf16_col,
                    matches_working_tree: false,
                })
            } else {
                let matches_working_tree = is_working_tree
                    && row
                        .new_line
                        .is_some_and(|ln| ln.saturating_sub(1) == row.doc_line);
                Some(DiffNavTarget {
                    host_path,
                    doc_text: Arc::clone(&rendered.right_doc),
                    language: rendered.language.clone(),
                    line_0based: row.doc_line,
                    utf16_col,
                    matches_working_tree,
                })
            }
        }
    }
}

/// Resolves the 1-based working-tree source line for IDEA `F4` ("Jump to Source") inside Diff View.
pub(crate) fn resolve_diff_source_jump_line(
    active: &ActiveDiffView,
    rendered: &RenderedDiffData,
) -> Option<u32> {
    if let Some(sel) = active.selection {
        let row_ix = sel.focus.row_ix;
        let line = match sel.side {
            DiffPaneSide::Right => rendered
                .sbs_rows
                .get(row_ix)
                .and_then(|r| r.right.as_ref().and_then(|c| c.line_no))
                .or_else(|| {
                    rendered
                        .sbs_rows
                        .get(row_ix)
                        .and_then(|r| r.left.as_ref().and_then(|c| c.line_no))
                }),
            DiffPaneSide::Left => rendered
                .sbs_rows
                .get(row_ix)
                .and_then(|r| {
                    r.right
                        .as_ref()
                        .and_then(|c| c.line_no)
                        .or_else(|| r.left.as_ref().and_then(|c| c.line_no))
                }),
            DiffPaneSide::Unified => rendered
                .uni_rows
                .get(row_ix)
                .and_then(|r| r.new_line.or(r.old_line)),
        };
        if line.is_some() {
            return line;
        }
    }
    active
        .active_hunk
        .and_then(|idx| rendered.hunks.get(idx))
        .map(|h| h.new_start_line)
}

impl CodeWorkbenchView {
    /// Returns true when the active Diff view currently holds a non-empty text selection.
    pub fn has_diff_selection(&self) -> bool {
        self.git
            .active_diff
            .as_ref()
            .and_then(|d| d.selection)
            .is_some_and(|s| !s.is_empty())
    }

    /// Returns true while the user is actively dragging a text selection inside Diff view.
    pub(crate) fn is_diff_selection_dragging(&self) -> bool {
        self.git
            .active_diff
            .as_ref()
            .and_then(|d| d.selection)
            .is_some_and(|s| s.dragging)
    }

    /// Resolves the host filesystem path of the active Diff file.
    pub(crate) fn active_diff_host_path(&self) -> Option<PathBuf> {
        let active = self.git.active_diff.as_ref()?;
        Some(
            self.git
                .repo_by_root(&active.repo_root)
                .map(|r| r.host_file_path(&active.rel_path))
                .unwrap_or_else(|| active.repo_root.join(&active.rel_path)),
        )
    }

    /// Starts (or extends via Shift+Click / double-click / triple-click) a text selection inside a
    /// Diff code cell.
    pub(crate) fn diff_begin_selection(
        &mut self,
        side: DiffPaneSide,
        pos: DiffTextPos,
        click_count: usize,
        extend_shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let DiffTextPos { row_ix, byte_col } = pos;
        // Release focus from Commit message / Git Log / Agent inputs so `Ctrl+C` / `Ctrl+B` / `F4`
        // immediately route to Diff View.
        window.blur(cx);
        let Some(active) = self.git.active_diff.as_mut() else {
            return;
        };
        active.hovered_ctrl_symbol = None;

        if extend_shift
            && let Some(prev) = active.selection
            && prev.side == side
        {
            active.selection = Some(DiffTextSelection {
                side,
                anchor: prev.anchor,
                focus: DiffTextPos { row_ix, byte_col },
                dragging: true,
            });
            cx.notify();
            return;
        }

        if click_count >= 2
            && let Some(rendered) = active.rendered.as_ref()
            && let Some(code) = diff_code_line_at(rendered, side, row_ix)
        {
            let range = if click_count >= 3 {
                if code.is_blank() {
                    0..0
                } else {
                    0..code.text.len()
                }
            } else if code.is_blank() {
                0..0
            } else {
                word_range_at_byte(&code.text, byte_col)
            };
            active.selection = Some(DiffTextSelection {
                side,
                anchor: DiffTextPos {
                    row_ix,
                    byte_col: range.start,
                },
                focus: DiffTextPos {
                    row_ix,
                    byte_col: range.end,
                },
                dragging: false,
            });
            cx.notify();
            return;
        }

        active.selection = Some(DiffTextSelection::collapsed(side, row_ix, byte_col, true));
        cx.notify();
    }

    /// Updates the focus endpoint of an in-progress drag selection inside the active Diff pane.
    pub(crate) fn diff_update_drag_selection(
        &mut self,
        side: DiffPaneSide,
        row_ix: usize,
        byte_col: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.git.active_diff.as_mut() else {
            return;
        };
        let Some(ref mut sel) = active.selection else {
            return;
        };
        if !sel.dragging || sel.side != side {
            return;
        }
        let next = DiffTextPos { row_ix, byte_col };
        if sel.focus != next {
            sel.focus = next;
            cx.notify();
        }
    }

    /// Finishes an active drag selection inside Diff View.
    pub(crate) fn diff_end_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(active) = self.git.active_diff.as_mut()
            && let Some(ref mut sel) = active.selection
            && sel.dragging
        {
            sel.dragging = false;
            cx.notify();
        }
    }

    /// Sets the Diff selection/caret when right-clicking a code cell: preserves an existing
    /// selection if the click landed inside it, otherwise places a collapsed caret at the click.
    pub(crate) fn diff_prepare_context_click(
        &mut self,
        side: DiffPaneSide,
        row_ix: usize,
        byte_col: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.blur(cx);
        let Some(active) = self.git.active_diff.as_mut() else {
            return;
        };
        let pos = DiffTextPos { row_ix, byte_col };
        let keep_existing = active
            .selection
            .is_some_and(|sel| sel.contains(side, pos));
        if !keep_existing {
            active.selection = Some(DiffTextSelection::collapsed(side, row_ix, byte_col, false));
        } else if let Some(ref mut sel) = active.selection {
            sel.dragging = false;
        }
        active.hovered_ctrl_symbol = None;
    }

    /// Updates or clears the `Ctrl+Hover` navigable symbol underline inside Diff View.
    pub(crate) fn diff_set_ctrl_hover(
        &mut self,
        next: Option<DiffHoveredSymbol>,
        cx: &mut Context<Self>,
    ) {
        let Some(active) = self.git.active_diff.as_mut() else {
            return;
        };
        if active.hovered_ctrl_symbol != next {
            active.hovered_ctrl_symbol = next;
            cx.notify();
        }
    }

    /// Copies the active Diff text selection (or caret line when collapsed) to the OS clipboard.
    pub(crate) fn diff_copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((text, line_count, whole_line)) = self.git.active_diff.as_ref().and_then(|active| {
            let rendered = active.rendered.as_ref()?;
            let sel = active.selection.as_ref()?;
            extract_diff_selected_text(rendered, sel)
        }) else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let msg = if whole_line {
            "已复制当前行".to_owned()
        } else if line_count > 1 {
            format!("已复制 {line_count} 行代码")
        } else {
            let chars = text.chars().count();
            format!("已复制 {chars} 个字符")
        };
        self.set_transient_notice(msg, 2, cx);
        cx.notify();
        true
    }

    /// Selects all lines in the active Diff pane (`Ctrl+A`).
    pub(crate) fn diff_select_all(&mut self, cx: &mut Context<Self>) -> bool {
        let default_side = match self.git.diff_mode {
            DiffViewMode::SideBySide => DiffPaneSide::Right,
            DiffViewMode::Unified => DiffPaneSide::Unified,
        };
        let Some(active) = self.git.active_diff.as_mut() else {
            return false;
        };
        let Some(rendered) = active.rendered.as_ref() else {
            return false;
        };
        let side = active.selection.map(|s| s.side).unwrap_or(default_side);
        let Some(sel) = select_all_selection_for_side(rendered, side) else {
            return false;
        };
        active.selection = Some(sel);
        cx.notify();
        true
    }

    /// Triggers IDEA code navigation (`Ctrl+Click` / `Ctrl+B` / `Ctrl+Alt+B` / `Ctrl+U` / `Alt+F7`)
    /// at a specific Diff cell byte position.
    pub(in crate::views::code) fn diff_navigate_at(
        &mut self,
        side: DiffPaneSide,
        row_ix: usize,
        display_byte_col: usize,
        mode: CodeNavMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host_path) = self.active_diff_host_path() else {
            return;
        };
        let target = self.git.active_diff.as_ref().and_then(|active| {
            let rendered = active.rendered.as_ref()?;
            resolve_diff_nav_target(
                active,
                rendered,
                host_path,
                side,
                row_ix,
                display_byte_col,
            )
        });
        let Some(target) = target else {
            self.set_transient_notice("当前位置没有可跳转的符号", 3, cx);
            cx.notify();
            return;
        };
        self.trigger_code_navigation_from_diff(target, mode, window, cx);
    }

    /// Triggers IDEA code navigation at the current Diff caret/selection focus position.
    pub(in crate::views::code) fn diff_trigger_code_navigation(
        &mut self,
        mode: CodeNavMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(sel) = self.git.active_diff.as_ref().and_then(|d| d.selection) else {
            self.set_transient_notice("请先在 Diff 代码中点击或按住 Ctrl 点击要跳转的符号", 3, cx);
            cx.notify();
            return true;
        };
        // When the user double-clicked or selected an identifier on a single line, anchor at the
        // start of the selection so trailing delimiters (`;`, `(`, `.`) never misdirect resolution.
        let (s, e) = sel.ordered();
        let nav_pos = if !sel.is_empty() && s.row_ix == e.row_ix {
            s
        } else {
            sel.focus
        };
        self.diff_navigate_at(sel.side, nav_pos.row_ix, nav_pos.byte_col, mode, window, cx);
        true
    }

    /// IDEA `F4`: jumps from Diff View to the live source file at the current caret/hunk line.
    pub(crate) fn diff_jump_to_source(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(active) = self.git.active_diff.as_ref() else {
            return false;
        };
        if matches!(
            active.source,
            DiffSource::WorkingTree {
                kind: GitFileKind::Deleted
            }
        ) {
            self.set_transient_notice("该文件已在当前工作区删除，无法打开源文件", 3, cx);
            cx.notify();
            return true;
        }
        let Some(host_path) = self.active_diff_host_path() else {
            return false;
        };
        let jump_line = active
            .rendered
            .as_ref()
            .and_then(|rendered| resolve_diff_source_jump_line(active, rendered));
        self.open_file(
            host_path,
            EditorPane::Primary,
            jump_line.map(|ln| (ln.saturating_sub(1), 0)),
            true,
            window,
            cx,
        );
        true
    }

    /// Quotes the currently selected Diff code snippet (or active line) into the right-side Agent.
    pub(crate) fn diff_quote_to_agent(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(host_path) = self.active_diff_host_path() else {
            return false;
        };
        let Some(active) = self.git.active_diff.as_ref() else {
            return false;
        };
        let Some(rendered) = active.rendered.as_ref() else {
            return false;
        };

        let sel = active.selection;
        let extracted = sel.and_then(|s| extract_diff_selected_text(rendered, &s));
        let (content_raw, start_line, end_line) = if let Some((text, line_count, _)) = extracted {
            let sel = sel.unwrap();
            let (s_pos, e_pos) = sel.ordered();
            let s_ln = diff_line_no_at(rendered, sel.side, s_pos.row_ix).unwrap_or(1);
            let e_ln = diff_line_no_at(rendered, sel.side, e_pos.row_ix)
                .unwrap_or_else(|| s_ln.saturating_add(line_count.saturating_sub(1) as u32));
            (text, s_ln, e_ln.max(s_ln))
        } else {
            let hunk = active
                .active_hunk
                .and_then(|idx| rendered.hunks.get(idx));
            let (side, fallback_row) = match self.git.diff_mode {
                DiffViewMode::SideBySide => {
                    let row = hunk.map(|h| h.sbs_range.start).unwrap_or(0);
                    let side = if diff_code_line_at(rendered, DiffPaneSide::Right, row).is_some() {
                        DiffPaneSide::Right
                    } else {
                        DiffPaneSide::Left
                    };
                    (side, row)
                }
                DiffViewMode::Unified => (
                    DiffPaneSide::Unified,
                    hunk.map(|h| h.uni_range.start).unwrap_or(0),
                ),
            };
            let line_text = diff_code_line_at(rendered, side, fallback_row)
                .map(|c| c.raw_text.to_string())
                .unwrap_or_default();
            let ln = diff_line_no_at(rendered, side, fallback_row).unwrap_or(1);
            (line_text, ln, ln)
        };

        if content_raw.trim().is_empty() {
            cx.emit(CodeWorkbenchEvent::ToggleAgentSplit);
            return true;
        }

        let (content, truncated) = if content_raw.len() > MAX_DIFF_QUOTE_BYTES {
            let cut = clamp_char_boundary(&content_raw, MAX_DIFF_QUOTE_BYTES);
            (content_raw[..cut].to_owned(), true)
        } else {
            (content_raw, false)
        };

        let file_path = self
            .active_workspace()
            .and_then(|ws| strip_workspace_prefix(&host_path, &ws.root()))
            .unwrap_or_else(|| format_clean_host_path(&host_path));
        let file_name = host_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| active.rel_path.clone());
        let snippet = CodeSnippetRef {
            file_path,
            file_name,
            language: rendered.language.as_str().to_owned(),
            start_line,
            end_line,
            content,
            truncated,
        };
        cx.emit(CodeWorkbenchEvent::QuoteCodePromptSession(snippet));
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::code::git::diff_view::{RenderedHunkMeta, RenderedSbsCell, RenderedSbsRow, RenderedUniRow};
    use aio_code::DiffHunkKind;
    use gpui::SharedString;

    fn make_line(raw: &str, display: &str) -> RenderedCodeLine {
        RenderedCodeLine {
            text: SharedString::from(display.to_owned()),
            raw_text: SharedString::from(raw.to_owned()),
            highlights: Vec::new(),
        }
    }

    fn make_test_rendered() -> RenderedDiffData {
        let left_doc = "package demo;\n\tprivate String oldKey;\n\npublic class Demo {\n}\n".to_owned();
        let right_doc = "package demo;\n\tprivate String newKey;\n\npublic class Demo {\n    int count;\n}\n".to_owned();
        RenderedDiffData {
            sbs_rows: vec![
                RenderedSbsRow {
                    left: Some(RenderedSbsCell {
                        line_no: Some(1),
                        doc_line: 0,
                        kind: DiffLineKind::Context,
                        code: make_line("package demo;", "package demo;"),
                    }),
                    right: Some(RenderedSbsCell {
                        line_no: Some(1),
                        doc_line: 0,
                        kind: DiffLineKind::Context,
                        code: make_line("package demo;", "package demo;"),
                    }),
                    hunk_id: None,
                    is_hunk_start: false,
                    hunk_kind: None,
                },
                RenderedSbsRow {
                    left: Some(RenderedSbsCell {
                        line_no: Some(2),
                        doc_line: 1,
                        kind: DiffLineKind::Modified,
                        code: make_line("\tprivate String oldKey;", "    private String oldKey;"),
                    }),
                    right: Some(RenderedSbsCell {
                        line_no: Some(2),
                        doc_line: 1,
                        kind: DiffLineKind::Modified,
                        code: make_line("\tprivate String newKey;", "    private String newKey;"),
                    }),
                    hunk_id: Some(0),
                    is_hunk_start: true,
                    hunk_kind: Some(DiffHunkKind::Modified),
                },
                RenderedSbsRow {
                    left: Some(RenderedSbsCell {
                        line_no: Some(3),
                        doc_line: 2,
                        kind: DiffLineKind::Context,
                        code: make_line("", " "),
                    }),
                    right: Some(RenderedSbsCell {
                        line_no: Some(3),
                        doc_line: 2,
                        kind: DiffLineKind::Context,
                        code: make_line("", " "),
                    }),
                    hunk_id: None,
                    is_hunk_start: false,
                    hunk_kind: None,
                },
                RenderedSbsRow {
                    left: Some(RenderedSbsCell {
                        line_no: Some(4),
                        doc_line: 3,
                        kind: DiffLineKind::Context,
                        code: make_line("public class Demo {", "public class Demo {"),
                    }),
                    right: Some(RenderedSbsCell {
                        line_no: Some(4),
                        doc_line: 3,
                        kind: DiffLineKind::Context,
                        code: make_line("public class Demo {", "public class Demo {"),
                    }),
                    hunk_id: None,
                    is_hunk_start: false,
                    hunk_kind: None,
                },
                RenderedSbsRow {
                    // Filler row on Left, added line on Right.
                    left: None,
                    right: Some(RenderedSbsCell {
                        line_no: Some(5),
                        doc_line: 4,
                        kind: DiffLineKind::Added,
                        code: make_line("    int count;", "    int count;"),
                    }),
                    hunk_id: Some(1),
                    is_hunk_start: true,
                    hunk_kind: Some(DiffHunkKind::Added),
                },
                RenderedSbsRow {
                    left: Some(RenderedSbsCell {
                        line_no: Some(5),
                        doc_line: 4,
                        kind: DiffLineKind::Context,
                        code: make_line("}", "}"),
                    }),
                    right: Some(RenderedSbsCell {
                        line_no: Some(6),
                        doc_line: 5,
                        kind: DiffLineKind::Context,
                        code: make_line("}", "}"),
                    }),
                    hunk_id: None,
                    is_hunk_start: false,
                    hunk_kind: None,
                },
            ],
            uni_rows: vec![
                RenderedUniRow {
                    kind: DiffLineKind::Deleted,
                    old_line: Some(2),
                    new_line: None,
                    doc_line: 1,
                    code: make_line("\tprivate String oldKey;", "    private String oldKey;"),
                    hunk_id: Some(0),
                    is_hunk_start: true,
                    hunk_kind: Some(DiffHunkKind::Modified),
                },
                RenderedUniRow {
                    kind: DiffLineKind::Added,
                    old_line: None,
                    new_line: Some(2),
                    doc_line: 1,
                    code: make_line("\tprivate String newKey;", "    private String newKey;"),
                    hunk_id: Some(0),
                    is_hunk_start: false,
                    hunk_kind: Some(DiffHunkKind::Modified),
                },
            ],
            hunks: vec![RenderedHunkMeta {
                id: 0,
                kind: DiffHunkKind::Modified,
                sbs_range: 1..2,
                uni_range: 0..2,
                new_start_line: 2,
            }],
            language: LanguageId::new("java"),
            tab_size: 4,
            left_doc: Arc::new(left_doc),
            right_doc: Arc::new(right_doc),
            max_sbs_line_cols: 30,
            max_uni_line_cols: 30,
        }
    }

    #[test]
    fn display_byte_to_raw_byte_maps_tabs_and_utf8_accurately() {
        let raw = "\tString 标题 = \"a\";";
        // Tab expands to 4 spaces (display bytes 0..4 -> raw byte 0..1)
        assert_eq!(display_byte_to_raw_byte(raw, 4, 0), 0);
        assert_eq!(display_byte_to_raw_byte(raw, 4, 4), 1); // 'S'
        assert_eq!(display_byte_to_raw_byte(raw, 4, 11), 8); // '标'
        // Mid-CJK byte snaps to valid char boundary
        let snapped = display_byte_to_raw_byte(raw, 4, 12);
        assert!(raw.is_char_boundary(snapped));
    }

    #[test]
    fn word_range_at_byte_selects_identifiers_and_cjk_cleanly() {
        let line = "@Value(\"${ifcen.secretKey:abc}\") // 密钥配置";
        let key_idx = line.find("secretKey").unwrap() + 3;
        let r = word_range_at_byte(line, key_idx);
        assert_eq!(&line[r], "secretKey");

        let cjk_idx = line.find("密钥").unwrap() + 3;
        let r_cjk = word_range_at_byte(line, cjk_idx);
        assert_eq!(&line[r_cjk], "密钥配置");
    }

    #[test]
    fn apply_overlay_highlights_preserves_syntax_and_utf8_boundaries() {
        let text = "private String 密钥 = \"ok\";";
        let key_start = text.find("密钥").unwrap();
        let key_end = key_start + "密钥".len();
        let base = vec![
            (0..7, HighlightStyle { color: Some(c(0xFF0000)), ..Default::default() }),
            (8..14, HighlightStyle { color: Some(c(0x00FF00)), ..Default::default() }),
        ];
        // Selection spans across syntax run boundary and inside CJK midpoint (must clamp safely).
        let merged = apply_diff_overlay_highlights(
            text,
            &base,
            Some(4..(key_start + 1)),
            Some(8..14),
        );
        assert!(!merged.is_empty());
        let mut prev_end = 0;
        for (range, _) in &merged {
            assert!(range.start >= prev_end);
            assert!(range.end > range.start);
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
            prev_end = range.end;
        }
        // `String` (8..14) gets both selection background and Ctrl-hover underline!
        let str_seg = merged.iter().find(|(r, _)| r == &(8..14)).unwrap();
        assert!(str_seg.1.background_color.is_some());
        assert!(str_seg.1.underline.is_some());
        assert!(key_end <= text.len());
    }

    #[test]
    fn extract_diff_selected_text_isolates_panes_skips_fillers_and_preserves_blanks() {
        let rendered = make_test_rendered();
        // Multi-line selection on Left pane from row 1 col 4 (`private`) through row 5 col 1 (`}`):
        // must skip row 4 (Left filler `None`), preserve raw `\t`, and keep row 2 blank as `""`.
        let sel = DiffTextSelection {
            side: DiffPaneSide::Left,
            anchor: DiffTextPos { row_ix: 1, byte_col: 4 },
            focus: DiffTextPos { row_ix: 5, byte_col: 1 },
            dragging: false,
        };
        let (copied, count, whole_line) = extract_diff_selected_text(&rendered, &sel).unwrap();
        assert!(!whole_line);
        assert_eq!(count, 4);
        assert_eq!(copied, "private String oldKey;\n\npublic class Demo {\n}");

        // Reverse drag (bottom-up) on Right pane must produce the exact same normalized text.
        let rev_sel = DiffTextSelection {
            side: DiffPaneSide::Right,
            anchor: DiffTextPos { row_ix: 4, byte_col: 14 },
            focus: DiffTextPos { row_ix: 3, byte_col: 7 },
            dragging: false,
        };
        let (copied_r, count_r, _) = extract_diff_selected_text(&rendered, &rev_sel).unwrap();
        assert_eq!(count_r, 2);
        assert_eq!(copied_r, "class Demo {\n    int count;");

        // Collapsed caret copies current raw line (IDEA behavior).
        let caret = DiffTextSelection::collapsed(DiffPaneSide::Right, 1, 10, false);
        let (line_copy, c_lines, is_whole) = extract_diff_selected_text(&rendered, &caret).unwrap();
        assert!(is_whole);
        assert_eq!(c_lines, 1);
        assert_eq!(line_copy, "\tprivate String newKey;");
    }

    #[test]
    fn resolve_diff_nav_target_routes_context_left_to_live_and_modified_left_to_head() {
        let rendered = make_test_rendered();
        let active = ActiveDiffView::new_loading(
            PathBuf::from("/repo"),
            "repo".to_owned(),
            "Demo.java".to_owned(),
            DiffSource::WorkingTree {
                kind: GitFileKind::Modified,
            },
        );
        // Right pane modified line: `newKey` starts at display byte 19 (`    private String newKey;`),
        // which maps to raw byte 16 (`\tprivate String newKey;`).
        let target_r = resolve_diff_nav_target(
            &active,
            &rendered,
            PathBuf::from("/repo/Demo.java"),
            DiffPaneSide::Right,
            1,
            20,
        )
        .unwrap();
        assert!(target_r.matches_working_tree);
        assert_eq!(target_r.line_0based, 1);
        assert_eq!(target_r.utf16_col, 17);

        // Left pane modified line: must use `left_doc` and NOT live LSP (`matches_working_tree = false`).
        let target_l_mod = resolve_diff_nav_target(
            &active,
            &rendered,
            PathBuf::from("/repo/Demo.java"),
            DiffPaneSide::Left,
            1,
            20,
        )
        .unwrap();
        assert!(!target_l_mod.matches_working_tree);
        assert_eq!(target_l_mod.line_0based, 1);
        assert_eq!(target_l_mod.doc_text.as_str(), rendered.left_doc.as_str());

        // Left pane unchanged context line (row 3: `public class Demo {`): maps to live working-tree!
        let target_l_ctx = resolve_diff_nav_target(
            &active,
            &rendered,
            PathBuf::from("/repo/Demo.java"),
            DiffPaneSide::Left,
            3,
            14,
        )
        .unwrap();
        assert!(target_l_ctx.matches_working_tree);
        assert_eq!(target_l_ctx.line_0based, 3);
    }

    #[test]
    fn utf16_roundtrip_handles_cjk_and_surrogate_pairs() {
        let line = "const 🔑key = \"中文\";";
        let key_start = line.find("key").unwrap();
        let key_end = key_start + 3;
        let u16_s = utf8_byte_to_utf16_col(line, key_start);
        let u16_e = utf8_byte_to_utf16_col(line, key_end);
        // `const ` = 6 UTF-16 units, `🔑` = 2 UTF-16 surrogate units -> `key` starts at 8.
        assert_eq!((u16_s, u16_e), (8, 11));
        assert_eq!(utf16_range_to_utf8_bytes(line, u16_s, u16_e), Some(key_start..key_end));
    }

    #[test]
    fn select_all_and_source_jump_line_respect_active_pane() {
        let rendered = make_test_rendered();
        let all_left = select_all_selection_for_side(&rendered, DiffPaneSide::Left).unwrap();
        let (copied_left, count_left, _) = extract_diff_selected_text(&rendered, &all_left).unwrap();
        assert_eq!(count_left, 5);
        assert!(!copied_left.contains("int count;"));
        assert!(copied_left.contains("oldKey"));

        let all_right = select_all_selection_for_side(&rendered, DiffPaneSide::Right).unwrap();
        let (copied_right, count_right, _) =
            extract_diff_selected_text(&rendered, &all_right).unwrap();
        assert_eq!(count_right, 6);
        assert!(copied_right.contains("int count;"));

        let mut active = ActiveDiffView::new_loading(
            PathBuf::from("/repo"),
            "repo".to_owned(),
            "Demo.java".to_owned(),
            DiffSource::WorkingTree {
                kind: GitFileKind::Modified,
            },
        );
        active.active_hunk = Some(0);
        // Falls back to active hunk line when no caret is set.
        assert_eq!(resolve_diff_source_jump_line(&active, &rendered), Some(2));
        // Prefers caret row line once user clicked into the Diff view.
        active.selection = Some(DiffTextSelection::collapsed(DiffPaneSide::Right, 4, 4, false));
        assert_eq!(resolve_diff_source_jump_line(&active, &rendered), Some(5));
    }
}
