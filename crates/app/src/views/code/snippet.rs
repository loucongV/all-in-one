//! Structured code snippet references quoted from `CodeWorkbenchView` into the Agent composer.

use std::ops::Range;

use aio_workbench::SessionStatus;

/// Maximum byte budget for a single quoted snippet so accidental select-all on huge files
/// cannot blow up the Agent prompt context.
pub const MAX_SNIPPET_BYTES: usize = 16 * 1024;

/// Lightweight session descriptor passed from `AioApp` into `CodeWorkbenchView`
/// so the selection floating button and breadcrumb picker let the user explicitly choose
/// which Agent session receives a quoted code snippet.
#[derive(Debug, Clone)]
pub struct CodeAgentSessionOption {
    pub id: String,
    pub title: String,
    pub project_name: String,
    pub agent_name: &'static str,
    pub status: SessionStatus,
    pub matches_workspace: bool,
    pub is_active: bool,
}

/// Props passed from `AioApp` into `CodeWorkbenchView::render_workbench` so the
/// AI Agent split pane docks cleanly to the left of the far-right Code tool rail (IDEA style).
pub struct CodeAgentSplitProps<'a> {
    pub is_open: bool,
    pub is_running: bool,
    pub split_width: f32,
    pub sessions: &'a [CodeAgentSessionOption],
    pub split_pane: Option<gpui::AnyElement>,
}

/// A code snippet selected (or cursor-line quoted) from the Code editor and attached to the
/// Agent composer as a compact reference chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeSnippetRef {
    /// Workspace-relative or normalized clean host path (never raw `\\?\UNC\...`).
    pub file_path: String,
    /// File basename shown inside the compact composer chip.
    pub file_name: String,
    /// Markdown code-fence language identifier (empty string for plain text).
    pub language: String,
    /// 1-based inclusive start line number.
    pub start_line: u32,
    /// 1-based inclusive end line number.
    pub end_line: u32,
    /// Extracted code text (truncated cleanly at [`MAX_SNIPPET_BYTES`] if oversized).
    pub content: String,
    /// True if `content` was truncated due to [`MAX_SNIPPET_BYTES`].
    pub truncated: bool,
}

impl CodeSnippetRef {
    /// Short chip label such as `OrderService.java:42-68` or `OrderService.java:42`.
    pub fn chip_label(&self) -> String {
        if self.start_line == self.end_line {
            format!("{}:{}", self.file_name, self.start_line)
        } else {
            format!("{}:{}-{}", self.file_name, self.start_line, self.end_line)
        }
    }

    /// Full location string such as `server/src/OrderService.java:42-68`.
    pub fn location_label(&self) -> String {
        if self.start_line == self.end_line {
            format!("{}:{}", self.file_path, self.start_line)
        } else {
            format!("{}:{}-{}", self.file_path, self.start_line, self.end_line)
        }
    }

    /// Deduplication key so quoting the exact same file & line range twice updates instead of duplicating.
    pub fn same_range(&self, other: &Self) -> bool {
        self.file_path == other.file_path
            && self.start_line == other.start_line
            && self.end_line == other.end_line
    }

    /// Multi-line hover preview displayed in the chip tooltip.
    pub fn tooltip_preview(&self) -> String {
        let mut out = self.location_label();
        let mut preview_lines = Vec::new();
        let mut chars_left = 480usize;
        let total_lines = self.content.lines().count();
        for (idx, line) in self.content.lines().take(8).enumerate() {
            let trimmed = line.trim_end_matches('\r');
            let take: String = trimmed.chars().take(chars_left).collect();
            let used = take.chars().count();
            chars_left = chars_left.saturating_sub(used);
            preview_lines.push(take);
            if chars_left == 0 || idx == 7 {
                break;
            }
        }
        if !preview_lines.is_empty() {
            out.push('\n');
            out.push_str(&preview_lines.join("\n"));
            if total_lines > preview_lines.len() || self.truncated {
                out.push_str("\n...");
            }
        }
        out
    }

