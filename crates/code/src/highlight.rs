//! Syntax highlighting powered by OpenIDEA's `ide-language` (`tree-sitter 0.25`).
//!
//! OpenIDEA's `Syntax::highlights` only ships `highlights.scm` for languages without a
//! CodeMirror mode (e.g. Kotlin, Scala). For core languages (Java, Go, Python, Rust,
//! TypeScript/JS, JSON, YAML, TOML, XML, Bash, HTML, CSS), we run the official queries
//! bundled in the exact same `tree-sitter-*` crates already linked by `ide-language`,
//! reusing `Syntax::with_parsed` so no second parser or conflicting `tree-sitter` version
//! is ever introduced.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, RwLock};

use ide_core::LanguageId;
use ide_language::{Syntax, SyntaxHighlightKind, SyntaxHighlights};
use streaming_iterator::StreamingIterator;
use tree_sitter::{Query, QueryCursor};

/// A single syntax-highlighted byte span within a UTF-8 document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
    pub bytes: Range<usize>,
    pub kind: SyntaxHighlightKind,
}

/// Maps OpenIDEA's `SyntaxHighlightKind` to the token names consumed by `gpui-component`'s
/// `HighlightStyleResolver` (`HighlightTheme`).
pub fn theme_token_name(kind: SyntaxHighlightKind) -> &'static str {
    match kind {
        SyntaxHighlightKind::Keyword => "keyword",
        SyntaxHighlightKind::String => "string",
        SyntaxHighlightKind::StringSpecial => "string.special",
        SyntaxHighlightKind::Escape => "string.escape",
        SyntaxHighlightKind::Regexp => "string.regex",
        SyntaxHighlightKind::Atom => "boolean",
        SyntaxHighlightKind::Number => "number",
        SyntaxHighlightKind::Constant => "constant",
        SyntaxHighlightKind::Comment => "comment",
        SyntaxHighlightKind::DocComment => "comment.doc",
        // JetBrains Islands Dark distinguishes function definitions (blue) from calls (neutral).
        SyntaxHighlightKind::Function => "function",
        SyntaxHighlightKind::FunctionCall => "primary",
        SyntaxHighlightKind::Command => "keyword",
        SyntaxHighlightKind::Builtin => "constructor",
        SyntaxHighlightKind::Type | SyntaxHighlightKind::Namespace => "type",
        SyntaxHighlightKind::Variable | SyntaxHighlightKind::Parameter => "variable",
        SyntaxHighlightKind::SelfVariable => "variable.special",
        SyntaxHighlightKind::Property => "property",
        SyntaxHighlightKind::Attribute => "attribute",
        SyntaxHighlightKind::Macro => "preproc",
        SyntaxHighlightKind::Label => "label",
        SyntaxHighlightKind::Tag => "tag",
        SyntaxHighlightKind::Operator => "operator",
        SyntaxHighlightKind::Punctuation => "punctuation",
    }
}

struct CompiledQuery {
    query: Query,
    /// Pre-mapped highlight kind for each capture index in `query`.
    capture_kinds: Vec<Option<SyntaxHighlightKind>>,
}

/// Thread-safe cache of compiled `tree-sitter` highlight queries sharing OpenIDEA's `Syntax`.
pub struct HighlightEngine {
    syntax: Arc<Syntax>,
    queries: RwLock<HashMap<String, Option<Arc<CompiledQuery>>>>,
}

impl HighlightEngine {
    pub fn new(syntax: Arc<Syntax>) -> Self {
        Self {
            syntax,
            queries: RwLock::new(HashMap::new()),
        }
    }

    pub fn syntax(&self) -> &Arc<Syntax> {
        &self.syntax
    }

    /// Highlights `text` into ordered, non-overlapping UTF-8 byte spans.
    pub fn highlight(&self, language: &LanguageId, text: &str) -> Vec<HighlightSpan> {
        if text.is_empty() {
            return Vec::new();
        }
        // First use OpenIDEA's own highlight query when present (Kotlin, Scala, Zig, ...).
        if let Some(hl) = self.syntax.highlights(language, text) {
            return utf16_highlights_to_byte_spans(text, &hl);
        }
        // Otherwise run the official tree-sitter highlight query on the same AST.
        let Some(compiled) = self.query_for(language) else {
            return Vec::new();
        };
        let Ok(spans) = self.syntax.with_parsed(language, text, &|| false, |parsed| {
            run_query(&compiled, parsed.tree.root_node(), text.as_bytes())
        }) else {
            return Vec::new();
        };
        spans
    }

