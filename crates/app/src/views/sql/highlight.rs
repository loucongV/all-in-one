//! SQL syntax highlighter (`InputHighlighter`) and schema-aware completion provider
//! (`CompletionProvider`) for AIO's SQL Workbench editors using the Islands Dark theme.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use aio_db::ide_db::CompletionModel;
use anyhow::Result;
use gpui::{App, Context, HighlightStyle, SharedString, Task, Window};
use gpui_base::input::{
    CompletionProvider, EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, Documentation,
    MarkupContent, MarkupKind,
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

fn is_sql_keyword(word_upper: &str) -> bool {
    SQL_KEYWORDS.binary_search(&word_upper).is_ok()
}

fn is_sql_function(word_upper: &str) -> bool {
    SQL_FUNCTIONS.binary_search(&word_upper).is_ok()
}

/// Tokenizes SQL text into ordered, non-overlapping UTF-8 byte spans for syntax highlighting.
fn lex_sql(text: &str) -> Vec<(Range<usize>, SqlTokenKind)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut spans = Vec::new();

    while i < len {
        let b = bytes[i];
        // Line comment `--` or `#`
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-') || b == b'#' {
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
        // Single-quoted string literal
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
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
            let upper = word.to_ascii_uppercase();
            if is_sql_keyword(&upper) {
                spans.push((start..i, SqlTokenKind::Keyword));
            } else {
                // Highlight built-in functions or identifiers followed immediately by `(`.
                let mut look = i;
                while look < len && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if (look < len && bytes[look] == b'(') || is_sql_function(&upper) {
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
    spans: Vec<(Range<usize>, SqlTokenKind)>,
}

impl SqlInputHighlighter {
    pub fn new() -> Self {
        Self { spans: Vec::new() }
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
        self.spans = lex_sql(&text.to_string());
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

/// Shared schema completion cache updated asynchronously when a data source connects.
pub type SharedSqlCompletion = Arc<Mutex<Option<Arc<CompletionModel>>>>;

/// Schema-aware SQL completion provider backed by `ide-db`'s `CompletionModel`.
pub struct SqlCompletionProvider {
    model: SharedSqlCompletion,
}

impl SqlCompletionProvider {
    pub fn new(model: SharedSqlCompletion) -> Self {
        Self { model }
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: CompletionContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let model = self.model.lock().expect("sql completion lock").clone();
        let full = text.to_string();
        let clamped = offset.min(full.len());
        let prefix_slice = &full[..full.floor_char_boundary(clamped)];

        let items = build_sql_completions(prefix_slice, model.as_deref());
        Task::ready(Ok(CompletionResponse::Array(items)))
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        new_text == "."
            || new_text
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
    }
}

fn build_sql_completions(prefix_text: &str, model: Option<&CompletionModel>) -> Vec<CompletionItem> {
    // Detect `<qualifier>.<partial>` vs plain `<partial>`.
    let mut word_start = prefix_text.len();
    for (idx, ch) in prefix_text.char_indices().rev() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            word_start = idx;
        } else {
            break;
        }
    }
    let partial = &prefix_text[word_start..];
    let partial_lower = partial.to_ascii_lowercase();

    let qualifier = if word_start > 0 && prefix_text.as_bytes()[word_start - 1] == b'.' {
        let before_dot = &prefix_text[..word_start - 1];
        let mut q_start = before_dot.len();
        for (idx, ch) in before_dot.char_indices().rev() {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '`' || ch == '"' {
                q_start = idx;
            } else {
                break;
            }
        }
        Some(before_dot[q_start..].trim_matches(['`', '"']))
    } else {
        None
    };

    let mut items = Vec::new();

    if let Some(model) = model {
        if let Some(qual) = qualifier {
            let qual_lower = qual.to_ascii_lowercase();
            // Match either schema.table or table.column.
            for t in &model.tables {
                if t.schema.to_ascii_lowercase() == qual_lower
                    && (partial_lower.is_empty()
                        || t.name.to_ascii_lowercase().contains(&partial_lower))
                {
                    items.push(CompletionItem {
                        label: t.name.clone(),
                        kind: Some(CompletionItemKind::CLASS),
                        detail: Some(format!("{} · {} 列", t.schema, t.columns.len())),
                        ..Default::default()
                    });
                }
                if t.name.to_ascii_lowercase() == qual_lower {
                    for col in &t.columns {
                        if partial_lower.is_empty()
                            || col.name.to_ascii_lowercase().contains(&partial_lower)
                        {
                            items.push(column_completion_item(&t.name, col));
                        }
                    }
                }
            }
            if !items.is_empty() {
                return items;
            }
        }

        // Unqualified: tables first, then columns matching the typed prefix.
        for t in &model.tables {
            if partial_lower.is_empty() || t.name.to_ascii_lowercase().contains(&partial_lower) {
                items.push(CompletionItem {
                    label: t.name.clone(),
                    kind: Some(CompletionItemKind::CLASS),
                    detail: Some(format!("{} ({} 列)", t.schema, t.columns.len())),
                    ..Default::default()
                });
            }
        }
        if !partial_lower.is_empty() {
            for t in &model.tables {
                for col in &t.columns {
                    if col.name.to_ascii_lowercase().contains(&partial_lower) {
                        items.push(column_completion_item(&t.name, col));
                    }
                }
            }
        }
    }

    // SQL keywords & functions.
    if !partial_lower.is_empty() {
        for &kw in SQL_KEYWORDS {
            if kw.to_ascii_lowercase().starts_with(&partial_lower) {
                items.push(CompletionItem {
                    label: kw.to_owned(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("SQL 关键字".to_owned()),
                    ..Default::default()
                });
            }
        }
        for &func in SQL_FUNCTIONS {
            if func.to_ascii_lowercase().starts_with(&partial_lower) {
                items.push(CompletionItem {
                    label: format!("{func}()"),
                    insert_text: Some(format!("{func}(")),
                    kind: Some(CompletionItemKind::FUNCTION),
                    detail: Some("SQL 函数".to_owned()),
                    ..Default::default()
                });
            }
        }
    }

    items.truncate(80);
    items
}

fn column_completion_item(
    table_name: &str,
    col: &aio_db::ide_db::CompletionColumn,
) -> CompletionItem {
    let pk = if col.primary_key { " PK" } else { "" };
    let null = if col.nullable { "" } else { " NOT NULL" };
    CompletionItem {
        label: col.name.clone(),
        kind: Some(CompletionItemKind::FIELD),
        detail: Some(format!("{table_name} · {}{pk}{null}", col.data_type)),
        documentation: col.comment.as_ref().map(|c| {
            Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::PlainText,
                value: c.clone(),
            })
        }),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexes_sql_keywords_strings_numbers_comments_and_functions() {
        let sql = "-- 注释\nSELECT COUNT(id), `name` FROM users WHERE age >= 18 AND status = 'ok'";
        let spans = lex_sql(sql);
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "-- 注释" && *k == SqlTokenKind::Comment));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "SELECT" && *k == SqlTokenKind::Keyword));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "COUNT" && *k == SqlTokenKind::Function));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "`name`" && *k == SqlTokenKind::IdentifierQuoted));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "18" && *k == SqlTokenKind::Number));
        assert!(spans.iter().any(|(r, k)| &sql[r.clone()] == "'ok'" && *k == SqlTokenKind::String));
    }
}
