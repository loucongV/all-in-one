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

use gpui::{AppContext as _, Context, Entity};
use gpui_component::text::TextViewState;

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
    use super::normalize_cjk_markdown_emphasis;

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