    fn query_for(&self, language: &LanguageId) -> Option<Arc<CompiledQuery>> {
        let (grammar_name, ts_lang) = self.syntax.ts_language(language)?;
        if let Some(cached) = self.queries.read().expect("queries lock").get(grammar_name) {
            return cached.clone();
        }

        let compiled = query_source_for_grammar(grammar_name).and_then(|src| {
            match Query::new(&ts_lang, &src) {
                Ok(query) => {
                    let capture_kinds = query
                        .capture_names()
                        .iter()
                        .map(|name| capture_name_to_kind(name))
                        .collect();
                    Some(Arc::new(CompiledQuery {
                        query,
                        capture_kinds,
                    }))
                }
                Err(err) => {
                    tracing::warn!(grammar = grammar_name, %err, "failed to compile highlight query");
                    None
                }
            }
        });

        self.queries
            .write()
            .expect("queries lock")
            .insert(grammar_name.to_owned(), compiled.clone());
        compiled
    }
}

/// Appended after `tree_sitter_java::HIGHLIGHTS_QUERY` so later patterns refine stock
/// captures to match JetBrains Islands Dark semantics (method calls vs declarations,
/// `@` annotation prefix, primitive/this/super keywords, fields, and `/** ... */` Javadoc).
const JAVA_HIGHLIGHT_REFINEMENTS: &str = r#"
(method_invocation
  name: (identifier) @function.call)

(annotation
  "@" @attribute)
(marker_annotation
  "@" @attribute)
(annotation
  name: (scoped_identifier) @attribute)
(marker_annotation
  name: (scoped_identifier) @attribute)

(field_declaration
  declarator: (variable_declarator
    name: (identifier) @property))
(field_access
  field: (identifier) @property)

