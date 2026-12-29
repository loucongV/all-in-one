//! OpenIDEA / DataGrip-style SQL intelligence engine:
//!
//! - Lexical SQL tokenizer & forgiving caret clause analyzer (works on half-typed SQL)
//! - Schema-, alias-, CTE-, and foreign-key-aware SQL completion (`sql_completions`)
//! - Quick hover documentation for tables, aliases, and columns (`sql_hover_at`)
//! - Lexical syntax & unresolved-symbol diagnostics (`diagnose_sql`)
//! - Table Data `WHERE` / `ORDER BY` clause completion & `ORDER BY` parser (`parse_order_by`,
//!   `format_order_by`, `complete_table_clause`)

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ide_db::{
    ColumnInfo, CompletionColumn, CompletionModel, CompletionTable, DbDriver, DbTableKind, SortKey,
};

// -----------------------------------------------------------------------------
// Public Types
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlCandidateKind {
    Table,
    View,
    Column,
    Columns,
    Keyword,
    Function,
    Schema,
    Alias,
    Join,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlCandidate {
    pub label: String,
    pub insert_text: String,
    pub kind: SqlCandidateKind,
    pub detail: Option<String>,
    pub doc_markdown: Option<String>,
    pub boost: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlCompletionResult {
    /// UTF-8 byte range in the source text that accepting a candidate replaces.
    pub replace_range: Range<usize>,
    pub query: String,
    pub items: Vec<SqlCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlHoverInfo {
    /// UTF-8 byte range of the hovered identifier.
    pub range: Range<usize>,
    pub markdown: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlDiagnosticSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlDiagnostic {
    pub range: Range<usize>,
    pub severity: SqlDiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableClauseKind {
    Where,
    OrderBy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableClauseCandidate {
    pub label: String,
    pub insert_text: String,
    pub is_column: bool,
    pub detail: String,
    pub primary_key: bool,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableClauseCompletion {
    pub replace_range: Range<usize>,
    pub items: Vec<TableClauseCandidate>,
}

// -----------------------------------------------------------------------------
// Dialect Vocabulary
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct SqlFuncSpec {
    name: &'static str,
    params: &'static str,
    returns: &'static str,
    aggregate: bool,
}

const COMMON_FUNCTIONS: &[SqlFuncSpec] = &[
    SqlFuncSpec { name: "COUNT", params: "*", returns: "BIGINT", aggregate: true },
    SqlFuncSpec { name: "SUM", params: "expr", returns: "NUMERIC", aggregate: true },
    SqlFuncSpec { name: "AVG", params: "expr", returns: "NUMERIC", aggregate: true },
    SqlFuncSpec { name: "MIN", params: "expr", returns: "ANY", aggregate: true },
    SqlFuncSpec { name: "MAX", params: "expr", returns: "ANY", aggregate: true },
    SqlFuncSpec { name: "COALESCE", params: "val1, val2, ...", returns: "ANY", aggregate: false },
    SqlFuncSpec { name: "NULLIF", params: "a, b", returns: "ANY", aggregate: false },
    SqlFuncSpec { name: "CAST", params: "expr AS type", returns: "TYPE", aggregate: false },
    SqlFuncSpec { name: "CONCAT", params: "s1, s2, ...", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "CONCAT_WS", params: "sep, s1, s2", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "SUBSTRING", params: "str, pos, len", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "TRIM", params: "str", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "LOWER", params: "str", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "UPPER", params: "str", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "LENGTH", params: "str", returns: "INT", aggregate: false },
    SqlFuncSpec { name: "REPLACE", params: "str, from, to", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "ROUND", params: "num, digits", returns: "NUMERIC", aggregate: false },
    SqlFuncSpec { name: "ABS", params: "num", returns: "NUMERIC", aggregate: false },
    SqlFuncSpec { name: "FLOOR", params: "num", returns: "INT", aggregate: false },
    SqlFuncSpec { name: "CEIL", params: "num", returns: "INT", aggregate: false },
    SqlFuncSpec { name: "NOW", params: "", returns: "DATETIME", aggregate: false },
    SqlFuncSpec { name: "ROW_NUMBER", params: "", returns: "BIGINT", aggregate: false },
    SqlFuncSpec { name: "RANK", params: "", returns: "BIGINT", aggregate: false },
    SqlFuncSpec { name: "DENSE_RANK", params: "", returns: "BIGINT", aggregate: false },
    SqlFuncSpec { name: "LAG", params: "expr, offset", returns: "ANY", aggregate: false },
    SqlFuncSpec { name: "LEAD", params: "expr, offset", returns: "ANY", aggregate: false },
];

const MYSQL_EXTRA_FUNCTIONS: &[SqlFuncSpec] = &[
    SqlFuncSpec { name: "IFNULL", params: "expr, fallback", returns: "ANY", aggregate: false },
    SqlFuncSpec { name: "IF", params: "cond, then_val, else_val", returns: "ANY", aggregate: false },
    SqlFuncSpec { name: "GROUP_CONCAT", params: "expr", returns: "TEXT", aggregate: true },
    SqlFuncSpec { name: "DATE_FORMAT", params: "date, '%Y-%m-%d'", returns: "VARCHAR", aggregate: false },
    SqlFuncSpec { name: "DATE_SUB", params: "date, INTERVAL 1 DAY", returns: "DATETIME", aggregate: false },
    SqlFuncSpec { name: "DATE_ADD", params: "date, INTERVAL 1 DAY", returns: "DATETIME", aggregate: false },
    SqlFuncSpec { name: "UNIX_TIMESTAMP", params: "date", returns: "BIGINT", aggregate: false },
    SqlFuncSpec { name: "FROM_UNIXTIME", params: "ts", returns: "DATETIME", aggregate: false },
    SqlFuncSpec { name: "JSON_EXTRACT", params: "json_doc, '$.path'", returns: "JSON", aggregate: false },
    SqlFuncSpec { name: "JSON_UNQUOTE", params: "json_val", returns: "VARCHAR", aggregate: false },
];

const PG_EXTRA_FUNCTIONS: &[SqlFuncSpec] = &[
    SqlFuncSpec { name: "STRING_AGG", params: "expr, delim", returns: "TEXT", aggregate: true },
    SqlFuncSpec { name: "ARRAY_AGG", params: "expr", returns: "ARRAY", aggregate: true },
    SqlFuncSpec { name: "DATE_TRUNC", params: "'day', ts", returns: "TIMESTAMP", aggregate: false },
    SqlFuncSpec { name: "TO_CHAR", params: "val, fmt", returns: "TEXT", aggregate: false },
    SqlFuncSpec { name: "JSONB_EXTRACT_PATH_TEXT", params: "doc, key", returns: "TEXT", aggregate: false },
];

fn functions_for_driver(driver: DbDriver) -> impl Iterator<Item = &'static SqlFuncSpec> {
    let extra: &'static [SqlFuncSpec] = match driver {
        DbDriver::Mysql => MYSQL_EXTRA_FUNCTIONS,
        DbDriver::Postgres => PG_EXTRA_FUNCTIONS,
        _ => &[],
    };
    COMMON_FUNCTIONS.iter().chain(extra.iter())
}

fn statement_starters(driver: DbDriver) -> &'static [&'static str] {
    match driver {
        DbDriver::Mysql => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "REPLACE INTO",
            "SHOW TABLES",
            "SHOW DATABASES",
            "SHOW CREATE TABLE",
            "DESCRIBE",
            "EXPLAIN",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "USE",
        ],
        DbDriver::Postgres => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "EXPLAIN ANALYZE",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "BEGIN",
            "COMMIT",
            "ROLLBACK",
        ],
        DbDriver::Clickhouse => &[
            "SELECT",
            "INSERT INTO",
            "WITH",
            "SHOW TABLES",
            "SHOW DATABASES",
            "DESCRIBE TABLE",
            "EXPLAIN",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
            "OPTIMIZE TABLE",
        ],
        _ => &[
            "SELECT",
            "INSERT INTO",
            "UPDATE",
            "DELETE FROM",
            "WITH",
            "EXPLAIN",
            "CREATE TABLE",
            "ALTER TABLE",
            "DROP TABLE",
        ],
    }
}

fn is_clause_word(upper: &str) -> bool {
    matches!(
        upper,
        "SELECT"
            | "FROM"
            | "WHERE"
            | "GROUP"
            | "ORDER"
            | "HAVING"
            | "LIMIT"
            | "OFFSET"
            | "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "JOIN"
            | "INNER"
            | "LEFT"
            | "RIGHT"
            | "FULL"
            | "CROSS"
            | "NATURAL"
            | "OUTER"
            | "ON"
            | "USING"
            | "SET"
            | "VALUES"
            | "RETURNING"
            | "INTO"
            | "WINDOW"
            | "FETCH"
            | "FOR"
            | "LATERAL"
            | "AS"
            | "WITH"
            | "UPDATE"
            | "DELETE"
            | "INSERT"
            | "REPLACE"
            | "AND"
            | "OR"
            | "NOT"
            | "WHEN"
            | "THEN"
            | "ELSE"
            | "END"
            | "CASE"
            | "BY"
            | "ASC"
            | "DESC"
            | "IS"
            | "IN"
            | "LIKE"
            | "ILIKE"
            | "BETWEEN"
            | "EXISTS"
            | "NULL"
            | "STRAIGHT_JOIN"
    )
}

fn is_reserved_word(upper: &str) -> bool {
    is_clause_word(upper)
        || matches!(
            upper,
            "ALL"
                | "ANY"
                | "CHECK"
                | "COLLATE"
                | "COLUMN"
                | "CONSTRAINT"
                | "CREATE"
                | "CURRENT_DATE"
                | "CURRENT_TIME"
                | "CURRENT_TIMESTAMP"
                | "DEFAULT"
                | "DISTINCT"
                | "DROP"
                | "FALSE"
                | "FOREIGN"
                | "GRANT"
                | "PRIMARY"
                | "REFERENCES"
                | "TABLE"
                | "TO"
                | "TRUE"
                | "UNIQUE"
                | "KEY"
                | "INDEX"
                | "DATABASE"
                | "SCHEMA"
                | "SHOW"
                | "USE"
                | "EXPLAIN"
                | "DESCRIBE"
        )
}

fn is_table_intro(upper: &str) -> bool {
    matches!(
        upper,
        "FROM" | "JOIN" | "STRAIGHT_JOIN" | "UPDATE" | "INTO" | "TABLE" | "TRUNCATE" | "DESCRIBE"
    )
}

fn quote_ident_if_needed(name: &str, driver: DbDriver) -> String {
    let is_plain = !name.is_empty()
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'));
    if is_plain && !is_reserved_word(&name.to_ascii_uppercase()) {
        return name.to_owned();
    }
    match driver {
        DbDriver::Mysql => format!("`{}`", name.replace('`', "``")),
        DbDriver::SqlServer => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

fn names_eq(driver: DbDriver, a: &str, b: &str) -> bool {
    if driver == DbDriver::Clickhouse {
        a == b
    } else {
        a.eq_ignore_ascii_case(b)
    }
}

// -----------------------------------------------------------------------------
// Lexer
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokKind {
    Word,
    Quoted,
    String,
    Number,
    Punct,
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokKind,
    from: usize,
    to: usize,
    text: String,
    upper: String,
}

impl Token {
    fn ident_name(&self) -> String {
        match self.kind {
            TokKind::Quoted => {
                let s = self.text.as_str();
                if s.len() >= 2 {
                    let first = s.as_bytes()[0];
                    let last = s.as_bytes()[s.len() - 1];
                    if (first == b'`' && last == b'`')
                        || (first == b'"' && last == b'"')
                        || (first == b'[' && last == b']')
                    {
                        let inner = &s[1..s.len() - 1];
                        return match first {
                            b'`' => inner.replace("``", "`"),
                            b'"' => inner.replace("\"\"", "\""),
                            b'[' => inner.replace("]]", "]"),
                            _ => inner.to_owned(),
                        };
                    }
                }
                self.text.clone()
            }
            _ => self.text.clone(),
        }
    }

    fn is_ident(&self) -> bool {
        self.kind == TokKind::Quoted || (self.kind == TokKind::Word && !is_clause_word(&self.upper))
    }

    fn is_name(&self) -> bool {
        matches!(self.kind, TokKind::Word | TokKind::Quoted)
    }

    fn is_punct(&self, ch: &str) -> bool {
        self.kind == TokKind::Punct && self.text == ch
    }

    fn is_word(&self, upper: &str) -> bool {
        self.kind == TokKind::Word && self.upper == upper
    }
}

struct Lexed {
    tokens: Vec<Token>,
    /// Byte spans of comments & string literals (used for `in_literal_or_comment`).
    ignored_spans: Vec<Range<usize>>,
    unclosed_string: Option<Range<usize>>,
    unclosed_comment: Option<Range<usize>>,
}

fn lex_sql_tokens(text: &str, driver: DbDriver) -> Lexed {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();
    let mut ignored_spans = Vec::new();
    let mut unclosed_string = None;
    let mut unclosed_comment = None;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Line comment `--` or MySQL `#`
        if (b == b'-' && i + 1 < len && bytes[i + 1] == b'-')
            || (b == b'#' && driver == DbDriver::Mysql)
        {
            let start = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            ignored_spans.push(start..i);
            continue;
        }
        // Block comment `/* ... */`
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            let mut closed = false;
            while i + 1 < len {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                i = len;
                unclosed_comment = Some(start..len);
            }
            ignored_spans.push(start..i);
            continue;
        }
        // Single-quoted string literal
        if b == b'\'' {
            let start = i;
            i += 1;
            let mut closed = false;
            while i < len {
                if bytes[i] == b'\\' && matches!(driver, DbDriver::Mysql | DbDriver::Clickhouse) && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                unclosed_string = Some(start..len);
            }
            ignored_spans.push(start..i);
            tokens.push(Token {
                kind: TokKind::String,
                from: start,
                to: i,
                text: text[start..i].to_owned(),
                upper: String::new(),
            });
            continue;
        }
        // Quoted identifier: `...`, "...", [...]
        if b == b'`' || b == b'"' || (b == b'[' && driver == DbDriver::SqlServer) {
            let close = if b == b'[' { b']' } else { b };
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == close {
                    i += 1;
                    if i < len && bytes[i] == close {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            let raw = text[start..i].to_owned();
            let upper = raw.to_ascii_uppercase();
            tokens.push(Token {
                kind: TokKind::Quoted,
                from: start,
                to: i,
                text: raw,
                upper,
            });
            continue;
        }
        // Number literal
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.') {
                i += 1;
            }
            let raw = text[start..i].to_owned();
            tokens.push(Token {
                kind: TokKind::Number,
                from: start,
                to: i,
                text: raw,
                upper: String::new(),
            });
            continue;
        }
        // Identifier / keyword (ASCII or UTF-8 letter / `_` / `$`)
        let ch = text[i..].chars().next().unwrap_or(' ');
        if ch.is_alphabetic() || ch == '_' || ch == '$' {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let next_ch = text[i..].chars().next().unwrap_or(' ');
                if next_ch.is_alphanumeric() || next_ch == '_' || next_ch == '$' {
                    i += next_ch.len_utf8();
                } else {
                    break;
                }
            }
            let raw = text[start..i].to_owned();
            let upper = raw.to_ascii_uppercase();
            tokens.push(Token {
                kind: TokKind::Word,
                from: start,
                to: i,
                text: raw,
                upper,
            });
            continue;
        }
        // Punctuation / operator
        let start = i;
        let ch_len = ch.len_utf8();
        i += ch_len;
        let raw = text[start..i].to_owned();
        tokens.push(Token {
            kind: TokKind::Punct,
            from: start,
            to: i,
            text: raw,
            upper: String::new(),
        });
    }

    Lexed {
        tokens,
        ignored_spans,
        unclosed_string,
        unclosed_comment,
    }
}

fn pos_in_ignored_span(lexed: &Lexed, pos: usize) -> bool {
    lexed
        .ignored_spans
        .iter()
        .any(|span| pos > span.start && pos < span.end)
        || lexed
            .unclosed_string
            .as_ref()
            .is_some_and(|span| pos > span.start && pos <= span.end)
        || lexed
            .unclosed_comment
            .as_ref()
            .is_some_and(|span| pos > span.start && pos <= span.end)
}

// -----------------------------------------------------------------------------
// Caret Context & Query Scope Analysis
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Clause {
    Select,
    From,
    Where,
    Group,
    Order,
    Having,
    Limit,
    Set,
    Values,
    On,
    Returning,
    Other,
}

fn clause_from_word(upper: &str) -> Option<Clause> {
    match upper {
        "SELECT" => Some(Clause::Select),
        "FROM" | "JOIN" | "STRAIGHT_JOIN" => Some(Clause::From),
        "WHERE" => Some(Clause::Where),
        "GROUP" => Some(Clause::Group),
        "ORDER" => Some(Clause::Order),
        "HAVING" => Some(Clause::Having),
        "LIMIT" | "OFFSET" => Some(Clause::Limit),
        "SET" => Some(Clause::Set),
        "VALUES" => Some(Clause::Values),
        "ON" | "USING" => Some(Clause::On),
        "RETURNING" => Some(Clause::Returning),
        "WINDOW" => Some(Clause::Other),
        _ => None,
    }
}

#[derive(Debug, Clone)]
struct TableRef {
    schema: Option<String>,
    name: String,
    alias: Option<String>,
    is_cte: bool,
    cte_columns: Option<Vec<String>>,
    from_offset: usize,
    end_token: usize,
    depth: usize,
    via_join: bool,
}

impl TableRef {
    fn ref_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.name)
    }
}

