//! JetBrains IDEA-style smart editing ergonomics for `CodeWorkbenchView`:
//! - Per-language `TabSize` (`4` spaces for Java/Rust/Python/C++, hard tabs for Go, `2` for TS/JSON/YAML).
//! - **Smart Backspace**: unindents blank indented lines straight back to the previous line's end in one
//!   keypress, unindents leading whitespace to the previous indent stop, and smart-joins lines cleanly.
//! - **Smart Enter**: expands `{|}` / `(|)` / `[|]` into indented 3-line blocks, increases indent after
//!   `{` / `(` / `[` / `:` (Python/YAML), continues `/**` / `*` Javadoc lines, and trims blank-line whitespace.
//! - **IDEA Line Commands**: `Ctrl+D` duplicate line/selection, `Ctrl+Y` delete line, `Ctrl+/` toggle line
//!   comment, `Shift+Enter` start new line below, `Ctrl+Alt+Enter` start new line above,
//!   `Alt+Shift+Up/Down` move line(s) up/down.
//!
//! All edits compute a pure [`TextEdit`] applied atomically via `EditorState::set_selected_range` +
//! `EditorState::replace` so `Ctrl+Z` undoes every smart operation in a single step.

use std::ops::Range;

use aio_code::ide_core::LanguageId;
use gpui_base::input::{RopeExt, TabSize};
use ropey::Rope;

/// An atomic UTF-8 byte-range replacement paired with the post-edit selection/cursor range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub replacement: String,
    pub new_selection: Range<usize>,
}

/// Returns the IDEA-idiomatic `TabSize` for `language`.
pub fn tab_size_for_language(language: &LanguageId) -> TabSize {
    match language.as_str() {
        "go" => TabSize {
            tab_size: 4,
            hard_tabs: true,
        },
        "typescript" | "tsx" | "javascript" | "jsx" | "vue" | "json" | "yaml" | "yml" | "toml"
        | "html" | "xml" | "css" | "scss" | "markdown" => TabSize {
            tab_size: 2,
            hard_tabs: false,
        },
        _ => TabSize {
            tab_size: 4,
            hard_tabs: false,
        },
    }
}

/// Returns the single-line comment prefix for `language` (without trailing space).
pub fn line_comment_token(language: &LanguageId) -> Option<&'static str> {
    match language.as_str() {
        "java" | "kotlin" | "rust" | "go" | "typescript" | "tsx" | "javascript" | "jsx"
        | "c" | "cpp" | "csharp" | "css" | "scss" | "swift" | "dart" | "php" => Some("//"),
        "python" | "yaml" | "yml" | "toml" | "shell" | "bash" | "sh" | "dockerfile" | "ruby"
        | "makefile" | "properties" => Some("#"),
        "sql" => Some("--"),
        _ => None,
    }
}

fn indent_unit(tab: TabSize) -> String {
    if tab.hard_tabs {
        "\t".to_owned()
    } else {
        " ".repeat(tab.tab_size.max(1))
    }
}

/// Returns `(line_start, line_end_excluding_newline)` in byte offsets for the line containing `offset`.
fn line_bounds(text: &str, offset: usize) -> (usize, usize) {
    let clamped = clamp_char_boundary(text, offset);
    let start = text[..clamped].rfind('\n').map_or(0, |i| i + 1);
    let end = text[clamped..]
        .find('\n')
        .map_or(text.len(), |rel| clamped + rel);
    (start, end)
}

fn clamp_char_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn leading_whitespace(line: &str) -> &str {
    let end = line
        .find(|c: char| c != ' ' && c != '\t')
        .unwrap_or(line.len());
    &line[..end]
}

fn visual_indent_columns(ws: &str, tab_size: usize) -> usize {
    let step = tab_size.max(1);
    let mut cols = 0usize;
    for ch in ws.chars() {
        if ch == '\t' {
            cols += step - (cols % step);
        } else if ch == ' ' {
            cols += 1;
        }
    }
    cols
}

fn is_colon_indent_language(lang: &LanguageId) -> bool {
    matches!(lang.as_str(), "python" | "yaml" | "yml")
}

