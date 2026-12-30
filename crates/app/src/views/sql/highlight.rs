//! SQL syntax highlighter (`InputHighlighter`), OpenIDEA-style schema/alias/FK-aware
//! completion provider (`CompletionProvider`), quick hover documentation (`HoverProvider`),
//! and live SQL diagnostics for AIO's SQL Workbench editors.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use aio_db::ide_db::{CompletionModel, DbDriver};
use aio_db::{
    SqlCandidateKind, SqlDiagnosticSeverity, diagnose_sql, sql_completions, sql_hover_at,
};
use anyhow::Result;
use gpui::{App, AppContext as _, Context, Entity, HighlightStyle, SharedString, Task, Window};
use gpui_base::input::{
    CompletionProvider, Diagnostic, DiagnosticSeverity, EditorState, FoldRange,
    HighlightStyleResolver, HoverProvider, InputEdit, InputHighlighter, Position, RopeExt as _,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Documentation, Hover, HoverContents, MarkupContent, MarkupKind, TextEdit,
};
use ropey::Rope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SqlTokenKind {
    Keyword,
    Function,
    String,
    Number,
    Comment,
    IdentifierQuoted,
    Operator,
}

impl SqlTokenKind {
    fn theme_token(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::Function => "function",
            Self::String => "string",
            Self::Number => "number",
            Self::Comment => "comment",
            Self::IdentifierQuoted => "property",
            Self::Operator => "operator",
        }
    }
}

const SQL_KEYWORDS: &[&str] = &[
    "ADD", "ALL", "ALTER", "AND", "AS", "ASC", "AUTO_INCREMENT", "BEGIN", "BETWEEN", "BIGINT",
    "BINARY", "BLOB", "BOOLEAN", "BY", "CALL", "CASCADE", "CASE", "CAST", "CHAR", "CHECK",
    "COLUMN", "COMMIT", "CONSTRAINT", "CREATE", "CROSS", "CURRENT_DATE", "CURRENT_TIME",
    "CURRENT_TIMESTAMP", "DATABASE", "DATABASES", "DATE", "DATETIME", "DECIMAL", "DEFAULT",
    "DELETE", "DESC", "DESCRIBE", "DISTINCT", "DOUBLE", "DROP", "ELSE", "END", "ENGINE",
    "EXCEPT", "EXISTS", "EXPLAIN", "FALSE", "FETCH", "FIRST", "FLOAT", "FOR", "FOREIGN", "FROM",
    "FULL", "GRANT", "GROUP", "HAVING", "IF", "ILIKE", "IN", "INDEX", "INNER", "INSERT", "INT",
    "INTEGER", "INTERSECT", "INTO", "IS", "JOIN", "KEY", "LEFT", "LIKE", "LIMIT", "MATERIALIZED",
    "MERGE", "NATURAL", "NOT", "NULL", "NUMERIC", "OFFSET", "ON", "OR", "ORDER", "OUTER",
    "OVER", "PARTITION", "PRAGMA", "PRIMARY", "PROCEDURE", "REFERENCES", "RENAME", "REPLACE",
    "RETURNING", "REVOKE", "RIGHT", "ROLLBACK", "ROW", "ROWS", "SCHEMA", "SELECT", "SET", "SHOW",
    "SMALLINT", "START", "TABLE", "TABLES", "TEMP", "TEMPORARY", "TEXT", "THEN", "TIME",
    "TIMESTAMP", "TINYINT", "TOP", "TRANSACTION", "TRIGGER", "TRUE", "TRUNCATE", "UNION",
    "UNIQUE", "UNSIGNED", "UPDATE", "USE", "USING", "VALUES", "VARCHAR", "VIEW", "WHEN", "WHERE",
    "WINDOW", "WITH",
];

const SQL_FUNCTIONS: &[&str] = &[
    "ABS", "AVG", "CAST", "CEIL", "CEILING", "COALESCE", "CONCAT", "CONCAT_WS", "COUNT",
    "DATE_FORMAT", "DATE_TRUNC", "EXTRACT", "FLOOR", "GROUP_CONCAT", "IFNULL", "JSON_EXTRACT",
    "JSON_OBJECT", "LAG", "LEAD", "LEFT", "LENGTH", "LOWER", "LTRIM", "MAX", "MIN", "NOW",
    "NULLIF", "RANK", "REPLACE", "RIGHT", "ROUND", "ROW_NUMBER", "RTRIM", "SUBSTR", "SUBSTRING",
    "SUM", "TO_CHAR", "TO_DATE", "TRIM", "UPPER",
];