#[derive(Debug, Clone)]
struct CteDef {
    name: String,
    columns: Option<Vec<String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaretContext {
    None,
    Statement,
    Table { join: bool },
    AfterTable { ref_idx: usize },
    JoinCondition { ref_idx: usize },
    InsertColumns { ref_idx: usize },
    Column { clause: Clause },
}

struct Parens {
    close: HashMap<usize, usize>,
    parent: Vec<isize>,
}

impl Parens {
    fn build(tokens: &[Token]) -> Self {
        let mut stack: Vec<usize> = Vec::new();
        let mut close = HashMap::new();
        let mut parent = Vec::with_capacity(tokens.len());
        for (i, tok) in tokens.iter().enumerate() {
            let p = stack.last().copied().map_or(-1, |idx| idx as isize);
            if tok.is_punct("(") {
                stack.push(i);
                parent.push(p);
            } else if tok.is_punct(")") {
                if let Some(open) = stack.pop() {
                    close.insert(open, i);
                }
                let next_p = stack.last().copied().map_or(-1, |idx| idx as isize);
                parent.push(next_p);
            } else {
                parent.push(p);
            }
        }
        for open in stack {
            close.insert(open, tokens.len());
        }
        Self { close, parent }
    }
}

struct Analysis {
    context: CaretContext,
    qualifier: Vec<String>,
    replace_range: Range<usize>,
    prefix_text: String,
    refs: Vec<TableRef>,
    ctes: Vec<CteDef>,
    verb: String,
    lower_keywords: bool,
    previous_upper: Option<String>,
}

fn word_start_before(text: &str, pos: usize) -> usize {
    let clamped = text.floor_char_boundary(pos.min(text.len()));
    let mut start = clamped;
    for (idx, ch) in text[..clamped].char_indices().rev() {
        if ch.is_alphanumeric() || ch == '_' || ch == '$' {
            start = idx;
        } else {
            break;
        }
    }
    start
}

fn statement_token_range(tokens: &[Token], pos: usize) -> (usize, usize) {
    let mut start = 0;
    for (i, tok) in tokens.iter().enumerate() {
        if tok.is_punct(";") {
            if tok.to > pos {
                return (start, i);
            }
            start = i + 1;
        }
    }
    (start, tokens.len())
}

fn parse_ctes(st: &[Token], parens: &Parens) -> Vec<CteDef> {
    let mut ctes = Vec::new();
    let Some(first) = st.first() else {
        return ctes;
    };
    if !first.is_word("WITH") {
        return ctes;
    }
    let mut i = 1;
    if st.get(i).is_some_and(|t| t.is_word("RECURSIVE")) {
        i += 1;
    }
    while i < st.len() {
        let Some(name_tok) = st.get(i) else {
            break;
        };
        if !name_tok.is_ident() {
            break;
        }
        let name = name_tok.ident_name();
        i += 1;
        let mut explicit_cols = None;
        if st.get(i).is_some_and(|t| t.is_punct("(")) {
            let close = *parens.close.get(&i).unwrap_or(&st.len());
            let cols: Vec<String> = st[i + 1..close.min(st.len())]
                .iter()
                .filter(|t| t.is_ident())
                .map(Token::ident_name)
                .collect();
            if !cols.is_empty() {
                explicit_cols = Some(cols);
            }
            i = (close + 1).min(st.len());
        }
        if !st.get(i).is_some_and(|t| t.is_word("AS")) {
            break;
        }
        i += 1;
        // Skip optional `MATERIALIZED` / `NOT MATERIALIZED`
        if st.get(i).is_some_and(|t| t.is_word("NOT")) {
            i += 1;
        }
        if st.get(i).is_some_and(|t| t.is_word("MATERIALIZED")) {
            i += 1;
        }
        if st.get(i).is_some_and(|t| t.is_punct("(")) {
            let close = *parens.close.get(&i).unwrap_or(&st.len());
            if explicit_cols.is_none() {
                explicit_cols = infer_select_output_columns(st, parens, i as isize, i + 1, close);
            }
            ctes.push(CteDef {
                name,
                columns: explicit_cols,
            });
            i = (close + 1).min(st.len());
        } else {
            break;
        }
        if st.get(i).is_some_and(|t| t.is_punct(",")) {
            i += 1;
        } else {
            break;
        }
    }
    ctes
}

fn infer_select_output_columns(
    st: &[Token],
    parens: &Parens,
    group: isize,
    start: usize,
    end: usize,
) -> Option<Vec<String>> {
    let mut sel_idx = None;
    let mut from_idx = end;
    for i in start..end.min(st.len()) {
        if parens.parent[i] != group {
            continue;
        }
        if sel_idx.is_none() && st[i].is_word("SELECT") {
            sel_idx = Some(i + 1);
        } else if sel_idx.is_some()
            && (st[i].is_word("FROM") || st[i].is_word("WHERE") || st[i].is_word("UNION"))
        {
            from_idx = i;
            break;
        }
    }
    let proj_start = sel_idx?;
    let mut cols = Vec::new();
    let mut item_start = proj_start;
    for i in proj_start..=from_idx.min(st.len()) {
        let at_boundary =
            i == from_idx || (i < st.len() && parens.parent[i] == group && st[i].is_punct(","));
        if !at_boundary {
            continue;
        }
        // The last identifier token in the projection item is either its alias or column name.
        if item_start < i
            && let Some(last) = st[item_start..i].last()
            && last.is_ident()
        {
            cols.push(last.ident_name());
        }
        item_start = i + 1;
    }
    (!cols.is_empty()).then_some(cols)
}

fn block_range(st: &[Token], parens: &Parens, group: isize, nb: usize) -> (usize, usize) {
    let (a, b) = if group < 0 {
        (0, st.len())
    } else {
        let open = group as usize;
        let close = *parens.close.get(&open).unwrap_or(&st.len());
        (open + 1, close.min(st.len()))
    };
    // Narrow to the UNION / INTERSECT / EXCEPT branch containing `nb`.
    let mut branch_a = a;
    for i in a..b {
        if parens.parent[i] == group
            && (st[i].is_word("UNION") || st[i].is_word("INTERSECT") || st[i].is_word("EXCEPT"))
        {
            if i >= nb {
                return (branch_a, i);
            }
            branch_a = i + 1;
        }
    }
    (branch_a, b)
}

fn parse_table_refs(
    st: &[Token],
    parens: &Parens,
    group: isize,
    range: Range<usize>,
    ctes: &[CteDef],
    depth: usize,
    driver: DbDriver,
) -> Vec<TableRef> {
    let mut refs = Vec::new();
    let mut i = range.start;
    let end = range.end.min(st.len());

    while i < end {
        if parens.parent[i] != group {
            i += 1;
            continue;
        }
        let tok = &st[i];
        let intro = tok.kind == TokKind::Word && is_table_intro(&tok.upper);
        let via_join = tok.is_word("JOIN") || tok.is_word("STRAIGHT_JOIN");
        if !intro {
            i += 1;
            continue;
        }
        i += 1;
        if st.get(i).is_some_and(|t| t.is_word("LATERAL") || t.is_word("ONLY")) {
            i += 1;
        }

        // Loop to capture comma-separated FROM items (`FROM a t1, b t2`).
        let mut first_item = true;
        while i < end {
            if !first_item {
                if st.get(i).is_some_and(|t| parens.parent[i] == group && t.is_punct(",")) {
                    i += 1;
                } else {
                    break;
                }
            }
            let item_via_join = first_item && via_join;
            first_item = false;

            if i >= end || parens.parent[i] != group {
                break;
            }
            // Derived table: `(SELECT ...) [AS] alias`
            if st[i].is_punct("(") {
                let close = *parens.close.get(&i).unwrap_or(&end);
                let derived_cols = infer_select_output_columns(st, parens, i as isize, i + 1, close);
                let mut cursor = (close + 1).min(end);
                let alias = consume_optional_alias(st, &mut cursor, end);
                if let Some(alias_name) = alias {
                    refs.push(TableRef {
                        schema: None,
                        name: alias_name.clone(),
                        alias: Some(alias_name),
                        is_cte: true,
                        cte_columns: derived_cols,
                        from_offset: st[i].from,
                        end_token: cursor.saturating_sub(1),
                        depth,
                        via_join: item_via_join,
                    });
                }
                i = cursor;
                continue;
            }

            if !st[i].is_ident() {
                break;
            }

            // Read `schema.table` or `table`
            let mut parts = vec![(st[i].ident_name(), st[i].from, i)];
            i += 1;
            while i + 1 < end && st[i].is_punct(".") && st[i + 1].is_name() {
                parts.push((st[i + 1].ident_name(), st[i + 1].from, i + 1));
                i += 2;
            }
            let (name, from_offset, last_name_tok) = parts.pop().expect("non-empty");
            let schema = parts.pop().map(|(s, _, _)| s);
            let mut end_tok = last_name_tok;
            let mut alias = None;
            let mut cursor = i;
            if let Some(a_name) = consume_optional_alias(st, &mut cursor, end) {
                alias = Some(a_name);
                end_tok = cursor.saturating_sub(1);
                i = cursor;
            }

            let matched_cte = if schema.is_none() {
                ctes.iter().find(|c| names_eq(driver, &c.name, &name))
            } else {
                None
            };
            refs.push(TableRef {
                schema,
                name,
                alias,
                is_cte: matched_cte.is_some(),
                cte_columns: matched_cte.and_then(|c| c.columns.clone()),
                from_offset,
                end_token: end_tok,
                depth,
                via_join: item_via_join,
            });
        }
    }

    refs
}

fn consume_optional_alias(st: &[Token], cursor: &mut usize, end: usize) -> Option<String> {
    let idx = *cursor;
    if idx >= end {
        return None;
    }
    if st[idx].is_word("AS") {
        if idx + 1 < end && st[idx + 1].is_ident() {
            let name = st[idx + 1].ident_name();
            *cursor = idx + 2;
            return Some(name);
        }
        return None;
    }
    if st[idx].is_ident() {
        let name = st[idx].ident_name();
        *cursor = idx + 1;
        return Some(name);
    }
    None
}

fn clause_at(st: &[Token], parens: &Parens, block: isize, nb: usize) -> Clause {
    let mut clause = Clause::Other;
    for i in 0..nb.min(st.len()) {
        if parens.parent[i] != block {
            continue;
        }
        if st[i].kind == TokKind::Word
            && let Some(c) = clause_from_word(&st[i].upper)
        {
            clause = c;
        }
    }
    clause
}

fn analyze_sql_caret(text: &str, pos: usize, driver: DbDriver) -> Analysis {
    let lexed = lex_sql_tokens(text, driver);
    analyze_sql_caret_lexed(text, pos, driver, &lexed)
}

fn analyze_sql_caret_lexed(text: &str, pos: usize, driver: DbDriver, lexed: &Lexed) -> Analysis {
    let clamped = text.floor_char_boundary(pos.min(text.len()));
    let word_start = word_start_before(text, clamped);
    let prefix_text = text[word_start..clamped].to_owned();
    let replace_range = word_start..clamped;

    let (stmt_a, stmt_b) = statement_token_range(&lexed.tokens, word_start);
    let st = &lexed.tokens[stmt_a..stmt_b];
    let parens = Parens::build(st);
    let ctes = parse_ctes(st, &parens);

    let verb = st
        .first()
        .filter(|t| t.kind == TokKind::Word)
        .map(|t| t.upper.clone())
        .unwrap_or_default();
    let lower_keywords = st
        .iter()
        .find(|t| t.kind == TokKind::Word && is_clause_word(&t.upper))
        .is_some_and(|t| t.text.chars().all(|c| !c.is_ascii_uppercase()));

    let mut nb = 0;
    while nb < st.len() && st[nb].to <= word_start {
        nb += 1;
    }

    // Open parentheses around the caret, innermost last.
    let mut open_parens = Vec::new();
    for (i, tok) in st[..nb].iter().enumerate() {
        if tok.is_punct("(") {
            open_parens.push(i);
        } else if tok.is_punct(")") {
            open_parens.pop();
        }
    }
    let mut blocks: Vec<isize> = open_parens
        .iter()
        .rev()
        .copied()
        .filter(|&p| {
            st.get(p + 1)
                .is_some_and(|t| t.is_word("SELECT") || t.is_word("WITH"))
        })
        .map(|p| p as isize)
        .collect();
    blocks.push(-1);
    let active_block = blocks[0];

    let mut refs = Vec::new();
    for (depth, &grp) in blocks.iter().enumerate() {
        let caret_tok = if depth == 0 {
            nb
        } else {
            blocks[depth - 1] as usize
        };
        let (ra, rb) = block_range(st, &parens, grp, caret_tok);
        refs.extend(parse_table_refs(
            st,
            &parens,
            grp,
            ra..rb,
            &ctes,
            depth,
            driver,
        ));
    }

    // Qualifier chain directly before the prefix (`a.b.prefix`).
    let mut qualifier = Vec::new();
    let mut k = nb as isize - 1;
    while k >= 1
        && st[k as usize].is_punct(".")
        && st[(k - 1) as usize].is_name()
        && st[k as usize].to
            == if (k as usize) + 1 < nb {
                st[(k as usize) + 1].from
            } else {
                word_start
            }
    {
        qualifier.insert(0, st[(k - 1) as usize].ident_name());
        k -= 2;
    }

    let prev_tok = (k >= 0).then(|| &st[k as usize]);
    let prev_idx = (k >= 0).then_some(k as usize);
    let previous_upper = prev_tok.map(|t| {
        if t.kind == TokKind::Word {
            t.upper.clone()
        } else {
            t.text.clone()
        }
    });
    let clause = clause_at(st, &parens, active_block, nb);

    let context = if pos_in_ignored_span(lexed, clamped) {
        CaretContext::None
    } else if let Some(p) = prev_tok {
        let pi = prev_idx.expect("prev idx");
        if p.kind == TokKind::Word
            && is_table_intro(&p.upper)
            && !(p.upper == "TABLE" && verb != "TABLE")
        {
            CaretContext::Table {
                join: p.upper == "JOIN" || p.upper == "STRAIGHT_JOIN",
            }
        } else if p.is_punct(",") && clause == Clause::From && parens.parent[pi] == active_block {
            CaretContext::Table { join: false }
        } else if p.is_word("AS") {
            CaretContext::None
        } else if let Some(ref_idx) = refs
            .iter()
            .position(|r| r.depth == 0 && r.end_token == pi)
            .filter(|_| qualifier.is_empty() && matches!(clause, Clause::From | Clause::Other))
        {
            CaretContext::AfterTable { ref_idx }
        } else if p.is_word("ON")
            || (clause == Clause::On && (p.is_word("AND") || p.is_word("OR")))
        {
            if let Some(ref_idx) = refs
                .iter()
                .enumerate()
                .rev()
                .find(|(_, r)| r.depth == 0 && r.from_offset < p.from)
                .map(|(idx, _)| idx)
            {
                CaretContext::JoinCondition { ref_idx }
            } else {
                CaretContext::Column { clause: Clause::On }
            }
        } else if let Some(open_p) = open_parens.last().copied()
            && (p.is_punct("(") || p.is_punct(","))
            && let Some(ref_idx) = refs.iter().position(|r| {
                r.depth == 0
                    && verb == "INSERT"
                    && open_p > 0
                    && r.end_token == open_p - 1
            })
        {
            CaretContext::InsertColumns { ref_idx }
        } else {
            CaretContext::Column { clause }
        }
    } else if !qualifier.is_empty() {
        CaretContext::Column {
            clause: Clause::Other,
        }
    } else {
        CaretContext::Statement
    };

    Analysis {
        context,
        qualifier,
        replace_range,
        prefix_text,
        refs,
        ctes,
        verb,
        lower_keywords,
        previous_upper,
    }
}

// -----------------------------------------------------------------------------
// Context-Aware SQL Completion
// -----------------------------------------------------------------------------

fn find_table<'a>(
    model: &'a CompletionModel,
    schema: Option<&str>,
    name: &str,
    driver: DbDriver,
) -> Option<&'a CompletionTable> {
    if let Some(sc) = schema {
        return model
            .tables
            .iter()
            .find(|t| names_eq(driver, &t.schema, sc) && names_eq(driver, &t.name, name));
    }
    model
        .tables
        .iter()
        .find(|t| {
            !model.default_schema.is_empty()
                && names_eq(driver, &t.schema, &model.default_schema)
                && names_eq(driver, &t.name, name)
        })
        .or_else(|| {
            model
                .tables
                .iter()
                .find(|t| names_eq(driver, &t.name, name))
        })
}