/// Zero-full-clone Rope wrapper around [`compute_smart_backspace`]: inspects only the current
/// line (and previous line when cursor is in leading whitespace) so holding down Backspace in a
/// large file never clones the whole document on the UI thread.
pub fn compute_smart_backspace_on_rope(
    rope: &Rope,
    selection: Range<usize>,
    tab: TabSize,
) -> Option<TextEdit> {
    if !selection.is_empty() || selection.start == 0 {
        return None;
    }
    let cursor = rope.floor_char_boundary(selection.start.min(rope.len()));
    let row = rope.offset_to_position(cursor).line as usize;
    let cur_line_start = rope.floor_char_boundary(rope.line_start_offset(row).min(rope.len()));
    let cur_line_end = rope.ceil_char_boundary(rope.line_end_offset(row).min(rope.len()));

    // Fast path: if any byte before the cursor on the current line is non-whitespace, Smart
    // Backspace never triggers—return immediately with zero allocations!
    if cursor > cur_line_start {
        let all_ws = rope
            .slice(cur_line_start..cursor)
            .chars()
            .all(|c| c == ' ' || c == '\t');
        if !all_ws {
            return None;
        }
    }

    // Slice only the minimal 1-2 line window needed by `compute_smart_backspace`.
    let window_start = if row > 0 {
        rope.line_start_offset(row - 1)
    } else {
        cur_line_start
    };
    let window_end = cur_line_end;
    let window_text = rope.slice(window_start..window_end).to_string();
    let local_cursor = cursor.saturating_sub(window_start);
    let mut edit = compute_smart_backspace(&window_text, local_cursor..local_cursor, tab)?;
    edit.range = (edit.range.start + window_start)..(edit.range.end + window_start);
    edit.new_selection =
        (edit.new_selection.start + window_start)..(edit.new_selection.end + window_start);
    Some(edit)
}

/// Zero-full-clone Rope wrapper around [`compute_smart_enter`]: slices only the current line.
pub fn compute_smart_enter_on_rope(
    rope: &Rope,
    selection: Range<usize>,
    lang: &LanguageId,
    tab: TabSize,
) -> Option<TextEdit> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = rope.floor_char_boundary(selection.start.min(rope.len()));
    let row = rope.offset_to_position(cursor).line as usize;
    let line_start = rope.floor_char_boundary(rope.line_start_offset(row).min(rope.len()));
    let line_end = rope.ceil_char_boundary(rope.line_end_offset(row).min(rope.len()));
    let line_text = rope.slice(line_start..line_end).to_string();
    let local_cursor = cursor.saturating_sub(line_start);
    let mut edit = compute_smart_enter(&line_text, local_cursor..local_cursor, lang, tab)?;
    edit.range = (edit.range.start + line_start)..(edit.range.end + line_start);
    edit.new_selection =
        (edit.new_selection.start + line_start)..(edit.new_selection.end + line_start);
    Some(edit)
}