((block_comment) @comment.doc
 (#match? @comment.doc "^/\\*\\*"))

[
  (boolean_type)
  (integral_type)
  (floating_point_type)
  (void_type)
  (this)
  (super)
] @keyword

[
  (true)
  (false)
  (null_literal)
] @boolean
"#;

fn query_source_for_grammar(grammar_name: &str) -> Option<String> {
    let src = match grammar_name {
        "java" => format!(
            "{}\n{}",
            tree_sitter_java::HIGHLIGHTS_QUERY,
            JAVA_HIGHLIGHT_REFINEMENTS
        ),
        "go" => tree_sitter_go::HIGHLIGHTS_QUERY.to_owned(),
        "python" => tree_sitter_python::HIGHLIGHTS_QUERY.to_owned(),
        "rust" => tree_sitter_rust::HIGHLIGHTS_QUERY.to_owned(),
        "typescript" => format!(
            "{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY
        ),
        "tsx" => format!(
            "{}\n{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY
        ),
        "javascript" => format!(
            "{}\n{}",
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
        ),
        "json" => tree_sitter_json::HIGHLIGHTS_QUERY.to_owned(),
        "yaml" => tree_sitter_yaml::HIGHLIGHTS_QUERY.to_owned(),
        "toml" => tree_sitter_toml_ng::HIGHLIGHTS_QUERY.to_owned(),
        "bash" => tree_sitter_bash::HIGHLIGHT_QUERY.to_owned(),
        "html" => tree_sitter_html::HIGHLIGHTS_QUERY.to_owned(),
        "css" => tree_sitter_css::HIGHLIGHTS_QUERY.to_owned(),
        "xml" => tree_sitter_xml::XML_HIGHLIGHT_QUERY.to_owned(),
        _ => return None,
    };
    Some(src)
}

fn capture_name_to_kind(name: &str) -> Option<SyntaxHighlightKind> {
    use SyntaxHighlightKind as K;
    let first = name.split('.').next()?;
    match name {
        "comment.documentation" | "comment.doc" => return Some(K::DocComment),
        "string.escape" | "escape" => return Some(K::Escape),
        "string.regex" | "string.regexp" => return Some(K::Regexp),
        "string.special" | "string.special.key" | "string.special.symbol" => {
            return Some(K::StringSpecial);
        }
        "constant.builtin" => return Some(K::Atom),
        "variable.parameter" => return Some(K::Parameter),
        "variable.builtin" => return Some(K::SelfVariable),
        "variable.member" | "property" => return Some(K::Property),
        "function.call" | "function.method.call" => return Some(K::FunctionCall),
        "function.builtin" | "type.builtin" => return Some(K::Builtin),
        "function.macro" => return Some(K::Macro),
        _ => {}
    }
    match first {
        "keyword" | "include" | "import" | "conditional" | "repeat" | "exception" => {
            Some(K::Keyword)
        }
        "boolean" => Some(K::Atom),
        "string" => Some(K::String),
        "number" | "float" => Some(K::Number),
        "constant" => Some(K::Constant),
        "comment" => Some(K::Comment),
        "function" | "method" | "constructor" => Some(K::Function),
        "type" | "class" | "interface" | "struct" | "enum" => Some(K::Type),
        "namespace" | "module" => Some(K::Namespace),
        "variable" => Some(K::Variable),
        "property" | "field" => Some(K::Property),
        "attribute" | "annotation" => Some(K::Attribute),
        "macro" | "preproc" => Some(K::Macro),
        "label" => Some(K::Label),
        "tag" => Some(K::Tag),
        "operator" => Some(K::Operator),
        "punctuation" => Some(K::Punctuation),
        "embedded" => None,
        _ => None,
    }
}

fn run_query(
    compiled: &CompiledQuery,
    root: tree_sitter::Node<'_>,
    source: &[u8],
) -> Vec<HighlightSpan> {
    let mut cursor = QueryCursor::new();
    let mut raw: Vec<(usize, usize, usize, SyntaxHighlightKind)> = Vec::new();
    let mut order = 0usize;

    let mut captures = cursor.captures(&compiled.query, root, source);
    while let Some((m, idx)) = captures.next() {
        let cap = m.captures[*idx];
        let Some(kind) = compiled
            .capture_kinds
            .get(cap.index as usize)
            .copied()
            .flatten()
        else {
            continue;
        };
        let range = cap.node.byte_range();
        if range.end > range.start {
            raw.push((range.start, range.end, order, kind));
            order += 1;
        }
    }

    if raw.is_empty() {
        return Vec::new();
    }

    // Standard tree-sitter precedence: sort by start ascending, then shorter (more specific)
    // spans first, and for identical ranges later patterns override earlier ones.
    raw.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| (a.1 - a.0).cmp(&(b.1 - b.0)))
            .then_with(|| b.2.cmp(&a.2))
    });

    let mut out = Vec::with_capacity(raw.len());
    let mut cursor_end = 0usize;
    for (start, end, _, kind) in raw {
        if start < cursor_end {
            continue;
        }
        out.push(HighlightSpan {
            bytes: start..end,
            kind,
        });
        cursor_end = end;
    }
    out
}