/// Checks an ASCII identifier word against `SQL_KEYWORDS` / `SQL_FUNCTIONS` using a stack buffer
/// (zero heap allocations per token).
fn match_ascii_upper_in_sorted(word: &str, sorted: &[&str]) -> bool {
    let bytes = word.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    let mut buf = [0u8; 32];
    for (dst, &src) in buf.iter_mut().zip(bytes.iter()) {
        *dst = src.to_ascii_uppercase();
    }
    let Ok(upper) = std::str::from_utf8(&buf[..bytes.len()]) else {
        return false;
    };
    sorted.binary_search(&upper).is_ok()
}

fn is_sql_keyword_word(word: &str) -> bool {
    match_ascii_upper_in_sorted(word, SQL_KEYWORDS)
}

fn is_sql_function_word(word: &str) -> bool {
    match_ascii_upper_in_sorted(word, SQL_FUNCTIONS)
}

/// Tokenizes SQL text into ordered, non-overlapping UTF-8 byte spans for syntax highlighting
/// using driver-aware comment, quoting, and string-escape rules.
fn lex_sql(text: &str, driver: DbDriver) -> Vec<(Range<usize>, SqlTokenKind)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut spans = Vec::new();
    let hash_comments = matches!(driver, DbDriver::Mysql | DbDriver::Clickhouse);
    let backslash_escapes = matches!(driver, DbDriver::Mysql | DbDriver::Clickhouse);
    let bracket_idents = matches!(driver, DbDriver::SqlServer | DbDriver::Sqlite);
    let dollar_strings = driver == DbDriver::Postgres;

    while i < len {
        let b = bytes[i];
        // Line comment `--` (all dialects) or `#` (MySQL / ClickHouse)
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') || (hash_comments && b == b'#') {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            spans.push((start..i, SqlTokenKind::Comment));
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            spans.push((start..i, SqlTokenKind::Comment));
            continue;
        }
        // Postgres dollar-quoted string (`$$...$$` or `$tag$...$tag$`)
        if dollar_strings && b == b'$' {
            let mut tag_end = i + 1;
            while tag_end < len
                && (bytes[tag_end].is_ascii_alphanumeric() || bytes[tag_end] == b'_')
            {
                tag_end += 1;
            }
            if tag_end < len && bytes[tag_end] == b'$' {
                let tag = &text[i..=tag_end];
                let start = i;
                i = tag_end + 1;
                if let Some(rel) = text[i..].find(tag) {
                    i += rel + tag.len();
                } else {
                    i = len;
                }
                spans.push((start..i, SqlTokenKind::String));
                continue;
            }
        }
        // Single-quoted string literal
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if backslash_escapes && bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            spans.push((start..i, SqlTokenKind::String));
            continue;
        }
        // Backtick or double-quoted identifier
        if b == b'`' || b == b'"' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == quote {
                    i += 1;
                    if i < len && bytes[i] == quote {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            spans.push((start..i, SqlTokenKind::IdentifierQuoted));
            continue;
        }
        // Bracket-quoted identifier (`[col]`) for SQL Server / SQLite
        if bracket_idents && b == b'[' {
            let start = i;
            i += 1;
            while i < len && bytes[i] != b']' && bytes[i] != b'\n' {
                i += 1;
            }
            if i < len && bytes[i] == b']' {
                i += 1;
            }
            spans.push((start..i, SqlTokenKind::IdentifierQuoted));
            continue;
        }
        // Number literal
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                i += 1;
            }
            spans.push((start..i, SqlTokenKind::Number));
            continue;
        }
        // Identifier / keyword / function
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            if is_sql_keyword_word(word) {
                spans.push((start..i, SqlTokenKind::Keyword));
            } else {
                // Highlight built-in functions or identifiers followed immediately by `(`.
                let mut look = i;
                while look < len && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if (look < len && bytes[look] == b'(') || is_sql_function_word(word) {
                    spans.push((start..i, SqlTokenKind::Function));
                }
            }
            continue;
        }
        // Operators
        if matches!(b, b'=' | b'<' | b'>' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%') {
            spans.push((i..i + 1, SqlTokenKind::Operator));
            i += 1;
            continue;
        }
        // Advance safely by UTF-8 character boundary.
        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    spans
}