    /// Formats the snippet into a clean Markdown fenced block for the outgoing Agent prompt.
    pub fn format_for_prompt(&self) -> String {
        let fence = safe_backtick_fence(&self.content);
        let lang = normalize_fence_language(&self.language);
        let suffix = if self.truncated {
            "\n// ... (片段过长已截断)"
        } else {
            ""
        };
        format!(
            "引用代码 `{}`:\n{}{}\n{}{}\n{}",
            self.location_label(),
            fence,
            lang,
            self.content,
            suffix,
            fence
        )
    }
}

/// Composes the final prompt sent to the Agent from attached code snippets, user text, and
/// image attachment state.
pub fn compose_prompt_with_code_refs(
    refs: &[CodeSnippetRef],
    user_text: &str,
    has_images: bool,
) -> String {
    let trimmed = user_text.trim();
    if refs.is_empty() {
        return if trimmed.is_empty() && has_images {
            "请查看附带的图片。".to_string()
        } else {
            trimmed.to_string()
        };
    }

    let blocks = refs
        .iter()
        .map(CodeSnippetRef::format_for_prompt)
        .collect::<Vec<_>>()
        .join("\n\n");

    if trimmed.is_empty() {
        if has_images {
            format!("{blocks}\n\n请结合附带图片分析以上代码片段。")
        } else {
            format!("{blocks}\n\n请解释或分析以上代码片段。")
        }
    } else {
        format!("{blocks}\n\n{trimmed}")
    }
}

/// Extracts `(start_line_1based, end_line_1based, content, truncated)` from buffer text using the
/// active byte selection range, falling back to the full line at `cursor_line_0based` when empty.
pub fn extract_snippet_from_text(
    text: &str,
    selected_range: Range<usize>,
    cursor_line_0based: u32,
) -> Option<(u32, u32, String, bool)> {
    if text.is_empty() {
        return None;
    }

    let start = floor_char_boundary(text, selected_range.start.min(text.len()));
    let mut end = ceil_char_boundary(text, selected_range.end.min(text.len()));

    if end > start {
        // When the user selects whole lines down to column 0 of the following line,
        // strip the single trailing line break so `end_line` matches the last selected line.
        if text.as_bytes()[end - 1] == b'\n' && end - 1 > start {
            end -= 1;
            if text.as_bytes()[end - 1] == b'\r' && end - 1 > start {
                end -= 1;
            }
        }
        let slice = &text[start..end];
        if !slice.trim().is_empty() {
            let start_line = count_newlines(&text[..start]) + 1;
            let end_line = count_newlines(&text[..end]) + 1;
            let (content, truncated) = truncate_snippet(slice, MAX_SNIPPET_BYTES);
            return Some((start_line, end_line, content, truncated));
        }
    }

    // Empty or whitespace-only selection: quote the full line under the cursor.
    let target_idx = cursor_line_0based as usize;
    let line = text
        .split('\n')
        .nth(target_idx)
        .map(|l| l.trim_end_matches('\r'))?;
    let line_num = cursor_line_0based.saturating_add(1);
    let (content, truncated) = truncate_snippet(line, MAX_SNIPPET_BYTES);
    Some((line_num, line_num, content, truncated))
}

/// Extracts `(start_line_1based, end_line_1based, content, truncated)` from a rendered Markdown
/// preview text selection, locating the matching line range in `source_text` when available.
pub fn extract_preview_selection_snippet(
    source_text: &str,
    selected_text: &str,
) -> Option<(u32, u32, String, bool)> {
    let trimmed = selected_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first_line = trimmed
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(trimmed);
    let last_line = trimmed
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(first_line);
    let selected_line_count = trimmed.lines().count().max(1) as u32;

    let start_line = source_text
        .lines()
        .enumerate()
        .find_map(|(idx, line)| line.contains(first_line).then_some(idx as u32 + 1))
        .unwrap_or(1);
    let end_line = if first_line == last_line {
        start_line
    } else {
        source_text
            .lines()
            .enumerate()
            .skip(start_line.saturating_sub(1) as usize)
            .find_map(|(idx, line)| line.contains(last_line).then_some(idx as u32 + 1))
            .unwrap_or_else(|| start_line.saturating_add(selected_line_count.saturating_sub(1)))
    };

    let (content, truncated) = truncate_snippet(trimmed, MAX_SNIPPET_BYTES);
    Some((start_line, end_line, content, truncated))
}