/// Converts OpenIDEA's packed `[from_utf16, to_utf16, kind_idx]` highlight triples into
/// ordered, non-overlapping UTF-8 byte spans.
pub fn utf16_highlights_to_byte_spans(
    text: &str,
    highlights: &SyntaxHighlights,
) -> Vec<HighlightSpan> {
    if highlights.data.is_empty() || text.is_empty() {
        return Vec::new();
    }

    let mut chars = text.char_indices().peekable();
    let mut utf16_pos: u32 = 0;
    let mut byte_pos: usize = 0;
    let text_len = text.len();

    let mut advance_to = |target_utf16: u32| -> usize {
        while utf16_pos < target_utf16 {
            let Some((_, ch)) = chars.next() else {
                byte_pos = text_len;
                break;
            };
            utf16_pos = utf16_pos.saturating_add(ch.len_utf16() as u32);
            byte_pos += ch.len_utf8();
        }
        byte_pos.min(text_len)
    };

    let mut spans = Vec::with_capacity(highlights.data.len() / 3);
    let mut last_end = 0usize;

    for &[from_u16, to_u16, kind_raw] in highlights.data.as_chunks::<3>().0 {
        let kind_idx = kind_raw as usize;
        let Some(&kind) = highlights.kinds.get(kind_idx) else {
            continue;
        };
        if to_u16 <= from_u16 {
            continue;
        }
        let start = advance_to(from_u16).max(last_end);
        let end = advance_to(to_u16);
        if end > start {
            spans.push(HighlightSpan {
                bytes: start..end,
                kind,
            });
            last_end = end;
        }
    }

    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_spans(src: &str, spans: &[HighlightSpan]) {
        assert!(!spans.is_empty(), "expected non-empty highlight spans");
        let mut prev_end = 0;
        for span in spans {
            assert!(span.bytes.start >= prev_end, "spans must not overlap");
            assert!(span.bytes.end > span.bytes.start);
            assert!(src.is_char_boundary(span.bytes.start));
            assert!(src.is_char_boundary(span.bytes.end));
            prev_end = span.bytes.end;
        }
    }

    #[test]
    fn highlights_all_five_core_languages_with_multibyte_utf8() {
        let engine = HighlightEngine::new(Arc::new(Syntax::new()));

        let samples: &[(&str, &str, &str)] = &[
            (
                "java",
                "// 中文注释 🚀\npublic class OrderService {\n    String name = \"订单\";\n}\n",
                "\"订单\"",
            ),
            (
                "go",
                "package main\n// 注释\nfunc Run(id int) string { return \"测试\" }\n",
                "\"测试\"",
            ),
            (
                "python",
                "# 注释\ndef greet(user: str) -> str:\n    return \"你好\"\n",
                "\"你好\"",
            ),
            (
                "rust",
                "// 注释\npub fn hello() -> &'static str { \"世界\" }\n",
                "\"世界\"",
            ),
            (
                "typescript",
                "export interface Order { id: number; }\nconst title: string = \"订单\";\n",
                "\"订单\"",
            ),
        ];

        for (lang, src, expected_string) in samples {
            let spans = engine.highlight(&LanguageId::new(*lang), src);
            assert_valid_spans(src, &spans);
            assert!(
                spans
                    .iter()
                    .any(|s| &src[s.bytes.clone()] == *expected_string
                        && s.kind == SyntaxHighlightKind::String),
                "expected string highlight for {lang}"
            );
        }
    }

    #[test]
    fn java_refinements_match_islands_dark_roles() {
        let engine = HighlightEngine::new(Arc::new(Syntax::new()));
        let src = concat!(
            "/** Javadoc */\n",
            "@SpringBootApplication\n",
            "public class Demo {\n",
            "    private int count;\n",
            "    public static void main(String[] args) {\n",
            "        SpringApplication.run(Demo.class, args);\n",
            "        boolean ok = true;\n",
            "    }\n",
            "}\n",
        );
        let spans = engine.highlight(&LanguageId::new("java"), src);
        assert_valid_spans(src, &spans);

        let kind_of = |needle: &str| {
            spans
                .iter()
                .find(|s| &src[s.bytes.clone()] == needle)
                .map(|s| s.kind)
        };
        assert_eq!(kind_of("/** Javadoc */"), Some(SyntaxHighlightKind::DocComment));
        assert_eq!(kind_of("@"), Some(SyntaxHighlightKind::Attribute));
        assert_eq!(
            kind_of("SpringBootApplication"),
            Some(SyntaxHighlightKind::Attribute)
        );
        assert_eq!(kind_of("void"), Some(SyntaxHighlightKind::Keyword));
        assert_eq!(kind_of("int"), Some(SyntaxHighlightKind::Keyword));
        assert_eq!(kind_of("true"), Some(SyntaxHighlightKind::Atom));
        assert_eq!(kind_of("count"), Some(SyntaxHighlightKind::Property));
        assert_eq!(kind_of("main"), Some(SyntaxHighlightKind::Function));
        assert_eq!(kind_of("run"), Some(SyntaxHighlightKind::FunctionCall));
        assert_eq!(theme_token_name(SyntaxHighlightKind::Function), "function");
        assert_eq!(
            theme_token_name(SyntaxHighlightKind::FunctionCall),
            "primary"
        );
    }
}