/// Lightweight SQL `InputHighlighter` for `gpui-component::input::Editor`.
pub struct SqlInputHighlighter {
    driver: DbDriver,
    shared: Option<SharedSqlCompletion>,
    spans: Vec<(Range<usize>, SqlTokenKind)>,
}

impl SqlInputHighlighter {
    pub fn new() -> Self {
        Self {
            driver: DbDriver::Mysql,
            shared: None,
            spans: Vec::new(),
        }
    }

    pub fn with_shared(shared: SharedSqlCompletion) -> Self {
        let driver = shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .driver;
        Self {
            driver,
            shared: Some(shared),
            spans: Vec::new(),
        }
    }

    fn effective_driver(&self) -> DbDriver {
        self.shared
            .as_ref()
            .map(|s| s.lock().unwrap_or_else(|e| e.into_inner()).driver)
            .unwrap_or(self.driver)
    }
}

impl InputHighlighter for SqlInputHighlighter {
    fn language(&self) -> SharedString {
        SharedString::new_static("sql")
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.spans = lex_sql(&text.to_string(), self.effective_driver());
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.start >= range.end {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut cursor = range.start;
        let first_idx = self.spans.partition_point(|(r, _)| r.end <= range.start);
        for (span, kind) in &self.spans[first_idx..] {
            if span.start >= range.end {
                break;
            }
            let seg_start = span.start.max(cursor);
            let seg_end = span.end.min(range.end);
            if seg_start > cursor {
                out.push((cursor..seg_start, HighlightStyle::default()));
            }
            if seg_end > seg_start {
                let style = resolver.style(kind.theme_token()).unwrap_or_default();
                out.push((seg_start..seg_end, style));
                cursor = seg_end;
            }
        }
        if cursor < range.end {
            out.push((cursor..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// Live SQL intelligence context shared between a console's editor providers and `SqlWorkbenchView`.
#[derive(Clone)]
pub struct SqlCompletionState {
    pub driver: DbDriver,
    pub model: Option<Arc<CompletionModel>>,
}

impl Default for SqlCompletionState {
    fn default() -> Self {
        Self {
            driver: DbDriver::Mysql,
            model: None,
        }
    }
}

pub type SharedSqlCompletion = Arc<Mutex<SqlCompletionState>>;

/// Converts a UTF-8 byte offset in `text` to a 0-based LSP UTF-16 `(line, character)` position.
fn byte_offset_to_lsp_position(text: &str, byte_offset: usize) -> lsp_types::Position {
    let clamped = text.floor_char_boundary(byte_offset.min(text.len()));
    let prefix = &text[..clamped];
    let line = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
    let line_start = prefix.rfind('\n').map_or(0, |i| i + 1);
    let character = prefix[line_start..].encode_utf16().count() as u32;
    lsp_types::Position::new(line, character)
}

fn byte_range_to_lsp_range(text: &str, range: &Range<usize>) -> lsp_types::Range {
    lsp_types::Range {
        start: byte_offset_to_lsp_position(text, range.start),
        end: byte_offset_to_lsp_position(text, range.end),
    }
}

/// OpenIDEA-style SQL completion provider backed by `aio_db::sql_completions`.
pub struct SqlCompletionProvider {
    state: SharedSqlCompletion,
}

impl SqlCompletionProvider {
    pub fn new(state: SharedSqlCompletion) -> Self {
        Self { state }
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let snap = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let full = text.to_string();
        cx.background_spawn(async move {
            let res = sql_completions(&full, offset, snap.driver, snap.model.as_deref());
            let edit_range = byte_range_to_lsp_range(&full, &res.replace_range);

            let items: Vec<CompletionItem> = res
                .items
                .into_iter()
                .enumerate()
                .map(|(idx, cand)| CompletionItem {
                    label: cand.label,
                    kind: Some(match cand.kind {
                        SqlCandidateKind::Table => CompletionItemKind::CLASS,
                        SqlCandidateKind::View => CompletionItemKind::INTERFACE,
                        SqlCandidateKind::Column => CompletionItemKind::FIELD,
                        SqlCandidateKind::Columns => CompletionItemKind::SNIPPET,
                        SqlCandidateKind::Keyword => CompletionItemKind::KEYWORD,
                        SqlCandidateKind::Function => CompletionItemKind::FUNCTION,
                        SqlCandidateKind::Schema => CompletionItemKind::MODULE,
                        SqlCandidateKind::Alias => CompletionItemKind::VARIABLE,
                        SqlCandidateKind::Join => CompletionItemKind::OPERATOR,
                    }),
                    detail: cand.detail,
                    documentation: cand.doc_markdown.map(|md| {
                        Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: md,
                        })
                    }),
                    sort_text: Some(format!("{idx:04}")),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: edit_range,
                        new_text: cand.insert_text,
                    })),
                    ..Default::default()
                })
                .collect();

            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text == "."
            || new_text
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
    }
}

/// Quick hover documentation provider showing table columns and column types/comments.
pub struct SqlHoverProvider {
    state: SharedSqlCompletion,
}

impl SqlHoverProvider {
    pub fn new(state: SharedSqlCompletion) -> Self {
        Self { state }
    }
}

impl HoverProvider for SqlHoverProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let snap = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let full = text.to_string();
        cx.background_spawn(async move {
            let hover =
                sql_hover_at(&full, offset, snap.driver, snap.model.as_deref()).map(|info| Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: info.markdown,
                    }),
                    range: Some(byte_range_to_lsp_range(&full, &info.range)),
                });
            Ok(hover)
        })
    }
}