fn suggest_alias(table_name: &str, taken: &HashSet<String>) -> String {
    let mut base = String::new();
    for seg in table_name.split(['_', '-', '.', ' ']).filter(|s| !s.is_empty()) {
        if let Some(ch) = seg.chars().next()
            && ch.is_ascii_alphabetic()
        {
            base.push(ch.to_ascii_lowercase());
        }
    }
    if base.is_empty() || is_reserved_word(&base.to_ascii_uppercase()) {
        base = "t".to_owned();
    }
    let mut cand = base.clone();
    let mut n = 1usize;
    while taken.contains(&cand.to_ascii_lowercase()) {
        cand = format!("{base}{n}");
        n += 1;
    }
    cand
}

const COMPLETION_TABLE_MAX_COLS: usize = 10;
const COMPLETION_DOC_LINE_COLS: usize = 56;
const HOVER_TABLE_MAX_COLS: usize = 32;
const HOVER_DOC_LINE_COLS: usize = 66;

fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    let wide = matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x3FFFF
    );
    if wide { 2 } else { 1 }
}

fn display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

fn truncate_display_width(s: &str, max_cols: usize) -> String {
    if display_width(s) <= max_cols {
        return s.to_owned();
    }
    if max_cols <= 1 {
        return "…".to_owned();
    }
    let budget = max_cols - 1;
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = char_display_width(ch);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn collapse_inline_comment(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_table_markdown_with_limits(
    t: &CompletionTable,
    max_cols: usize,
    line_cols: usize,
    is_completion_card: bool,
) -> String {
    let kind = match t.kind {
        DbTableKind::View => "VIEW",
        DbTableKind::MaterializedView => "MATERIALIZED VIEW",
        DbTableKind::Table => "TABLE",
    };
    let full_name = if t.schema.is_empty() {
        t.name.clone()
    } else {
        format!("{}.{}", t.schema, t.name)
    };
    let mut out = format!("**{kind}** `{full_name}` · {} 列\n\n", t.columns.len());
    if t.columns.is_empty() {
        out.push_str("*暂无已加载字段信息*");
        return out;
    }

    let shown: Vec<&CompletionColumn> = t.columns.iter().take(max_cols).collect();
    let name_pad = shown
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(8)
        .clamp(8, 20);
    let type_pad = shown
        .iter()
        .map(|c| c.data_type.chars().count())
        .max()
        .unwrap_or(8)
        .clamp(8, 14);

    out.push_str("```sql\n");
    for col in &shown {
        let mut line = format!("{:<name_pad$} {:<type_pad$}", col.name, col.data_type);
        if col.primary_key {
            line.push_str(" PK");
        }
        if !col.nullable && display_width(&line) + 9 <= line_cols {
            line.push_str(" NOT NULL");
        }
        if let Some(raw_comment) = col.comment.as_deref() {
            let clean = collapse_inline_comment(raw_comment);
            if !clean.is_empty() {
                let used = display_width(&line);
                if used + 8 <= line_cols {
                    let rem = line_cols - used - 4;
                    line.push_str(" -- ");
                    line.push_str(&truncate_display_width(&clean, rem));
                }
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.push_str("```");

    if t.columns.len() > shown.len() {
        let remaining = t.columns.len() - shown.len();
        if is_completion_card {
            out.push_str(&format!("\n\n*… 还有 {remaining} 列（悬停表名查看全部）*"));
        } else {
            out.push_str(&format!("\n\n*… 还有 {remaining} 列（共 {} 列）*", t.columns.len()));
        }
    }
    out
}

fn format_table_completion_markdown(t: &CompletionTable) -> String {
    format_table_markdown_with_limits(
        t,
        COMPLETION_TABLE_MAX_COLS,
        COMPLETION_DOC_LINE_COLS,
        true,
    )
}

fn format_table_hover_markdown(t: &CompletionTable) -> String {
    format_table_markdown_with_limits(t, HOVER_TABLE_MAX_COLS, HOVER_DOC_LINE_COLS, false)
}

fn format_column_markdown(owner: &str, col: &CompletionColumn) -> String {
    let nn = if col.nullable { "NULL" } else { "NOT NULL" };
    let pk = if col.primary_key { " PRIMARY KEY" } else { "" };
    let mut out = format!(
        "**COLUMN** `{owner}.{}`\n\n```sql\n{} {} {nn}{pk}\n```",
        col.name, col.name, col.data_type
    );
    if let Some(comment) = col.comment.as_deref() {
        let clean = collapse_inline_comment(comment);
        if !clean.is_empty() {
            out.push_str(&format!("\n\n{clean}"));
        }
    }
    out
}

fn column_candidate(
    owner: &str,
    col: &CompletionColumn,
    insert_text: String,
    boost: i32,
) -> SqlCandidate {
    let pk = if col.primary_key { " PK" } else { "" };
    let nn = if col.nullable { "" } else { " NOT NULL" };
    let cmt = col
        .comment
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .map(|c| format!(" · {}", c.trim()))
        .unwrap_or_default();
    SqlCandidate {
        label: col.name.clone(),
        insert_text,
        kind: SqlCandidateKind::Column,
        detail: Some(format!("{owner} · {}{pk}{nn}{cmt}", col.data_type)),
        doc_markdown: Some(format_column_markdown(owner, col)),
        boost,
    }
}

fn table_candidate(
    t: &CompletionTable,
    default_schema: &str,
    driver: DbDriver,
    qualified_insert: bool,
    boost: i32,
) -> SqlCandidate {
    let insert_text = if qualified_insert
        && !t.schema.is_empty()
        && !names_eq(driver, &t.schema, default_schema)
        && driver != DbDriver::Sqlite
    {
        format!(
            "{}.{}",
            quote_ident_if_needed(&t.schema, driver),
            quote_ident_if_needed(&t.name, driver)
        )
    } else {
        quote_ident_if_needed(&t.name, driver)
    };
    let kind = if t.kind == DbTableKind::Table {
        SqlCandidateKind::Table
    } else {
        SqlCandidateKind::View
    };
    let detail = if t.schema.is_empty() {
        format!("{} 列", t.columns.len())
    } else {
        format!("{} · {} 列", t.schema, t.columns.len())
    };
    SqlCandidate {
        label: t.name.clone(),
        insert_text,
        kind,
        detail: Some(detail),
        doc_markdown: Some(format_table_completion_markdown(t)),
        boost,
    }
}

fn fuzzy_match_rank(candidate: &str, query_lower: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let cand_lower = candidate.to_ascii_lowercase();
    if cand_lower == query_lower {
        return Some(100);
    }
    if cand_lower.starts_with(query_lower) {
        return Some(60);
    }
    if cand_lower.contains(query_lower) {
        return Some(30);
    }
    // Subsequence match (`rlm` -> `request_log_month`, `ru` -> `request_user`)
    let mut q_chars = query_lower.chars();
    let mut cur = q_chars.next()?;
    for ch in cand_lower.chars() {
        if ch == cur {
            if let Some(next) = q_chars.next() {
                cur = next;
            } else {
                return Some(10);
            }
        }
    }
    None
}

/// Computes OpenIDEA/DataGrip-style context-aware SQL completions at UTF-8 byte `offset`.
pub fn sql_completions(
    text: &str,
    offset: usize,
    driver: DbDriver,
    model: Option<&CompletionModel>,
) -> SqlCompletionResult {
    let a = analyze_sql_caret(text, offset, driver);
    let replace_range = a.replace_range.clone();
    let query = a.prefix_text.clone();
    if a.context == CaretContext::None {
        return SqlCompletionResult {
            replace_range,
            query,
            items: Vec::new(),
        };
    }

    let typed_lower = a.prefix_text.chars().any(|c| c.is_ascii_lowercase())
        && !a.prefix_text.chars().any(|c| c.is_ascii_uppercase());
    let typed_upper = a.prefix_text.chars().any(|c| c.is_ascii_uppercase())
        && !a.prefix_text.chars().any(|c| c.is_ascii_lowercase());
    let lower_kw = typed_lower || (!typed_upper && a.lower_keywords);
    let kw_case = |k: &str| {
        if lower_kw {
            k.to_ascii_lowercase()
        } else {
            k.to_owned()
        }
    };

    let mut raw: Vec<SqlCandidate> = Vec::new();
    let default_schema = model.map(|m| m.default_schema.as_str()).unwrap_or("");

    let push_keywords = |out: &mut Vec<SqlCandidate>, list: &[&str], boost: i32| {
        for &kw in list {
            let label = kw_case(kw);
            out.push(SqlCandidate {
                insert_text: label.clone(),
                label,
                kind: SqlCandidateKind::Keyword,
                detail: Some("SQL 关键字".to_owned()),
                doc_markdown: None,
                boost,
            });
        }
    };

    // 1. Qualified completion: `alias.col`, `table.col`, `schema.table`, `schema.table.col`
    if !a.qualifier.is_empty() {
        if let Some(model) = model {
            if a.qualifier.len() == 1 {
                let first = &a.qualifier[0];
                if !matches!(a.context, CaretContext::Table { .. })
                    && let Some(r) = a.refs.iter().find(|r| {
                        r.alias
                            .as_deref()
                            .is_some_and(|al| names_eq(driver, al, first))
                            || (r.alias.is_none() && names_eq(driver, &r.name, first))
                    })
                {
                    if let Some(cols) = &r.cte_columns {
                        for c in cols {
                            raw.push(SqlCandidate {
                                label: c.clone(),
                                insert_text: quote_ident_if_needed(c, driver),
                                kind: SqlCandidateKind::Column,
                                detail: Some(format!("{} (CTE)", r.ref_name())),
                                doc_markdown: None,
                                boost: 55,
                            });
                        }
                    } else if let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver) {
                        for col in &t.columns {
                            raw.push(column_candidate(
                                r.ref_name(),
                                col,
                                quote_ident_if_needed(&col.name, driver),
                                60,
                            ));
                        }
                    }
                }
                if raw.is_empty() {
                    // Schema -> tables
                    for t in &model.tables {
                        if names_eq(driver, &t.schema, first) {
                            raw.push(table_candidate(t, default_schema, driver, false, 40));
                        }
                    }
                }
                if raw.is_empty()
                    && !matches!(a.context, CaretContext::Table { .. })
                    && let Some(t) = find_table(model, None, first, driver)
                {
                    // Unaliased table name -> columns
                    for col in &t.columns {
                        raw.push(column_candidate(
                            &t.name,
                            col,
                            quote_ident_if_needed(&col.name, driver),
                            55,
                        ));
                    }
                }
            } else if a.qualifier.len() >= 2 {
                let sc = &a.qualifier[a.qualifier.len() - 2];
                let tbl = &a.qualifier[a.qualifier.len() - 1];
                if let Some(t) = find_table(model, Some(sc), tbl, driver) {
                    for col in &t.columns {
                        raw.push(column_candidate(
                            &t.name,
                            col,
                            quote_ident_if_needed(&col.name, driver),
                            60,
                        ));
                    }
                }
            }
        }
    } else {
        // 2. Unqualified completion by caret context
        match a.context {
            CaretContext::None => {}
            CaretContext::Statement => {
                push_keywords(&mut raw, statement_starters(driver), 10);
            }
            CaretContext::Table { join } => {
                if join && let Some(model) = model {
                    push_join_candidates(&mut raw, &a, model, driver, &kw_case);
                }
                for cte in &a.ctes {
                    raw.push(SqlCandidate {
                        label: cte.name.clone(),
                        insert_text: quote_ident_if_needed(&cte.name, driver),
                        kind: SqlCandidateKind::Table,
                        detail: Some("CTE".to_owned()),
                        doc_markdown: None,
                        boost: 45,
                    });
                }
                if let Some(model) = model {
                    let mut schemas = Vec::new();
                    let mut seen_schemas = HashSet::new();
                    for t in &model.tables {
                        let is_local = default_schema.is_empty()
                            || names_eq(driver, &t.schema, default_schema)
                            || driver == DbDriver::Sqlite;
                        let boost = if is_local {
                            if t.kind == DbTableKind::Table { 35 } else { 32 }
                        } else {
                            8
                        };
                        raw.push(table_candidate(t, default_schema, driver, !is_local, boost));
                        if !t.schema.is_empty()
                            && seen_schemas.insert(t.schema.to_ascii_lowercase())
                        {
                            schemas.push(t.schema.clone());
                        }
                    }
                    if schemas.len() > 1 {
                        for sc in schemas {
                            raw.push(SqlCandidate {
                                label: sc.clone(),
                                insert_text: format!("{}.", quote_ident_if_needed(&sc, driver)),
                                kind: SqlCandidateKind::Schema,
                                detail: Some("数据库 / Schema".to_owned()),
                                doc_markdown: None,
                                boost: 12,
                            });
                        }
                    }
                }
            }
            CaretContext::AfterTable { ref_idx } => {
                if let Some(tref) = a.refs.get(ref_idx) {
                    if tref.alias.is_none()
                        && !tref.is_cte
                        && a.verb != "INSERT"
                        && a.verb != "REPLACE"
                    {
                        let taken: HashSet<String> = a
                            .refs
                            .iter()
                            .enumerate()
                            .filter(|(idx, _)| *idx != ref_idx)
                            .flat_map(|(_, r)| {
                                [
                                    r.ref_name().to_ascii_lowercase(),
                                    r.name.to_ascii_lowercase(),
                                ]
                            })
                            .collect();
                        let alias = suggest_alias(&tref.name, &taken);
                        raw.push(SqlCandidate {
                            insert_text: alias.clone(),
                            label: alias,
                            kind: SqlCandidateKind::Alias,
                            detail: Some(format!("{} 别名", tref.name)),
                            doc_markdown: None,
                            boost: 45,
                        });
                    }
                    if tref.via_join && let Some(model) = model {
                        push_on_condition_candidates(&mut raw, &a, ref_idx, model, driver, true, &kw_case);
                        push_keywords(&mut raw, &["ON", "USING"], 28);
                    }
                }
                match a.verb.as_str() {
                    "UPDATE" => push_keywords(&mut raw, &["SET", "AS"], 25),
                    "INSERT" | "REPLACE" => push_keywords(&mut raw, &["VALUES", "SELECT"], 25),
                    "DELETE" => push_keywords(&mut raw, &["WHERE", "AS"], 25),
                    _ => push_keywords(
                        &mut raw,
                        &[
                            "WHERE",
                            "INNER JOIN",
                            "LEFT JOIN",
                            "RIGHT JOIN",
                            "GROUP BY",
                            "ORDER BY",
                            "LIMIT",
                            "AS",
                            "UNION ALL",
                        ],
                        15,
                    ),
                }
            }
            CaretContext::JoinCondition { ref_idx } => {
                if let Some(model) = model {
                    push_on_condition_candidates(&mut raw, &a, ref_idx, model, driver, false, &kw_case);
                }
                push_column_context(&mut raw, &a, Clause::On, model, driver, &kw_case);
            }
            CaretContext::InsertColumns { ref_idx } => {
                if let Some(tref) = a.refs.get(ref_idx)
                    && let Some(model) = model
                    && let Some(t) = find_table(model, tref.schema.as_deref(), &tref.name, driver)
                {
                    let required: Vec<&str> = t
                        .columns
                        .iter()
                        .filter(|c| !c.has_default)
                        .map(|c| c.name.as_str())
                        .collect();
                    if required.len() > 1 {
                        let joined = required
                            .iter()
                            .map(|c| quote_ident_if_needed(c, driver))
                            .collect::<Vec<_>>()
                            .join(", ");
                        raw.push(SqlCandidate {
                            label: required.join(", "),
                            insert_text: joined,
                            kind: SqlCandidateKind::Columns,
                            detail: Some(format!("{} · 必填列 ({})", t.name, required.len())),
                            doc_markdown: None,
                            boost: 65,
                        });
                    }
                    for col in &t.columns {
                        raw.push(column_candidate(
                            &t.name,
                            col,
                            quote_ident_if_needed(&col.name, driver),
                            55,
                        ));
                    }
                }
            }
            CaretContext::Column { clause } => {
                push_column_context(&mut raw, &a, clause, model, driver, &kw_case);
            }
        }
    }

    // Filter & rank by query match quality + context boost.
    let q_lower = a.prefix_text.to_ascii_lowercase();
    let mut scored: Vec<(i32, i32, SqlCandidate)> = raw
        .into_iter()
        .filter_map(|cand| {
            let match_score = fuzzy_match_rank(&cand.label, &q_lower)?;
            Some((match_score, cand.boost, cand))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.label.len().cmp(&b.2.label.len()))
            .then_with(|| a.2.label.cmp(&b.2.label))
    });

    // Deduplicate by (kind, label, insert_text) while preserving top-ranked order.
    let mut seen = HashSet::new();
    let mut items = Vec::with_capacity(scored.len().min(80));
    for (_, _, cand) in scored {
        let key = (cand.kind as u8, cand.label.to_ascii_lowercase(), cand.insert_text.clone());
        if seen.insert(key) {
            items.push(cand);
            if items.len() >= 80 {
                break;
            }
        }
    }

    SqlCompletionResult {
        replace_range,
        query,
        items,
    }
}

fn push_column_context(
    out: &mut Vec<SqlCandidate>,
    a: &Analysis,
    clause: Clause,
    model: Option<&CompletionModel>,
    driver: DbDriver,
    kw_case: &impl Fn(&str) -> String,
) {
    let assigning = clause == Clause::Set
        && matches!(a.previous_upper.as_deref(), Some("SET") | Some(","));
    let inner_count = a.refs.iter().filter(|r| r.depth == 0).count();

    // Count column name frequency across inner tables to qualify ambiguous columns automatically.
    let mut col_counts: HashMap<String, usize> = HashMap::new();
    if let Some(model) = model {
        for r in a.refs.iter().filter(|r| r.depth == 0) {
            if let Some(cols) = &r.cte_columns {
                for c in cols {
                    *col_counts.entry(c.to_ascii_lowercase()).or_insert(0) += 1;
                }
            } else if let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver) {
                for c in &t.columns {
                    *col_counts.entry(c.name.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
    }

    for r in &a.refs {
        let owner = r.ref_name();
        let boost = if r.depth == 0 { 50 } else { 25 };
        if let Some(cols) = &r.cte_columns {
            for c in cols {
                let ambig = r.depth > 0
                    || col_counts.get(&c.to_ascii_lowercase()).copied().unwrap_or(0) > 1;
                let insert_text = if ambig {
                    format!(
                        "{}.{}",
                        quote_ident_if_needed(owner, driver),
                        quote_ident_if_needed(c, driver)
                    )
                } else {
                    quote_ident_if_needed(c, driver)
                };
                out.push(SqlCandidate {
                    label: c.clone(),
                    insert_text,
                    kind: SqlCandidateKind::Column,
                    detail: Some(format!("{owner} (CTE)")),
                    doc_markdown: None,
                    boost,
                });
            }
        } else if let Some(model) = model
            && let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
        {
            for col in &t.columns {
                let ambig = r.depth > 0
                    || col_counts
                        .get(&col.name.to_ascii_lowercase())
                        .copied()
                        .unwrap_or(0)
                        > 1;
                let insert_text = if ambig {
                    format!(
                        "{}.{}",
                        quote_ident_if_needed(owner, driver),
                        quote_ident_if_needed(&col.name, driver)
                    )
                } else {
                    quote_ident_if_needed(&col.name, driver)
                };
                out.push(column_candidate(owner, col, insert_text, boost));
            }
            // In SELECT list, offer quick expansion of all columns of the table in scope.
            if clause == Clause::Select && r.depth == 0 && t.columns.len() > 1 && t.columns.len() <= 24 {
                let qualify = inner_count > 1;
                let joined = t
                    .columns
                    .iter()
                    .map(|c| {
                        if qualify {
                            format!(
                                "{}.{}",
                                quote_ident_if_needed(owner, driver),
                                quote_ident_if_needed(&c.name, driver)
                            )
                        } else {
                            quote_ident_if_needed(&c.name, driver)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push(SqlCandidate {
                    label: t
                        .columns
                        .iter()
                        .map(|c| c.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", "),
                    insert_text: joined,
                    kind: SqlCandidateKind::Columns,
                    detail: Some(format!("展开 {owner} 全部 {} 列", t.columns.len())),
                    doc_markdown: None,
                    boost: 32,
                });
            }
        }
        if !assigning {
            out.push(SqlCandidate {
                label: owner.to_owned(),
                insert_text: quote_ident_if_needed(owner, driver),
                kind: SqlCandidateKind::Alias,
                detail: Some(format!("表引用 ({})", r.name)),
                doc_markdown: None,
                boost: 36,
            });
        }
    }

    if assigning {
        return;
    }

    // No FROM table yet (e.g. `SELECT user|` before writing `FROM`): still offer local schema
    // tables and columns once the user starts typing so completion never feels blank.
    if inner_count == 0
        && let Some(model) = model
        && !a.prefix_text.is_empty()
    {
        let mut added_cols = 0usize;
        for t in &model.tables {
            let local = model.default_schema.is_empty()
                || names_eq(driver, &t.schema, &model.default_schema)
                || driver == DbDriver::Sqlite;
            if !local {
                continue;
            }
            out.push(table_candidate(t, &model.default_schema, driver, false, 14));
            for col in &t.columns {
                if added_cols >= 600 {
                    break;
                }
                added_cols += 1;
                out.push(column_candidate(
                    &t.name,
                    col,
                    quote_ident_if_needed(&col.name, driver),
                    12,
                ));
            }
        }
    }

    // Dialect SQL functions
    let select_like = matches!(clause, Clause::Select | Clause::Having);
    for func in functions_for_driver(driver) {
        let name = kw_case(func.name);
        let boost = if select_like {
            18
        } else if func.aggregate {
            6
        } else {
            10
        };
        out.push(SqlCandidate {
            label: format!("{name}({})", func.params),
            insert_text: if func.params.is_empty() {
                format!("{name}()")
            } else {
                format!("{name}(")
            },
            kind: SqlCandidateKind::Function,
            detail: Some(format!("函数 → {}", func.returns)),
            doc_markdown: None,
            boost,
        });
    }

    // Clause-appropriate keywords
    let kw_list: &[&str] = match clause {
        Clause::Select => &[
            "FROM", "DISTINCT", "AS", "CASE", "WHEN", "THEN", "ELSE", "END", "NULL", "NOT",
            "EXISTS", "CAST", "WHERE",
        ],
        Clause::Where | Clause::On | Clause::Having => &[
            "AND",
            "OR",
            "NOT",
            "IS NULL",
            "IS NOT NULL",
            "IN",
            "NOT IN",
            "LIKE",
            "BETWEEN",
            "EXISTS",
            "GROUP BY",
            "ORDER BY",
            "LIMIT",
        ],
        Clause::Group => &["HAVING", "ORDER BY", "LIMIT"],
        Clause::Order => &["ASC", "DESC", "LIMIT", "OFFSET"],
        Clause::Set => &["WHERE", "DEFAULT", "NULL"],
        Clause::Values => &["DEFAULT", "NULL", "TRUE", "FALSE"],
        Clause::Limit => &["OFFSET"],
        Clause::Returning => &["AS"],
        Clause::From | Clause::Other => &["AND", "OR", "NOT", "NULL", "AS", "WHERE", "ORDER BY", "LIMIT"],
    };
    for &kw in kw_list {
        let label = kw_case(kw);
        out.push(SqlCandidate {
            insert_text: label.clone(),
            label,
            kind: SqlCandidateKind::Keyword,
            detail: Some("SQL 关键字".to_owned()),
            doc_markdown: None,
            boost: 8,
        });
    }
}

fn push_join_candidates(
    out: &mut Vec<SqlCandidate>,
    a: &Analysis,
    model: &CompletionModel,
    driver: DbDriver,
    kw_case: &impl Fn(&str) -> String,
) {
    let taken: HashSet<String> = a
        .refs
        .iter()
        .flat_map(|r| [r.ref_name().to_ascii_lowercase(), r.name.to_ascii_lowercase()])
        .collect();
    let mut seen = HashSet::new();

    for r in a.refs.iter().filter(|r| r.depth == 0 && !r.is_cte) {
        let Some(rt) = find_table(model, r.schema.as_deref(), &r.name, driver) else {
            continue;
        };
        let ra = r.ref_name();
        let mut add_join = |schema: &str, name: &str, pairs: Vec<(&str, &str)>, boost: i32| {
            let key = format!("{schema}.{name}:{pairs:?}");
            if !seen.insert(key) {
                return;
            }
            let alias = suggest_alias(name, &taken);
            let tbl_text = if !schema.is_empty()
                && !model.default_schema.is_empty()
                && !names_eq(driver, schema, &model.default_schema)
                && driver != DbDriver::Sqlite
            {
                format!(
                    "{}.{}",
                    quote_ident_if_needed(schema, driver),
                    quote_ident_if_needed(name, driver)
                )
            } else {
                quote_ident_if_needed(name, driver)
            };
            let cond = pairs
                .iter()
                .map(|(mine, theirs)| {
                    format!(
                        "{}.{} = {alias}.{}",
                        quote_ident_if_needed(ra, driver),
                        quote_ident_if_needed(mine, driver),
                        quote_ident_if_needed(theirs, driver),
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(" {} ", kw_case("AND")));
            let clause = format!("{tbl_text} {alias} {} {cond}", kw_case("ON"));
            out.push(SqlCandidate {
                insert_text: clause.clone(),
                label: clause,
                kind: SqlCandidateKind::Join,
                detail: Some(format!("关联 {name}")),
                doc_markdown: None,
                boost,
            });
        };

        for fk in &model.foreign_keys {
            if names_eq(driver, &fk.schema, &rt.schema) && names_eq(driver, &fk.table, &rt.name) {
                let pairs: Vec<(&str, &str)> = fk
                    .columns
                    .iter()
                    .zip(fk.ref_columns.iter())
                    .map(|(c, rc)| (c.as_str(), rc.as_str()))
                    .collect();
                if !pairs.is_empty() {
                    add_join(&fk.ref_schema, &fk.ref_table, pairs, 65);
                }
            } else if names_eq(driver, &fk.ref_schema, &rt.schema)
                && names_eq(driver, &fk.ref_table, &rt.name)
            {
                let pairs: Vec<(&str, &str)> = fk
                    .ref_columns
                    .iter()
                    .zip(fk.columns.iter())
                    .map(|(rc, c)| (rc.as_str(), c.as_str()))
                    .collect();
                if !pairs.is_empty() {
                    add_join(&fk.schema, &fk.table, pairs, 65);
                }
            }
        }

        // Heuristic match on shared `*_id` columns within the active schema, indexed in one pass
        // (`O(T*C' + R*C)` instead of 4-level `O(R*C*T*C')`).
        let mut id_col_index: HashMap<String, Vec<(&CompletionTable, &str)>> = HashMap::new();
        for other in &model.tables {
            if !model.default_schema.is_empty()
                && !names_eq(driver, &other.schema, &model.default_schema)
            {
                continue;
            }
            for oc in &other.columns {
                let lower = oc.name.to_ascii_lowercase();
                if lower.ends_with("_id") {
                    id_col_index
                        .entry(lower)
                        .or_default()
                        .push((other, oc.name.as_str()));
                }
            }
        }
        for col in &rt.columns {
            let col_lower = col.name.to_ascii_lowercase();
            if !col_lower.ends_with("_id") {
                continue;
            }
            if let Some(matches) = id_col_index.get(&col_lower) {
                for &(other, oc_name) in matches {
                    if names_eq(driver, &other.schema, &rt.schema)
                        && names_eq(driver, &other.name, &rt.name)
                    {
                        continue;
                    }
                    if names_eq(driver, oc_name, &col.name) {
                        add_join(&other.schema, &other.name, vec![(&col.name, oc_name)], 45);
                    }
                }
            }
        }
    }
}

fn push_on_condition_candidates(
    out: &mut Vec<SqlCandidate>,
    a: &Analysis,
    ref_idx: usize,
    model: &CompletionModel,
    driver: DbDriver,
    prefix_on: bool,
    kw_case: &impl Fn(&str) -> String,
) {
    let Some(target) = a.refs.get(ref_idx) else {
        return;
    };
    let Some(mine) = find_table(model, target.schema.as_deref(), &target.name, driver) else {
        return;
    };
    let ma = target.ref_name();
    let mut seen = HashSet::new();

    for (idx, other_ref) in a.refs.iter().enumerate() {
        if idx == ref_idx || other_ref.depth != 0 || other_ref.from_offset > target.from_offset {
            continue;
        }
        let Some(other) = find_table(model, other_ref.schema.as_deref(), &other_ref.name, driver)
        else {
            continue;
        };
        let oa = other_ref.ref_name();
        let mut add_cond = |pairs: Vec<(&str, &str)>, boost: i32| {
            let expr = pairs
                .iter()
                .map(|(m, o)| {
                    format!(
                        "{}.{} = {}.{}",
                        quote_ident_if_needed(oa, driver),
                        quote_ident_if_needed(o, driver),
                        quote_ident_if_needed(ma, driver),
                        quote_ident_if_needed(m, driver),
                    )
                })
                .collect::<Vec<_>>()
                .join(&format!(" {} ", kw_case("AND")));
            let text = if prefix_on {
                format!("{} {expr}", kw_case("ON"))
            } else {
                expr
            };
            if seen.insert(text.clone()) {
                out.push(SqlCandidate {
                    insert_text: text.clone(),
                    label: text,
                    kind: SqlCandidateKind::Join,
                    detail: Some("关联条件".to_owned()),
                    doc_markdown: None,
                    boost,
                });
            }
        };

        for fk in &model.foreign_keys {
            if names_eq(driver, &fk.table, &mine.name)
                && names_eq(driver, &fk.schema, &mine.schema)
                && names_eq(driver, &fk.ref_table, &other.name)
                && names_eq(driver, &fk.ref_schema, &other.schema)
            {
                let pairs: Vec<(&str, &str)> = fk
                    .columns
                    .iter()
                    .zip(fk.ref_columns.iter())
                    .map(|(m, o)| (m.as_str(), o.as_str()))
                    .collect();
                if !pairs.is_empty() {
                    add_cond(pairs, 65);
                }
            } else if names_eq(driver, &fk.table, &other.name)
                && names_eq(driver, &fk.schema, &other.schema)
                && names_eq(driver, &fk.ref_table, &mine.name)
                && names_eq(driver, &fk.ref_schema, &mine.schema)
            {
                let pairs: Vec<(&str, &str)> = fk
                    .ref_columns
                    .iter()
                    .zip(fk.columns.iter())
                    .map(|(m, o)| (m.as_str(), o.as_str()))
                    .collect();
                if !pairs.is_empty() {
                    add_cond(pairs, 65);
                }
            }
        }

        for mc in &mine.columns {
            if mc.name.to_ascii_lowercase().ends_with("_id")
                && other.columns.iter().any(|oc| names_eq(driver, &oc.name, &mc.name))
            {
                add_cond(vec![(&mc.name, &mc.name)], 48);
            }
        }
    }
}

// -----------------------------------------------------------------------------
// Hover Quick Documentation
// -----------------------------------------------------------------------------

/// Resolves quick Markdown hover documentation for the SQL identifier at UTF-8 byte `offset`.
pub fn sql_hover_at(
    text: &str,
    offset: usize,
    driver: DbDriver,
    model: Option<&CompletionModel>,
) -> Option<SqlHoverInfo> {
    let model = model?;
    if model.tables.is_empty() {
        return None;
    }
    let clamped = text.floor_char_boundary(offset.min(text.len()));
    let lexed = lex_sql_tokens(text, driver);
    let tok_idx = lexed
        .tokens
        .iter()
        .position(|t| clamped >= t.from && clamped <= t.to && t.is_name())?;
    let tok = &lexed.tokens[tok_idx];
    if tok.kind == TokKind::Word && is_clause_word(&tok.upper) {
        return None;
    }

    let name = tok.ident_name();
    let range = tok.from..tok.to;
    let a = analyze_sql_caret_lexed(text, tok.from, driver, &lexed);

    // 1. Check if token is a qualifier before `.` (alias or table name)
    let is_qualifier = lexed
        .tokens
        .get(tok_idx + 1)
        .is_some_and(|next| next.is_punct(".") && next.from == tok.to);
    if is_qualifier {
        if let Some(r) = a.refs.iter().find(|r| {
            r.alias
                .as_deref()
                .is_some_and(|al| names_eq(driver, al, &name))
                || (r.alias.is_none() && names_eq(driver, &r.name, &name))
        }) && let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
        {
            return Some(SqlHoverInfo {
                range,
                markdown: format_table_hover_markdown(t),
            });
        }
        if let Some(t) = find_table(model, None, &name, driver) {
            return Some(SqlHoverInfo {
                range,
                markdown: format_table_hover_markdown(t),
            });
        }
        return None;
    }

    // 2. Qualified column (`alias.col` or `table.col`)
    if !a.qualifier.is_empty() {
        let qual = a.qualifier.last().map(String::as_str).unwrap_or("");
        if let Some(r) = a.refs.iter().find(|r| {
            r.alias
                .as_deref()
                .is_some_and(|al| names_eq(driver, al, qual))
                || (r.alias.is_none() && names_eq(driver, &r.name, qual))
        }) && let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
            && let Some(col) = t.columns.iter().find(|c| names_eq(driver, &c.name, &name))
        {
            return Some(SqlHoverInfo {
                range,
                markdown: format_column_markdown(&t.name, col),
            });
        }
        if let Some(t) = find_table(model, Some(qual), &name, driver) {
            return Some(SqlHoverInfo {
                range,
                markdown: format_table_hover_markdown(t),
            });
        }
        if let Some(t) = find_table(model, None, qual, driver)
            && let Some(col) = t.columns.iter().find(|c| names_eq(driver, &c.name, &name))
        {
            return Some(SqlHoverInfo {
                range,
                markdown: format_column_markdown(&t.name, col),
            });
        }
        return None;
    }

    // 3. Table / alias in scope
    if let Some(r) = a.refs.iter().find(|r| {
        r.alias
            .as_deref()
            .is_some_and(|al| names_eq(driver, al, &name))
            || names_eq(driver, &r.name, &name)
    }) && let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
    {
        return Some(SqlHoverInfo {
            range,
            markdown: format_table_hover_markdown(t),
        });
    }

    // 4. Unqualified column in any table currently in scope
    for r in &a.refs {
        if let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
            && let Some(col) = t.columns.iter().find(|c| names_eq(driver, &c.name, &name))
        {
            return Some(SqlHoverInfo {
                range,
                markdown: format_column_markdown(&t.name, col),
            });
        }
    }

    // 5. Fallback direct table match
    find_table(model, None, &name, driver).map(|t| SqlHoverInfo {
        range,
        markdown: format_table_hover_markdown(t),
    })
}

// -----------------------------------------------------------------------------
// Syntax & Unresolved-Symbol Diagnostics
// -----------------------------------------------------------------------------

/// Computes lightweight lexical syntax diagnostics plus schema-aware table/column warnings.
pub fn diagnose_sql(
    text: &str,
    driver: DbDriver,
    model: Option<&CompletionModel>,
) -> Vec<SqlDiagnostic> {
    let mut diags = Vec::new();
    let lexed = lex_sql_tokens(text, driver);

    if let Some(span) = lexed.unclosed_string {
        diags.push(SqlDiagnostic {
            range: span,
            severity: SqlDiagnosticSeverity::Error,
            message: "未闭合的字符串字面量".to_owned(),
        });
    }
    if let Some(span) = lexed.unclosed_comment {
        diags.push(SqlDiagnostic {
            range: span,
            severity: SqlDiagnosticSeverity::Error,
            message: "未闭合的块注释 /* ... */".to_owned(),
        });
    }

    // Check unmatched parentheses across the script.
    let mut paren_stack: Vec<Range<usize>> = Vec::new();
    for tok in &lexed.tokens {
        if tok.is_punct("(") {
            paren_stack.push(tok.from..tok.to);
        } else if tok.is_punct(")") && paren_stack.pop().is_none() {
            diags.push(SqlDiagnostic {
                range: tok.from..tok.to,
                severity: SqlDiagnosticSeverity::Error,
                message: "多余的右括号 `)`".to_owned(),
            });
        }
    }
    for unclosed in paren_stack {
        diags.push(SqlDiagnostic {
            range: unclosed,
            severity: SqlDiagnosticSeverity::Error,
            message: "未闭合的左括号 `(`".to_owned(),
        });
    }

    // Schema-aware symbol validation (only when catalog metadata is loaded).
    let Some(model) = model.filter(|m| !m.tables.is_empty()) else {
        return diags;
    };
    if lexed.tokens.len() > 2000 {
        return diags;
    }

    // Split into statements and validate table names & qualified column names.
    let mut stmt_start = 0usize;
    let total = lexed.tokens.len();
    for idx in 0..=total {
        let is_end = idx == total || lexed.tokens[idx].is_punct(";");
        if !is_end {
            continue;
        }
        let st = &lexed.tokens[stmt_start..idx];
        stmt_start = idx + 1;
        if st.is_empty() {
            continue;
        }
        let verb = st[0].upper.as_str();
        if !matches!(verb, "SELECT" | "WITH" | "INSERT" | "UPDATE" | "DELETE" | "REPLACE") {
            continue;
        }

        let parens = Parens::build(st);
        let ctes = parse_ctes(st, &parens);
        let refs = parse_table_refs(st, &parens, -1, 0..st.len(), &ctes, 0, driver);

        // 1. Validate referenced catalog tables
        for r in &refs {
            if r.is_cte {
                continue;
            }
            // If a schema was explicitly specified and isn't in the loaded completion model,
            // skip warning to avoid false positives on unloaded schemas.
            if let Some(sc) = r.schema.as_deref()
                && !model.tables.iter().any(|t| names_eq(driver, &t.schema, sc))
            {
                continue;
            }
            if find_table(model, r.schema.as_deref(), &r.name, driver).is_none() {
                let tok_end = st
                    .iter()
                    .find(|t| t.from == r.from_offset)
                    .map_or(r.from_offset + r.name.len(), |t| t.to);
                diags.push(SqlDiagnostic {
                    range: r.from_offset..tok_end.min(text.len()),
                    severity: SqlDiagnosticSeverity::Warning,
                    message: format!("未找到数据表 `{}`", r.name),
                });
            }
        }

        // 2. Validate qualified column references (`alias.col` / `table.col`)
        for i in 0..st.len().saturating_sub(2) {
            if !st[i].is_name() || !st[i + 1].is_punct(".") || !st[i + 2].is_name() {
                continue;
            }
            if st[i + 1].from != st[i].to || st[i + 2].from != st[i + 1].to {
                continue;
            }
            // Skip `schema.table` right after FROM/JOIN/etc.
            if i > 0 && st[i - 1].kind == TokKind::Word && is_table_intro(&st[i - 1].upper) {
                continue;
            }
            let qual = st[i].ident_name();
            let col_name = st[i + 2].ident_name();
            let Some(r) = refs.iter().find(|r| {
                r.alias
                    .as_deref()
                    .is_some_and(|al| names_eq(driver, al, &qual))
                    || (r.alias.is_none() && names_eq(driver, &r.name, &qual))
            }) else {
                continue;
            };
            if let Some(t) = find_table(model, r.schema.as_deref(), &r.name, driver)
                && !t.columns.iter().any(|c| names_eq(driver, &c.name, &col_name))
            {
                diags.push(SqlDiagnostic {
                    range: st[i + 2].from..st[i + 2].to,
                    severity: SqlDiagnosticSeverity::Warning,
                    message: format!("表 `{}` 中不存在字段 `{}`", t.name, col_name),
                });
            }
        }
    }

    diags
}

// -----------------------------------------------------------------------------
// Table Data WHERE / ORDER BY Parser & Clause Completion
// -----------------------------------------------------------------------------

/// Formats active table `SortKey`s into a DataGrip-style `ORDER BY` expression (e.g. `gmt_time DESC, id`).
pub fn format_order_by(sort: &[SortKey]) -> String {
    sort.iter()
        .map(|k| {
            if k.descending {
                format!("{} DESC", k.column)
            } else {
                k.column.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Parses a Table Data `ORDER BY` bar string (e.g. `gmt_time DESC, id ASC`) into `Vec<SortKey>`.
///
/// Uses the SQL tokenizer so quoted column names containing spaces or commas (`` `created at` DESC ``,
/// `"first, name" ASC`, `[Order Date] DESC`) parse accurately alongside bare identifiers.
pub fn parse_order_by(input: &str, valid_columns: &[String]) -> Result<Vec<SortKey>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let lexed = lex_sql_tokens(trimmed, DbDriver::SqlServer);
    let mut tokens: &[Token] = &lexed.tokens;
    // Strip trailing semicolon (and anything after it) outside quoted strings/identifiers.
    if let Some(semi_idx) = tokens.iter().position(|t| t.is_punct(";")) {
        tokens = &tokens[..semi_idx];
    }
    // Strip optional pasted `ORDER BY` prefix.
    if tokens.len() >= 2 && tokens[0].is_word("ORDER") && tokens[1].is_word("BY") {
        tokens = &tokens[2..];
    }
    if tokens.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for segment in tokens.split(|t| t.is_punct(",")) {
        if segment.is_empty() {
            continue;
        }
        if segment.len() > 2 || !segment[0].is_name() {
            let frag = &trimmed[segment[0].from..segment.last().map_or(trimmed.len(), |t| t.to)];
            return Err(format!(
                "无效的 ORDER BY 语法: `{frag}`（格式如 `gmt_time DESC`）"
            ));
        }
        let col_raw = segment[0].ident_name();
        if col_raw.is_empty() {
            let frag = &trimmed[segment[0].from..segment[0].to];
            return Err(format!("无效的排序字段: `{frag}`"));
        }
        let descending = match segment.get(1) {
            None => false,
            Some(dir) if dir.is_word("ASC") => false,
            Some(dir) if dir.is_word("DESC") => true,
            Some(other) => {
                let raw = &trimmed[other.from..other.to];
                return Err(format!(
                    "无效的排序方向 `{raw}`，仅支持 ASC 或 DESC"
                ));
            }
        };
        let column = if valid_columns.is_empty() {
            col_raw
        } else {
            valid_columns
                .iter()
                .find(|c| c.eq_ignore_ascii_case(&col_raw))
                .cloned()
                .ok_or_else(|| format!("当前表中不存在字段 `{col_raw}`"))?
        };
        out.push(SortKey { column, descending });
    }
    Ok(out)
}

/// Computes live column & SQL keyword completions for Table Data's `WHERE` or `ORDER BY` bar.
pub fn complete_table_clause(
    kind: TableClauseKind,
    text: &str,
    caret_byte: usize,
    columns: &[ColumnInfo],
    driver: DbDriver,
) -> TableClauseCompletion {
    let clamped = text.floor_char_boundary(caret_byte.min(text.len()));
    let lexed = lex_sql_tokens(text, driver);
    if pos_in_ignored_span(&lexed, clamped) {
        return TableClauseCompletion {
            replace_range: clamped..clamped,
            items: Vec::new(),
        };
    }

    let word_start = word_start_before(text, clamped);
    let typed = &text[word_start..clamped];
    let q_lower = typed.to_ascii_lowercase();
    let replace_range = word_start..clamped;

    // Inspect the last non-word token before `word_start` to understand ORDER BY state.
    let before = text[..word_start].trim_end();
    let mut scored: Vec<(i32, i32, TableClauseCandidate)> = Vec::new();

    match kind {
        TableClauseKind::OrderBy => {
            // Expect column at start or right after `,`; expect `ASC`/`DESC` right after a column name.
            let expect_direction = !before.is_empty() && !before.ends_with(',') && {
                let last_word = before
                    .split(|c: char| c.is_whitespace() || c == ',')
                    .next_back()
                    .unwrap_or("")
                    .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'));
                !last_word.eq_ignore_ascii_case("ASC")
                    && !last_word.eq_ignore_ascii_case("DESC")
                    && !last_word.eq_ignore_ascii_case("BY")
            };

            if expect_direction {
                for (kw, desc) in [("DESC", "降序排列"), ("ASC", "升序排列")] {
                    if let Some(rank) = fuzzy_match_rank(kw, &q_lower) {
                        scored.push((
                            rank,
                            60,
                            TableClauseCandidate {
                                label: kw.to_owned(),
                                insert_text: kw.to_owned(),
                                is_column: false,
                                detail: desc.to_owned(),
                                primary_key: false,
                                comment: None,
                            },
                        ));
                    }
                }
            } else {
                for col in columns {
                    if let Some(rank) = fuzzy_match_rank(&col.name, &q_lower) {
                        scored.push((
                            rank,
                            if col.primary_key { 55 } else { 50 },
                            TableClauseCandidate {
                                label: col.name.clone(),
                                insert_text: col.name.clone(),
                                is_column: true,
                                detail: col.data_type.clone(),
                                primary_key: col.primary_key,
                                comment: col.comment.clone(),
                            },
                        ));
                    }
                }
            }
        }
        TableClauseKind::Where => {
            for col in columns {
                if let Some(rank) = fuzzy_match_rank(&col.name, &q_lower) {
                    scored.push((
                        rank,
                        if col.primary_key { 55 } else { 50 },
                        TableClauseCandidate {
                            label: col.name.clone(),
                            insert_text: quote_ident_if_needed(&col.name, driver),
                            is_column: true,
                            detail: col.data_type.clone(),
                            primary_key: col.primary_key,
                            comment: col.comment.clone(),
                        },
                    ));
                }
            }
            if !q_lower.is_empty() || (!before.is_empty() && !before.ends_with(['(', '='])) {
                for (kw, desc) in [
                    ("AND", "逻辑与"),
                    ("OR", "逻辑或"),
                    ("IN ()", "集合匹配"),
                    ("LIKE ''", "模糊匹配"),
                    ("IS NULL", "为空"),
                    ("IS NOT NULL", "非空"),
                    ("BETWEEN", "区间范围"),
                    ("NOT", "逻辑非"),
                ] {
                    let insert = match kw {
                        "IN ()" => "IN (",
                        "LIKE ''" => "LIKE '",
                        other => other,
                    };
                    if let Some(rank) = fuzzy_match_rank(kw, &q_lower) {
                        scored.push((
                            rank,
                            15,
                            TableClauseCandidate {
                                label: kw.to_owned(),
                                insert_text: insert.to_owned(),
                                is_column: false,
                                detail: desc.to_owned(),
                                primary_key: false,
                                comment: None,
                            },
                        ));
                    }
                }
            }
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.label.len().cmp(&b.2.label.len()))
            .then_with(|| a.2.label.cmp(&b.2.label))
    });

    TableClauseCompletion {
        replace_range,
        items: scored.into_iter().take(40).map(|(_, _, c)| c).collect(),
    }
}

#[cfg(test)]
mod tests {
    use ide_db::ForeignKey;

    use super::*;

    fn sample_model() -> CompletionModel {
        CompletionModel {
            default_schema: "openapi".to_owned(),
            tables: vec![
                CompletionTable {
                    schema: "openapi".to_owned(),
                    name: "member_user".to_owned(),
                    kind: DbTableKind::Table,
                    columns: vec![
                        CompletionColumn {
                            name: "id".to_owned(),
                            data_type: "bigint".to_owned(),
                            nullable: false,
                            primary_key: true,
                            has_default: true,
                            comment: Some("用户主键".to_owned()),
                        },
                        CompletionColumn {
                            name: "request_user".to_owned(),
                            data_type: "varchar(64)".to_owned(),
                            nullable: false,
                            primary_key: false,
                            has_default: false,
                            comment: Some("API Key 标识".to_owned()),
                        },
                    ],
                },
                CompletionTable {
                    schema: "openapi".to_owned(),
                    name: "request_log_month_202612".to_owned(),
                    kind: DbTableKind::Table,
                    columns: vec![
                        CompletionColumn {
                            name: "id".to_owned(),
                            data_type: "bigint".to_owned(),
                            nullable: false,
                            primary_key: true,
                            has_default: true,
                            comment: None,
                        },
                        CompletionColumn {
                            name: "user_id".to_owned(),
                            data_type: "bigint".to_owned(),
                            nullable: false,
                            primary_key: false,
                            has_default: false,
                            comment: Some("关联用户 ID".to_owned()),
                        },
                        CompletionColumn {
                            name: "gmt_time".to_owned(),
                            data_type: "datetime".to_owned(),
                            nullable: false,
                            primary_key: false,
                            has_default: false,
                            comment: Some("请求时间".to_owned()),
                        },
                    ],
                },
            ],
            foreign_keys: vec![ForeignKey {
                schema: "openapi".to_owned(),
                table: "request_log_month_202612".to_owned(),
                columns: vec!["user_id".to_owned()],
                ref_schema: "openapi".to_owned(),
                ref_table: "member_user".to_owned(),
                ref_columns: vec!["id".to_owned()],
            }],
        }
    }

    #[test]
    fn resolves_table_alias_dot_columns_and_preserves_dot_range() {
        let model = sample_model();
        let sql = "SELECT u. FROM member_user u";
        let offset = "SELECT u.".len();
        let res = sql_completions(sql, offset, DbDriver::Mysql, Some(&model));
        assert_eq!(res.replace_range, offset..offset);
        assert!(res.items.iter().any(|c| c.label == "request_user"));
        assert!(res.items.iter().any(|c| c.label == "id"));
    }

    #[test]
    fn suggests_tables_after_from_and_fk_join_clauses() {
        let model = sample_model();
        let sql = "SELECT * FROM ";
        let res = sql_completions(sql, sql.len(), DbDriver::Mysql, Some(&model));
        assert!(res.items.iter().any(|c| c.label == "member_user"));
        assert!(res.items.iter().any(|c| c.label == "request_log_month_202612"));

        let join_sql = "SELECT * FROM request_log_month_202612 r JOIN ";
        let join_res = sql_completions(join_sql, join_sql.len(), DbDriver::Mysql, Some(&model));
        assert!(
            join_res
                .items
                .iter()
                .any(|c| c.kind == SqlCandidateKind::Join && c.label.contains("member_user"))
        );
    }

    #[test]
    fn hover_and_diagnostics_report_metadata_and_unresolved_symbols() {
        let model = sample_model();
        let sql = "SELECT u.request_user, u.bad_col FROM member_user u";
        let hover_pos = sql.find("request_user").unwrap() + 3;
        let hover = sql_hover_at(sql, hover_pos, DbDriver::Mysql, Some(&model)).unwrap();
        assert!(hover.markdown.contains("varchar(64)"));
        assert!(hover.markdown.contains("API Key 标识"));

        let diags = diagnose_sql(sql, DbDriver::Mysql, Some(&model));
        assert!(
            diags
                .iter()
                .any(|d| d.severity == SqlDiagnosticSeverity::Warning && d.message.contains("bad_col"))
        );

        let broken = "SELECT 'unterminated FROM member_user";
        let syntax_diags = diagnose_sql(broken, DbDriver::Mysql, Some(&model));
        assert!(
            syntax_diags
                .iter()
                .any(|d| d.severity == SqlDiagnosticSeverity::Error)
        );
    }

    #[test]
    fn parses_and_completes_table_where_and_order_by_clauses() {
        let cols = vec![
            ColumnInfo {
                name: "id".to_owned(),
                data_type: "bigint".to_owned(),
                nullable: false,
                default: None,
                primary_key: true,
                comment: None,
            },
            ColumnInfo {
                name: "gmt_time".to_owned(),
                data_type: "datetime".to_owned(),
                nullable: false,
                default: None,
                primary_key: false,
                comment: Some("请求时间".to_owned()),
            },
        ];
        let names: Vec<String> = cols.iter().map(|c| c.name.clone()).collect();

        let keys = parse_order_by("ORDER BY `gmt_time` desc, ID asc", &names).unwrap();
        assert_eq!(
            keys,
            vec![
                SortKey {
                    column: "gmt_time".to_owned(),
                    descending: true
                },
                SortKey {
                    column: "id".to_owned(),
                    descending: false
                }
            ]
        );
        assert_eq!(format_order_by(&keys), "gmt_time DESC, id");
        assert!(parse_order_by("unknown_col DESC", &names).is_err());

        // ORDER BY expects columns first, then ASC/DESC after column name.
        let c1 = complete_table_clause(TableClauseKind::OrderBy, "gmt", 3, &cols, DbDriver::Mysql);
        assert_eq!(c1.items[0].label, "gmt_time");
        let c2 = complete_table_clause(
            TableClauseKind::OrderBy,
            "gmt_time ",
            "gmt_time ".len(),
            &cols,
            DbDriver::Mysql,
        );
        assert!(c2.items.iter().any(|i| i.label == "DESC"));
        assert!(c2.items.iter().any(|i| i.label == "ASC"));
    }

    #[test]
    fn formats_compact_aligned_table_docs_for_completion_and_hover() {
        let mut columns = Vec::new();
        for idx in 0..16 {
            columns.push(CompletionColumn {
                name: format!("col_field_{idx:02}"),
                data_type: "varchar(100)".to_owned(),
                nullable: idx != 0,
                primary_key: idx == 0,
                has_default: false,
                comment: Some(if idx == 1 {
                    "多行\n很长的中文注释内容用于验证按显示宽度截断不会折成难看的多行".to_owned()
                } else {
                    format!("字段说明 {idx}")
                }),
            });
        }
        let table = CompletionTable {
            schema: "workhub".to_owned(),
            name: "devops_change".to_owned(),
            kind: DbTableKind::Table,
            columns,
        };

        let comp_doc = format_table_completion_markdown(&table);
        assert!(comp_doc.contains("**TABLE** `workhub.devops_change` · 16 列"));
        assert!(comp_doc.contains("```sql\n"));
        assert!(comp_doc.contains("还有 6 列（悬停表名查看全部）"));
        // Each line inside the SQL preview stays within the completion line budget.
        let sql_body = comp_doc
            .split("```sql\n")
            .nth(1)
            .and_then(|s| s.split("\n```").next())
            .unwrap();
        let sql_lines: Vec<&str> = sql_body.lines().collect();
        assert_eq!(sql_lines.len(), COMPLETION_TABLE_MAX_COLS);
        for line in &sql_lines {
            assert!(
                display_width(line) <= COMPLETION_DOC_LINE_COLS,
                "line exceeded budget: {line} (width={})",
                display_width(line)
            );
        }

        let hover_doc = format_table_hover_markdown(&table);
        let hover_lines: Vec<&str> = hover_doc
            .split("```sql\n")
            .nth(1)
            .and_then(|s| s.split("\n```").next())
            .unwrap()
            .lines()
            .collect();
        assert_eq!(hover_lines.len(), 16);
    }

    #[test]
    fn parse_order_by_handles_quoted_columns_with_spaces_and_commas() {
        let cols = vec![
            "created at".to_owned(),
            "first, name".to_owned(),
            "id".to_owned(),
        ];
        let parsed = parse_order_by(r#"ORDER BY `created at` DESC, "first, name" ASC, id;"#, &cols)
            .expect("quoted identifiers must parse cleanly");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].column, "created at");
        assert!(parsed[0].descending);
        assert_eq!(parsed[1].column, "first, name");
        assert!(!parsed[1].descending);
        assert_eq!(parsed[2].column, "id");
        assert!(!parsed[2].descending);
    }
}