fn count_newlines(prefix: &str) -> u32 {
    prefix.bytes().filter(|&b| b == b'\n').count() as u32
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn truncate_snippet(raw: &str, max_bytes: usize) -> (String, bool) {
    if raw.len() <= max_bytes {
        return (raw.to_string(), false);
    }
    let cut = floor_char_boundary(raw, max_bytes);
    // Prefer cutting on a newline boundary so the last line isn't torn in half.
    let clean_cut = raw[..cut]
        .rfind('\n')
        .filter(|&pos| pos >= cut / 2)
        .unwrap_or(cut);
    (raw[..clean_cut].trim_end_matches('\r').to_string(), true)
}

fn normalize_fence_language(lang: &str) -> &str {
    let trimmed = lang.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("plaintext") || trimmed == "text" {
        ""
    } else {
        trimmed
    }
}

fn safe_backtick_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for b in content.bytes() {
        if b == b'`' {
            cur_run += 1;
            max_run = max_run.max(cur_run);
        } else {
            cur_run = 0;
        }
    }
    "`".repeat((max_run + 1).max(3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_multiline_selection_and_trims_trailing_newline() {
        let src = "line1\nline2\nline3\nline4\n";
        // Selecting "line2\nline3\n" (dragged to col 0 of line 4) should report lines 2-3.
        let start = "line1\n".len();
        let end = "line1\nline2\nline3\n".len();
        let (s, e, content, truncated) =
            extract_snippet_from_text(src, start..end, 3).expect("should extract");
        assert_eq!((s, e), (2, 3));
        assert_eq!(content, "line2\nline3");
        assert!(!truncated);
    }

    #[test]
    fn falls_back_to_cursor_line_when_selection_is_empty() {
        let src = "fn a() {}\nfn b() { /* 中文注释 */ }\nfn c() {}";
        let (s, e, content, truncated) =
            extract_snippet_from_text(src, 12..12, 1).expect("should quote cursor line");
        assert_eq!((s, e), (2, 2));
        assert_eq!(content, "fn b() { /* 中文注释 */ }");
        assert!(!truncated);
    }

    #[test]
    fn handles_utf8_mid_character_byte_offsets_safely() {
        let src = "let s = \"你好世界\";\n";
        // Byte index inside multi-byte UTF-8 char must not panic.
        let (s, e, content, _) =
            extract_snippet_from_text(src, 10..17, 0).expect("should clamp utf-8 safely");
        assert_eq!((s, e), (1, 1));
        assert!(!content.is_empty());
    }

    #[test]
    fn formats_prompt_with_dynamic_fence_and_multiple_snippets() {
        let snippet = CodeSnippetRef {
            file_path: "docs/guide.md".into(),
            file_name: "guide.md".into(),
            language: "markdown".into(),
            start_line: 10,
            end_line: 14,
            content: "```rust\nfn main() {}\n```".into(),
            truncated: false,
        };
        assert_eq!(snippet.chip_label(), "guide.md:10-14");
        let prompt = compose_prompt_with_code_refs(&[snippet], "解释这段示例", false);
        assert!(prompt.contains("引用代码 `docs/guide.md:10-14`:"));
        assert!(prompt.contains("````markdown"));
        assert!(prompt.ends_with("\n\n解释这段示例"));
    }

    #[test]
    fn truncates_oversized_snippet_cleanly() {
        let big = "let x = 1;\n".repeat(3000);
        let (s, e, content, truncated) =
            extract_snippet_from_text(&big, 0..big.len(), 0).expect("should truncate");
        assert_eq!(s, 1);
        assert!(e > 100);
        assert!(truncated);
        assert!(content.len() <= MAX_SNIPPET_BYTES);
    }

    #[test]
    fn extracts_preview_selection_and_locates_matching_markdown_lines() {
        let md = "# Title\n\n所有接口需登录，请求头携带 `Authorization: Bearer {token}`\n\n代码扫描采用 Semgrep CE\n第二行补充说明\n";
        let (start, end, content, truncated) = extract_preview_selection_snippet(
            md,
            "所有接口需登录，请求头携带\n代码扫描采用 Semgrep CE",
        )
        .unwrap();
        assert_eq!((start, end), (3, 5));
        assert!(content.contains("Semgrep CE"));
        assert!(!truncated);
        assert!(extract_preview_selection_snippet(md, "   \n\t ").is_none());
    }
}