/// Recomputes lexical SQL syntax diagnostics & unresolved symbol warnings onto `editor`
/// off the UI thread using `RopeExt::offset_to_position` (O(log L), exact char positions).
pub fn apply_sql_diagnostics(
    editor: &Entity<EditorState>,
    completion: &SharedSqlCompletion,
    cx: &mut App,
) {
    let snap = completion
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let (full, rope) = {
        let st = editor.read(cx);
        let rope = st.text().clone();
        (rope.to_string(), rope)
    };
    let expected_len = full.len();
    let weak_editor = editor.downgrade();
    cx.spawn(async move |cx| {
        let entries = cx
            .background_executor()
            .spawn(async move {
                let found = diagnose_sql(&full, snap.driver, snap.model.as_deref());
                found
                    .into_iter()
                    .map(|d| {
                        let start_off = d.range.start.min(full.len());
                        let end_off = d.range.end.max(start_off.saturating_add(1)).min(full.len());
                        let start = rope.offset_to_position(start_off);
                        let end = rope.offset_to_position(end_off);
                        let severity = match d.severity {
                            SqlDiagnosticSeverity::Error => DiagnosticSeverity::Error,
                            SqlDiagnosticSeverity::Warning => DiagnosticSeverity::Warning,
                        };
                        Diagnostic::new(Position::new(start.line, start.character)..Position::new(end.line, end.character), d.message)
                            .with_severity(severity)
                            .with_source("sql")
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        let _ = weak_editor.update(cx, |st, cx| {
            // Skip stale diagnostics if the user already edited the buffer further.
            if st.text().len() != expected_len {
                return;
            }
            let rope = st.text().clone();
            if let Some(diags) = st.diagnostics_mut() {
                diags.reset(&rope);
                diags.extend(entries);
            }
            cx.notify();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_sql_keywords_strings_numbers_comments_and_functions() {
        let sql = "-- 注释\nSELECT COUNT(id), `name` FROM users WHERE age >= 18 AND status = 'ok'";
        let spans = lex_sql(sql, DbDriver::Mysql);
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "-- 注释" && *k == SqlTokenKind::Comment));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "SELECT" && *k == SqlTokenKind::Keyword));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "COUNT" && *k == SqlTokenKind::Function));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "`name`" && *k == SqlTokenKind::IdentifierQuoted));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "18" && *k == SqlTokenKind::Number));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "'ok'" && *k == SqlTokenKind::String));
    }

    #[test]
    fn converts_multibyte_utf8_offsets_to_utf16_lsp_positions() {
        let sql = "-- 注释\nSELECT u.id FROM users u";
        let offset = sql.find("id").unwrap();
        let pos = byte_offset_to_lsp_position(sql, offset);
        assert_eq!(pos.line, 1);
        assert_eq!(pos.character, "SELECT u.".len() as u32);
    }
}