/// IDEA **Smart Backspace**:
/// 1. On a whitespace-only line (`"        |"`): deletes the line's indentation + preceding `\n`
///    in one keypress, landing directly at the end of the previous line.
/// 2. Inside leading indentation before code (`"        |return;"`):
///    - If cursor > column 0: unindents cleanly to the previous tab stop (`8 -> 4 -> 0`).
///    - If cursor == column 0 (and line > 0): smart-joins to the previous line, collapsing
///      excess leading spaces into a single space (or empty string after `(`, `[`, `{`, `.`, etc.).
/// 3. Anywhere else inside code: returns `None` so built-in Backspace handles single-char or
///    auto-close pair deletion (`(|)`).
pub fn compute_smart_backspace(
    text: &str,
    selection: Range<usize>,
    tab: TabSize,
) -> Option<TextEdit> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = clamp_char_boundary(text, selection.start);
    if cursor == 0 {
        return None;
    }

    let (line_start, line_end) = line_bounds(text, cursor);
    let before_cursor = &text[line_start..cursor];
    let after_cursor = &text[cursor..line_end];

    // Only intercept when everything before the cursor on the current line is whitespace.
    if !before_cursor.chars().all(|c| c == ' ' || c == '\t') {
        return None;
    }

    // Case 1: Blank / whitespace-only line (cursor at or inside indentation of an empty line).
    if after_cursor.chars().all(|c| c == ' ' || c == '\t') {
        if line_start == 0 {
            if before_cursor.is_empty() {
                return None;
            }
            return Some(TextEdit {
                range: 0..line_end,
                replacement: String::new(),
                new_selection: 0..0,
            });
        }
        let prev_newline = line_start - 1;
        // Strip any trailing whitespace on the end of the previous line only if it was non-empty
        // or keep exact previous line end so cursor lands right where the user left off.
        return Some(TextEdit {
            range: prev_newline..line_end,
            replacement: String::new(),
            new_selection: prev_newline..prev_newline,
        });
    }

    // Case 2a: Cursor is at column > 0 inside leading indentation before code (`"        |foo"`).
    if !before_cursor.is_empty() {
        // Hard tab right before cursor -> let built-in backspace delete 1 `\t` cleanly.
        if before_cursor.ends_with('\t') {
            return None;
        }
        let step = tab.tab_size.max(1);
        let cur_cols = visual_indent_columns(before_cursor, step);
        if cur_cols <= 1 {
            return None;
        }
        let target_cols = ((cur_cols - 1) / step) * step;
        let remove_spaces = cur_cols - target_cols;
        let del_start = cursor.saturating_sub(remove_spaces).max(line_start);
        return Some(TextEdit {
            range: del_start..cursor,
            replacement: String::new(),
            new_selection: del_start..del_start,
        });
    }

    // Case 2b: Cursor is at column 0 before code (possibly indented, e.g. `"|    return;"`)
    // on line > 0: IDEA smart-join with previous line.
    if line_start > 0 {
        let prev_newline = line_start - 1;
        let (prev_start, _) = line_bounds(text, prev_newline);
        let prev_line = &text[prev_start..prev_newline];
        let prev_trimmed = prev_line.trim_end();
        let next_ws_len = leading_whitespace(after_cursor).len();
        let next_first_ch = after_cursor[next_ws_len..].chars().next();

        if prev_trimmed.is_empty() {
            // Previous line was blank -> delete the blank line cleanly without touching current indent.
            return Some(TextEdit {
                range: prev_start..line_start,
                replacement: String::new(),
                new_selection: prev_start..prev_start,
            });
        }

        if next_ws_len > 0 {
            let needs_space = !prev_trimmed.ends_with(['(', '[', '{', '.', ':', '!', '~'])
                && !matches!(next_first_ch, Some(')' | ']' | '}' | ';' | ',' | '.'));
            let joiner = if needs_space { " " } else { "" };
            let replace_start = prev_start + prev_trimmed.len();
            let replace_end = line_start + next_ws_len;
            let new_cursor = replace_start + joiner.len();
            return Some(TextEdit {
                range: replace_start..replace_end,
                replacement: joiner.to_owned(),
                new_selection: new_cursor..new_cursor,
            });
        }
    }

    None
}

/// IDEA **Smart Enter**:
/// - Expands `{|}`, `(|)`, `[|]` into 3 lines with `+1` indent on middle line and aligned closing bracket.
/// - Auto-indents `+1` level after lines ending with `{`, `(`, `[`, or `:` (Python/YAML).
/// - Continues Javadoc / block comments (`/**` -> ` * `, `* text` -> `* `).
/// - Preserves indentation on normal lines while stripping trailing whitespace from blank lines.
pub fn compute_smart_enter(
    text: &str,
    selection: Range<usize>,
    language: &LanguageId,
    tab: TabSize,
) -> Option<TextEdit> {
    if !selection.is_empty() {
        return None;
    }
    let cursor = clamp_char_boundary(text, selection.start);
    let (line_start, line_end) = line_bounds(text, cursor);
    let line_before = &text[line_start..cursor];
    let line_after = &text[cursor..line_end];
    let base_indent = leading_whitespace(line_before);
    let unit = indent_unit(tab);

    let trimmed_before = line_before.trim_end();
    let trimmed_after = line_after.trim_start();

    // Case 1: Between matching delimiters `{|}`, `(|)`, `[|]`.
    let between_pair = (trimmed_before.ends_with('{') && trimmed_after.starts_with('}'))
        || (trimmed_before.ends_with('(') && trimmed_after.starts_with(')'))
        || (trimmed_before.ends_with('[') && trimmed_after.starts_with(']'));
    if between_pair {
        let inner_indent = format!("{base_indent}{unit}");
        let replacement = format!("\n{inner_indent}\n{base_indent}");
        // Consume any whitespace between cursor and the closing bracket so it aligns cleanly.
        let after_ws_len = line_after.len() - trimmed_after.len();
        let new_cursor = cursor + 1 + inner_indent.len();
        return Some(TextEdit {
            range: cursor..cursor + after_ws_len,
            replacement,
            new_selection: new_cursor..new_cursor,
        });
    }

    // Case 2: Inside Javadoc / block comment (`/**` or `* ...` without closing `*/`).
    let stripped_before = trimmed_before.trim_start();
    if (stripped_before.starts_with("/**") || stripped_before.starts_with("/*"))
        && !stripped_before.contains("*/")
    {
        let next_prefix = format!("{base_indent} * ");
        let replacement = format!("\n{next_prefix}");
        let new_cursor = cursor + replacement.len();
        return Some(TextEdit {
            range: cursor..cursor,
            replacement,
            new_selection: new_cursor..new_cursor,
        });
    }
    if stripped_before.starts_with('*') && !stripped_before.starts_with("*/") {
        let next_prefix = format!("{base_indent}* ");
        let replacement = format!("\n{next_prefix}");
        let new_cursor = cursor + replacement.len();
        return Some(TextEdit {
            range: cursor..cursor,
            replacement,
            new_selection: new_cursor..new_cursor,
        });
    }

    // Case 3: Line opens a new block (`{`, `(`, `[`, or `:` in Python/YAML).
    let opens_block = trimmed_before.ends_with('{')
        || trimmed_before.ends_with('(')
        || trimmed_before.ends_with('[')
        || (is_colon_indent_language(language) && trimmed_before.ends_with(':'));
    if opens_block {
        let next_indent = format!("{base_indent}{unit}");
        let after_ws_len = line_after.len() - trimmed_after.len();
        let replacement = format!("\n{next_indent}");
        let new_cursor = cursor + replacement.len();
        return Some(TextEdit {
            range: cursor..cursor + after_ws_len,
            replacement,
            new_selection: new_cursor..new_cursor,
        });
    }

    // Case 4: Standard indented line -> preserve current line's indentation cleanly.
    // If the line before cursor is purely whitespace, clear it so we don't leave trailing spaces.
    let (replace_start, next_indent) = if trimmed_before.is_empty() && !line_before.is_empty() {
        (line_start, base_indent.to_owned())
    } else {
        (cursor, base_indent.to_owned())
    };
    let after_ws_len = line_after.len() - trimmed_after.len();
    let replacement = format!("\n{next_indent}");
    let new_cursor = replace_start + replacement.len();
    Some(TextEdit {
        range: replace_start..cursor + after_ws_len,
        replacement,
        new_selection: new_cursor..new_cursor,
    })
}

