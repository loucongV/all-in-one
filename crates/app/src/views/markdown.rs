//! Markdown preprocessing helpers and retained `TextViewState` cache for GPUI `TextView`.
//!
//! CommonMark 6.2 rejects emphasis/strong delimiters whose inner boundary touches Unicode
//! punctuation while the outer boundary touches a non-whitespace non-punctuation character
//! (very common in Chinese prose, e.g. `仅对**快速检测（`fn()`）**的图片`).
//! `gpui-base` natively supports inline `<strong>...</strong>` tags with identical styling and
//! zero extra invisible characters, while still parsing inner Markdown (such as inline code).

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash as _, Hasher as _};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Styled, Window,
    div,
};
use gpui_component::text::{TextView, TextViewState};

struct CachedMarkdownTextView {
    raw_len: usize,
    raw_hash: u64,
    state: Entity<TextViewState>,
}

/// Retains parsed GPUI [`TextViewState`] entities across render frames keyed by a stable view ID
/// plus `(raw_len, raw_hash)`, eliminating per-frame CJK emphasis normalization and Markdown
/// re-parsing when static previews repaint alongside a streaming AI pane.
#[derive(Default)]
pub struct MarkdownTextViewCache {
    entries: RefCell<HashMap<String, CachedMarkdownTextView>>,
}

impl MarkdownTextViewCache {
    pub fn get_or_update<V: 'static>(
        &self,
        key: &str,
        raw_markdown: &str,
        cx: &mut Context<V>,
    ) -> Entity<TextViewState> {
        let raw_len = raw_markdown.len();
        let raw_hash = hash_str(raw_markdown);
        {
            let mut map = self.entries.borrow_mut();
            if let Some(entry) = map.get_mut(key) {
                if entry.raw_len != raw_len || entry.raw_hash != raw_hash {
                    let normalized = normalize_cjk_markdown_emphasis(raw_markdown);
                    entry.state.update(cx, |state, cx| {
                        state.set_text(&normalized, cx);
                    });
                    entry.raw_len = raw_len;
                    entry.raw_hash = raw_hash;
                }
                return entry.state.clone();
            }
            if map.len() >= 32 {
                map.clear();
            }
        }

        let normalized = normalize_cjk_markdown_emphasis(raw_markdown);
        let state = cx.new(move |cx| TextViewState::markdown(&normalized, cx));
        self.entries.borrow_mut().insert(
            key.to_owned(),
            CachedMarkdownTextView {
                raw_len,
                raw_hash,
                state: state.clone(),
            },
        );
        state
    }
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