/// IDEA `Shift+Enter`: Start new auto-indented line below without splitting the current line.
pub fn compute_start_new_line_below(
    text: &str,
    cursor: usize,
    language: &LanguageId,
    tab: TabSize,
) -> TextEdit {
    let (line_start, line_end) = line_bounds(text, cursor);
    let line_text = &text[line_start..line_end];
    let base_indent = leading_whitespace(line_text);
    let trimmed = line_text.trim_end();
    let extra = if trimmed.ends_with('{')
        || trimmed.ends_with('(')
        || trimmed.ends_with('[')
        || (is_colon_indent_language(language) && trimmed.ends_with(':'))
    {
        indent_unit(tab)
    } else {
        String::new()
    };
    let replacement = format!("\n{base_indent}{extra}");
    let new_cursor = line_end + replacement.len();
    TextEdit {
        range: line_end..line_end,
        replacement,
        new_selection: new_cursor..new_cursor,
    }
}

/// IDEA `Ctrl+Alt+Enter`: Start new auto-indented line directly above the current line.
pub fn compute_start_new_line_above(text: &str, cursor: usize) -> TextEdit {
    let (line_start, line_end) = line_bounds(text, cursor);
    let base_indent = leading_whitespace(&text[line_start..line_end]);
    let replacement = format!("{base_indent}\n");
    let new_cursor = line_start + base_indent.len();
    TextEdit {
        range: line_start..line_start,
        replacement,
        new_selection: new_cursor..new_cursor,
    }
}

/// IDEA `Ctrl+D`: Duplicate current line (when selection is empty) or duplicate selected text.
pub fn compute_duplicate(text: &str, selection: Range<usize>) -> TextEdit {
    let start = clamp_char_boundary(text, selection.start);
    let end = clamp_char_boundary(text, selection.end);
    if end > start {
        let selected = text[start..end].to_owned();
        let new_start = end;
        let new_end = end + selected.len();
        return TextEdit {
            range: end..end,
            replacement: selected,
            new_selection: new_start..new_end,
        };
    }

    let (line_start, line_end) = line_bounds(text, start);
    let col_offset = start - line_start;
    let line_text = &text[line_start..line_end];
    let replacement = format!("\n{line_text}");
    let new_cursor = line_end + 1 + col_offset;
    TextEdit {
        range: line_end..line_end,
        replacement,
        new_selection: new_cursor..new_cursor,
    }
}

/// IDEA `Ctrl+Y`: Delete entire current line (or all lines spanned by selection).
pub fn compute_delete_line(text: &str, selection: Range<usize>) -> Option<TextEdit> {
    if text.is_empty() {
        return None;
    }
    let start = clamp_char_boundary(text, selection.start);
    let end = clamp_char_boundary(text, selection.end);
    let (first_start, _) = line_bounds(text, start);
    let effective_end = if end > start && end > 0 && text.as_bytes()[end - 1] == b'\n' {
        end - 1
    } else {
        end
    };
    let (_, last_end) = line_bounds(text, effective_end);
    let col_offset = start - first_start;

    let (del_start, del_end) = if last_end < text.len() {
        // Consume the trailing `\n` of the deleted line block.
        (first_start, last_end + 1)
    } else if first_start > 0 {
        // Deleting the very last line -> also consume the preceding `\n`.
        (first_start - 1, last_end)
    } else {
        // Deleting the only line in the file.
        (0, last_end)
    };

    let new_cursor = if del_end < text.len() {
        let next_line_len = text[del_end..]
            .find('\n')
            .unwrap_or(text.len() - del_end);
        del_start + col_offset.min(next_line_len)
    } else {
        let (prev_start, _) = line_bounds(text, del_start);
        let prev_len = del_start - prev_start;
        prev_start + col_offset.min(prev_len)
    };

    Some(TextEdit {
        range: del_start..del_end,
        replacement: String::new(),
        new_selection: new_cursor..new_cursor,
    })
}

/// IDEA `Ctrl+/`: Toggle line comment across the current line or all selected lines,
/// keeping aligned indentation like JetBrains IDEA.
pub fn compute_toggle_line_comment(
    text: &str,
    selection: Range<usize>,
    language: &LanguageId,
) -> Option<TextEdit> {
    let token = line_comment_token(language)?;
    let start = clamp_char_boundary(text, selection.start);
    let end = clamp_char_boundary(text, selection.end);
    let (block_start, _) = line_bounds(text, start);
    let effective_end = if end > start && end > 0 && text.as_bytes()[end - 1] == b'\n' {
        end - 1
    } else {
        end
    };
    let (_, block_end) = line_bounds(text, effective_end);

    let block = &text[block_start..block_end];
    let lines: Vec<&str> = block.split('\n').collect();
    let non_empty: Vec<&&str> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    let all_commented = !non_empty.is_empty()
        && non_empty
            .iter()
            .all(|l| l.trim_start().starts_with(token));

    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    if all_commented {
        for line in &lines {
            let ws_len = leading_whitespace(line).len();
            let rest = &line[ws_len..];
            if let Some(after_tok) = rest.strip_prefix(token) {
                let cleaned = after_tok.strip_prefix(' ').unwrap_or(after_tok);
                out_lines.push(format!("{}{cleaned}", &line[..ws_len]));
            } else {
                out_lines.push((*line).to_owned());
            }
        }
    } else {
        let min_indent = non_empty
            .iter()
            .map(|l| leading_whitespace(l).len())
            .min()
            .unwrap_or(0);
        for line in &lines {
            if line.trim().is_empty() && lines.len() > 1 {
                out_lines.push((*line).to_owned());
            } else {
                let split = min_indent.min(line.len());
                out_lines.push(format!("{}{token} {}", &line[..split], &line[split..]));
            }
        }
    }

    let replacement = out_lines.join("\n");
    let new_selection = if selection.is_empty() {
        let delta = replacement.len() as isize - block.len() as isize;
        let next_pos = (start as isize + delta).clamp(block_start as isize, (block_start + replacement.len()) as isize) as usize;
        next_pos..next_pos
    } else {
        block_start..(block_start + replacement.len())
    };

    Some(TextEdit {
        range: block_start..block_end,
        replacement,
        new_selection,
    })
}