/// A contiguous slice of a Markdown document split around closed fenced `mermaid` and `svg` blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownSegment<'a> {
    Prose(&'a str),
    Mermaid(&'a str),
    Svg(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FencedDiagramKind {
    Mermaid,
    Svg,
}

/// Fast-path precheck indicating whether a Markdown string may contain a fenced `mermaid` or `svg` block.
pub fn contains_mermaid_or_svg_fence(input: &str) -> bool {
    contains_ascii_case_insensitive(input, "mermaid")
        || contains_ascii_case_insensitive(input, "svg")
}

/// Splits Markdown into alternating prose slices and closed ```` ```mermaid ```` / ```` ```svg ````
/// (or `~~~mermaid` / `~~~svg`) diagram blocks. Unclosed fences (e.g. while an AI reply is still
/// streaming) remain in `Prose` so they render cleanly as streaming code until the closing fence arrives.
pub fn split_markdown_mermaid_segments(input: &str) -> Vec<MarkdownSegment<'_>> {
    if !contains_mermaid_or_svg_fence(input) {
        return vec![MarkdownSegment::Prose(input)];
    }

    let mut segments: Vec<MarkdownSegment<'_>> = Vec::new();
    let mut prose_start: usize = 0;
    let mut offset: usize = 0;
    let mut active_fence: Option<(u8, usize, Option<FencedDiagramKind>, usize, usize)> = None;
    // (fence_ch, fence_len, diagram_kind, fence_open_start, body_start)

    for chunk in input.split_inclusive('\n') {
        let line = chunk.strip_suffix('\n').unwrap_or(chunk);
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line_start = offset;
        offset += chunk.len();

        if let Some((fence_ch, fence_len, diagram_kind, fence_open_start, body_start)) =
            active_fence
        {
            if is_closing_fence(line, fence_ch, fence_len) {
                if let Some(kind) = diagram_kind {
                    let preceding = &input[prose_start..fence_open_start];
                    if !preceding.trim().is_empty() {
                        segments.push(MarkdownSegment::Prose(preceding));
                    }
                    let body = &input[body_start..line_start];
                    segments.push(match kind {
                        FencedDiagramKind::Mermaid => MarkdownSegment::Mermaid(body),
                        FencedDiagramKind::Svg => MarkdownSegment::Svg(body),
                    });
                    prose_start = offset;
                }
                active_fence = None;
            }
            continue;
        }

        if let Some((fence_ch, fence_len)) = parse_opening_fence(line) {
            let trimmed = trim_up_to_three_spaces(line);
            let info = trimmed[fence_len..].trim();
            let lang = info.split_whitespace().next().unwrap_or("");
            let diagram_kind = if lang.eq_ignore_ascii_case("mermaid") {
                Some(FencedDiagramKind::Mermaid)
            } else if lang.eq_ignore_ascii_case("svg")
                || lang.eq_ignore_ascii_case("image/svg+xml")
            {
                Some(FencedDiagramKind::Svg)
            } else {
                None
            };
            active_fence = Some((fence_ch, fence_len, diagram_kind, line_start, offset));
        }
    }

    if prose_start < input.len() {
        let tail = &input[prose_start..];
        if segments.is_empty() || !tail.trim().is_empty() {
            segments.push(MarkdownSegment::Prose(tail));
        }
    }

    if segments.is_empty() {
        segments.push(MarkdownSegment::Prose(input));
    }
    segments
}

fn contains_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Renders Markdown using `MarkdownTextViewCache`, upgrading fenced `mermaid` blocks into
/// interactive native diagram cards while preserving `TextView` caching for surrounding prose.
pub fn render_markdown_with_mermaid<V: 'static>(
    cache: &MarkdownTextViewCache,
    key: &str,
    raw_markdown: &str,
    cx: &mut Context<V>,
) -> AnyElement {
    let segments = split_markdown_mermaid_segments(raw_markdown);
    if segments.len() == 1
        && let MarkdownSegment::Prose(prose) = segments[0]
    {
        let tv_state = cache.get_or_update(key, prose, cx);
        return crate::theme::apply_prose_text_view(TextView::new(&tv_state))
            .selectable(true)
            .into_any_element();
    }

    let mut container = div().w_full().min_w_0().flex().flex_col().gap_3();
    for (seg_idx, seg) in segments.into_iter().enumerate() {
        match seg {
            MarkdownSegment::Prose(prose) => {
                let tv_state = cache.get_or_update(&format!("{key}-p{seg_idx}"), prose, cx);
                container = container.child(
                    crate::theme::apply_prose_text_view(TextView::new(&tv_state)).selectable(true),
                );
            }
            MarkdownSegment::Mermaid(code) => {
                container = container.child(crate::views::mermaid::render_mermaid_card(
                    format!("{key}-m{seg_idx}"),
                    code,
                    cx,
                ));
            }
            MarkdownSegment::Svg(code) => {
                container = container.child(crate::views::mermaid::render_svg_card(
                    format!("{key}-s{seg_idx}"),
                    code,
                    cx,
                ));
            }
        }
    }
    container.into_any_element()
}

/// Same as [`render_markdown_with_mermaid`], attaching a shared link-click handler to every
/// prose `TextView` segment.
pub fn render_markdown_with_mermaid_links<V, F>(
    cache: &MarkdownTextViewCache,
    key: &str,
    raw_markdown: &str,
    on_link_click: F,
    cx: &mut Context<V>,
) -> AnyElement
where
    V: 'static,
    F: Fn(String, &mut Window, &mut App) + Clone + Send + Sync + 'static,
{
    let segments = split_markdown_mermaid_segments(raw_markdown);
    if segments.len() == 1
        && let MarkdownSegment::Prose(prose) = segments[0]
    {
        let tv_state = cache.get_or_update(key, prose, cx);
        return crate::theme::apply_prose_text_view(TextView::new(&tv_state))
            .selectable(true)
            .on_link_click(move |href, _ev, window, cx| {
                on_link_click(href.to_string(), window, cx);
            })
            .into_any_element();
    }

    let mut container = div().w_full().min_w_0().flex().flex_col().gap_3();
    for (seg_idx, seg) in segments.into_iter().enumerate() {
        match seg {
            MarkdownSegment::Prose(prose) => {
                let tv_state = cache.get_or_update(&format!("{key}-p{seg_idx}"), prose, cx);
                let handler = on_link_click.clone();
                container = container.child(
                    crate::theme::apply_prose_text_view(TextView::new(&tv_state))
                        .selectable(true)
                        .on_link_click(move |href, _ev, window, cx| {
                            handler(href.to_string(), window, cx);
                        }),
                );
            }
            MarkdownSegment::Mermaid(code) => {
                container = container.child(crate::views::mermaid::render_mermaid_card(
                    format!("{key}-m{seg_idx}"),
                    code,
                    cx,
                ));
            }
            MarkdownSegment::Svg(code) => {
                container = container.child(crate::views::mermaid::render_svg_card(
                    format!("{key}-s{seg_idx}"),
                    code,
                    cx,
                ));
            }
        }
    }
    container.into_any_element()
}

/// Rewrites `**...**` pairs that would fail CommonMark's flanking delimiter rules into
/// inline `<strong>...</strong>` tags, leaving valid Markdown, inline code spans, and
/// fenced code blocks untouched.
pub fn normalize_cjk_markdown_emphasis(input: &str) -> String {
    if !input.contains("**") {
        return input.to_owned();
    }

    let mut out = String::with_capacity(input.len() + 32);
    let mut fence: Option<(u8, usize)> = None;

    for segment in input.split_inclusive('\n') {
        let (line, newline) = match segment.strip_suffix('\n') {
            Some(stripped) => (stripped, "\n"),
            None => (segment, ""),
        };

        if let Some((fence_ch, fence_len)) = fence {
            out.push_str(line);
            out.push_str(newline);
            if is_closing_fence(line, fence_ch, fence_len) {
                fence = None;
            }
            continue;
        }

        if let Some(opened) = parse_opening_fence(line) {
            fence = Some(opened);
            out.push_str(line);
            out.push_str(newline);
            continue;
        }

        if line.contains("**") {
            out.push_str(&normalize_line_strong(line));
        } else {
            out.push_str(line);
        }
        out.push_str(newline);
    }

    out
}

fn parse_opening_fence(line: &str) -> Option<(u8, usize)> {
    let trimmed = trim_up_to_three_spaces(line);
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    // Backtick code fences cannot contain backticks in their info string (CommonMark 4.5).
    if first == b'`' && trimmed[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_ch: u8, min_len: usize) -> bool {
    let trimmed = trim_up_to_three_spaces(line);
    let count = trimmed.bytes().take_while(|&b| b == fence_ch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn trim_up_to_three_spaces(line: &str) -> &str {
    let spaces = line.bytes().take(3).take_while(|&b| b == b' ').count();
    &line[spaces..]
}

#[derive(Debug, Clone, Copy)]
struct StrongDelim {
    start: usize,
    end: usize,
    open_ok: bool,
    close_ok: bool,
    open_fails_cm: bool,
    close_fails_cm: bool,
}

fn normalize_line_strong(line: &str) -> String {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut delims: Vec<StrongDelim> = Vec::new();
    let mut i = 0;

    while i < len {
        match bytes[i] {
            b'\\' => {
                // Skip escaped ASCII punctuation (`\*`, `` \` ``, `\\`, etc.).
                i += 1;
                if i < len && bytes[i].is_ascii_punctuation() {
                    i += 1;
                }
            }
            b'`' => {
                // Skip CommonMark inline code span with matching backtick run length.
                let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                let search_start = i + tick_len;
                if let Some(close_end) = find_matching_backticks(bytes, search_start, tick_len) {
                    i = close_end;
                } else {
                    i = search_start;
                }
            }
            b'*' => {
                let run_len = bytes[i..].iter().take_while(|&&b| b == b'*').count();
                if run_len == 2 {
                    let prev = line[..i].chars().next_back();
                    let next = line[i + 2..].chars().next();
                    let open_ok = next.is_some_and(|c| !c.is_whitespace());
                    let close_ok = prev.is_some_and(|c| !c.is_whitespace());
                    let open_fails_cm = open_ok
                        && next.is_some_and(is_md_punctuation)
                        && prev.is_some_and(|c| !c.is_whitespace() && !is_md_punctuation(c));
                    let close_fails_cm = close_ok
                        && prev.is_some_and(is_md_punctuation)
                        && next.is_some_and(|c| !c.is_whitespace() && !is_md_punctuation(c));
                    delims.push(StrongDelim {
                        start: i,
                        end: i + 2,
                        open_ok,
                        close_ok,
                        open_fails_cm,
                        close_fails_cm,
                    });
                }
                i += run_len;
            }
            _ => {
                // Advance one UTF-8 char.
                let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
                i += ch_len;
            }
        }
    }

    if delims.len() < 2 {
        return line.to_owned();
    }

    let mut replacements: Vec<(usize, usize, &'static str)> = Vec::new();
    let mut open_idx: Option<usize> = None;

    for (idx, delim) in delims.iter().enumerate() {
        match open_idx {
            None => {
                if delim.open_ok {
                    open_idx = Some(idx);
                }
            }
            Some(oi) => {
                let open = delims[oi];
                let inner = &line[open.end..delim.start];
                if delim.close_ok
                    && !inner.is_empty()
                    && !inner.contains("<strong>")
                    && !inner.contains("</strong>")
                {
                    if open.open_fails_cm || delim.close_fails_cm {
                        replacements.push((open.start, open.end, "<strong>"));
                        replacements.push((delim.start, delim.end, "</strong>"));
                    }
                    open_idx = None;
                } else if delim.open_ok && !delim.close_ok {
                    open_idx = Some(idx);
                }
            }
        }
    }

    if replacements.is_empty() {
        return line.to_owned();
    }

    let mut out = String::with_capacity(line.len() + replacements.len() * 8);
    let mut cursor = 0;
    for (start, end, rep) in replacements {
        out.push_str(&line[cursor..start]);
        out.push_str(rep);
        cursor = end;
    }
    out.push_str(&line[cursor..]);
    out
}

fn find_matching_backticks(bytes: &[u8], mut pos: usize, target_len: usize) -> Option<usize> {
    let len = bytes.len();
    while pos < len {
        if bytes[pos] == b'`' {
            let run_len = bytes[pos..].iter().take_while(|&&b| b == b'`').count();
            if run_len == target_len {
                return Some(pos + run_len);
            }
            pos += run_len;
        } else {
            pos += 1;
        }
    }
    None
}

/// Matches CommonMark Unicode punctuation characters relevant to flanking checks
/// (ASCII punctuation + CJK/Fullwidth/General/Latin-1 punctuation blocks).
fn is_md_punctuation(c: char) -> bool {
    if c.is_ascii_punctuation() {
        return true;
    }
    let cp = c as u32;
    matches!(
        cp,
        0x00A1..=0x00BF
            | 0x2010..=0x2027
            | 0x2030..=0x205E
            | 0x3001..=0x303F
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6B
            | 0xFF01..=0xFF0F
            | 0xFF1A..=0xFF20
            | 0xFF3B..=0xFF40
            | 0xFF5B..=0xFF65
    )
}

#[cfg(test)]
mod tests {
    use super::{
        MarkdownSegment, normalize_cjk_markdown_emphasis, split_markdown_mermaid_segments,
    };

    #[test]
    fn splits_closed_mermaid_blocks_and_preserves_unclosed_streaming_fence() {
        let src = "### 路线图\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n总结段落\n";
        let segs = split_markdown_mermaid_segments(src);
        assert_eq!(
            segs,
            vec![
                MarkdownSegment::Prose("### 路线图\n\n"),
                MarkdownSegment::Mermaid("flowchart LR\n  A --> B\n"),
                MarkdownSegment::Prose("\n总结段落\n"),
            ]
        );

        let streaming = "生成中：\n```mermaid\nflowchart LR\n  A --> B";
        assert_eq!(
            split_markdown_mermaid_segments(streaming),
            vec![MarkdownSegment::Prose(streaming)]
        );

        let other_code = "```rust\nfn mermaid() {}\n```\n";
        assert_eq!(
            split_markdown_mermaid_segments(other_code),
            vec![MarkdownSegment::Prose(other_code)]
        );

        let with_svg = "图表：\n```svg\n<svg viewBox=\"0 0 100 50\"><rect width=\"100\" height=\"50\"/></svg>\n```\n结束";
        assert_eq!(
            split_markdown_mermaid_segments(with_svg),
            vec![
                MarkdownSegment::Prose("图表：\n"),
                MarkdownSegment::Svg("<svg viewBox=\"0 0 100 50\"><rect width=\"100\" height=\"50\"/></svg>\n"),
                MarkdownSegment::Prose("结束"),
            ]
        );
    }

    #[test]
    fn rewrites_cjk_strong_with_inner_fullwidth_parens_and_inline_code() {
        let src =
            "- `formatParams` 仅对**快速检测（`reqContext.isFastDetect()`）**的图片只传 `fileBase64`；";
        let got = normalize_cjk_markdown_emphasis(src);
        assert_eq!(
            got,
            "- `formatParams` 仅对<strong>快速检测（`reqContext.isFastDetect()`）</strong>的图片只传 `fileBase64`；"
        );
    }

    #[test]
    fn rewrites_cjk_quotes_and_inline_code_bounded_bold() {
        let src = "支持**“快速检测”**和**`formatParams`**两种方式";
        let got = normalize_cjk_markdown_emphasis(src);
        assert_eq!(
            got,
            "支持<strong>“快速检测”</strong>和<strong>`formatParams`</strong>两种方式"
        );
    }

    #[test]
    fn leaves_valid_commonmark_and_code_blocks_untouched() {
        let src = concat!(
            "- **深度分析（`!reqContext.isFastDetect()`）** 恢复传 `fileUrl`\n",
            "- 普通 `仅对**快速（a）**的` 行内代码\n",
            "```md\n",
            "仅对**快速（a）**的\n",
            "```\n",
        );
        assert_eq!(normalize_cjk_markdown_emphasis(src), src);
    }
}