/// IDEA `Alt+Shift+Up` / `Alt+Shift+Down`: Move the current line (or selected lines) up or down.
pub fn compute_move_lines(text: &str, selection: Range<usize>, move_up: bool) -> Option<TextEdit> {
    let start = clamp_char_boundary(text, selection.start);
    let end = clamp_char_boundary(text, selection.end);
    let (block_start, _) = line_bounds(text, start);
    let effective_end = if end > start && end > 0 && text.as_bytes()[end - 1] == b'\n' {
        end - 1
    } else {
        end
    };
    let (_, block_end) = line_bounds(text, effective_end);

    if move_up {
        if block_start == 0 {
            return None;
        }
        let prev_newline = block_start - 1;
        let (prev_start, _) = line_bounds(text, prev_newline);
        let prev_line = &text[prev_start..prev_newline];
        let block = &text[block_start..block_end];
        let replacement = format!("{block}\n{prev_line}");
        let shift = prev_line.len() + 1;
        Some(TextEdit {
            range: prev_start..block_end,
            replacement,
            new_selection: (start - shift)..(end - shift),
        })
    } else {
        if block_end >= text.len() {
            return None;
        }
        let next_line_start = block_end + 1;
        let (_, next_line_end) = line_bounds(text, next_line_start);
        let next_line = &text[next_line_start..next_line_end];
        let block = &text[block_start..block_end];
        let replacement = format!("{next_line}\n{block}");
        let shift = next_line.len() + 1;
        Some(TextEdit {
            range: block_start..next_line_end,
            replacement,
            new_selection: (start + shift)..(end + shift),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, edit: &TextEdit) -> String {
        let mut out = String::new();
        out.push_str(&text[..edit.range.start]);
        out.push_str(&edit.replacement);
        out.push_str(&text[edit.range.end..]);
        out
    }

    #[test]
    fn smart_backspace_deletes_blank_indented_line_back_to_previous_line_in_one_press() {
        let src = "    int x = 1;\n        ";
        let cursor = src.len();
        let edit = compute_smart_backspace(src, cursor..cursor, TabSize { tab_size: 4, hard_tabs: false })
            .expect("should smart-backspace blank indented line");
        let after = apply(src, &edit);
        assert_eq!(after, "    int x = 1;");
        assert_eq!(edit.new_selection, after.len()..after.len());
    }

    #[test]
    fn smart_backspace_unindents_leading_spaces_to_previous_tab_stop() {
        let src = "    void foo() {\n        return;\n    }";
        let cursor = "    void foo() {\n        ".len();
        let edit = compute_smart_backspace(src, cursor..cursor, TabSize { tab_size: 4, hard_tabs: false })
            .expect("should unindent 8 -> 4 spaces");
        let after = apply(src, &edit);
        assert_eq!(after, "    void foo() {\n    return;\n    }");
        assert_eq!(edit.new_selection, (cursor - 4)..(cursor - 4));
    }

    #[test]
    fn smart_backspace_joins_indented_line_from_column_zero() {
        let src = "    int a = 1 +\n        2;";
        let cursor = "    int a = 1 +\n".len();
        let edit = compute_smart_backspace(src, cursor..cursor, TabSize { tab_size: 4, hard_tabs: false })
            .expect("should smart-join indented line");
        let after = apply(src, &edit);
        assert_eq!(after, "    int a = 1 + 2;");
    }

    #[test]
    fn smart_enter_expands_brace_pair_with_proper_indentation() {
        let src = "    if (ok) {}";
        let cursor = "    if (ok) {".len();
        let edit = compute_smart_enter(
            src,
            cursor..cursor,
            &LanguageId::new("java"),
            TabSize { tab_size: 4, hard_tabs: false },
        )
        .expect("should expand braces");
        let after = apply(src, &edit);
        assert_eq!(after, "    if (ok) {\n        \n    }");
        assert_eq!(edit.new_selection.start, "    if (ok) {\n        ".len());
    }

    #[test]
    fn duplicates_deletes_comments_and_moves_lines_cleanly() {
        let src = "    int a = 1;\n    int b = 2;";
        let dup = compute_duplicate(src, 4..4);
        assert_eq!(apply(src, &dup), "    int a = 1;\n    int a = 1;\n    int b = 2;");

        let del = compute_delete_line(src, 4..4).expect("delete first line");
        assert_eq!(apply(src, &del), "    int b = 2;");

        let cmt = compute_toggle_line_comment(src, 0..src.len(), &LanguageId::new("java"))
            .expect("comment both lines");
        let commented = apply(src, &cmt);
        assert_eq!(commented, "    // int a = 1;\n    // int b = 2;");
        let uncmt = compute_toggle_line_comment(&commented, 0..commented.len(), &LanguageId::new("java"))
            .expect("uncomment both lines");
        assert_eq!(apply(&commented, &uncmt), src);

        let moved = compute_move_lines(src, 4..4, false).expect("move first line down");
        assert_eq!(apply(src, &moved), "    int b = 2;\n    int a = 1;");
    }
}
