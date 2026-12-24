//! Multi-framework HTTP endpoint indexing and search powered by tree-sitter.
//!
//! Scans workspace sources lazily in two stages:
//! 1. Fast directory walk + keyword pre-filter (skips VCS, build outputs, and packages).
//! 2. Tree-sitter AST extraction for Spring Web / JAX-RS (Java), FastAPI / Flask (Python),
//!    and Gin / Echo / `net/http` (Go).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use tree_sitter::{Node, Parser};

const MAX_CANDIDATE_FILES: usize = 8192;
const MAX_FILE_BYTES: u64 = 2 << 20;

const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".idea",
    ".worktrees",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    "vendor",
    "site-packages",
    "logs",
];

const MODULE_MARKERS: &[&str] = &[
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
    "go.mod",
    "pyproject.toml",
    "setup.py",
    "package.json",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndpointFramework {
    Spring,
    JaxRs,
    FastApi,
    Flask,
    GoHttp,
}

impl EndpointFramework {
    pub fn label(self) -> &'static str {
        match self {
            Self::Spring => "Spring",
            Self::JaxRs => "JAX-RS",
            Self::FastApi => "FastAPI",
            Self::Flask => "Flask",
            Self::GoHttp => "Go HTTP",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
    Options,
    Any,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Patch => "PATCH",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
            Self::Any => "ANY",
        }
    }

    pub fn parse_token(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "GET" => Some(Self::Get),
            "POST" => Some(Self::Post),
            "PUT" => Some(Self::Put),
            "DELETE" => Some(Self::Delete),
            "PATCH" => Some(Self::Patch),
            "HEAD" => Some(Self::Head),
            "OPTIONS" => Some(Self::Options),
            "ANY" | "ALL" => Some(Self::Any),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointEntry {
    pub method: HttpMethod,
    pub path: String,
    pub handler: String,
    pub file_name: String,
    pub module: String,
    pub file_path: PathBuf,
    pub rel_path: String,
    /// 0-based line number of the route handler declaration.
    pub line: u32,
    /// 0-based UTF-16 column number of the route handler declaration.
    pub col: u32,
    pub framework: EndpointFramework,
}

/// Immutable snapshot of indexed HTTP endpoints for a workspace root.
#[derive(Debug, Clone)]
pub struct EndpointIndex {
    root: PathBuf,
    entries: Vec<EndpointEntry>,
}

impl EndpointIndex {
    pub fn empty(root: PathBuf) -> Self {
        Self {
            root,
            entries: Vec::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Scans `root` and builds an in-memory endpoint index.
    pub fn scan(root: &Path) -> Self {
        let root_buf = root.to_path_buf();
        let default_module = root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        let mut candidates: Vec<(PathBuf, String, CandidateLang)> = Vec::new();
        collect_candidates(root, &default_module, &mut candidates);

        let mut java_parser = Parser::new();
        let _ = java_parser.set_language(&tree_sitter_java::LANGUAGE.into());
        let mut python_parser = Parser::new();
        let _ = python_parser.set_language(&tree_sitter_python::LANGUAGE.into());
        let mut go_parser = Parser::new();
        let _ = go_parser.set_language(&tree_sitter_go::LANGUAGE.into());

        let mut entries = Vec::new();
        for (path, module, lang) in candidates {
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if !passes_keyword_prefilter(&text, lang) {
                continue;
            }
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let rel_path = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");

            let ctx = FileExtractCtx {
                file_path: &path,
                rel_path: &rel_path,
                file_name: &file_name,
                module: &module,
            };
            match lang {
                CandidateLang::Java => {
                    extract_java_endpoints(&mut java_parser, &text, &ctx, &mut entries);
                }
                CandidateLang::Python => {
                    extract_python_endpoints(&mut python_parser, &text, &ctx, &mut entries);
                }
                CandidateLang::Go => {
                    extract_go_endpoints(&mut go_parser, &text, &ctx, &mut entries);
                }
            }
        }

        sort_and_dedup(&mut entries);
        Self {
            root: root_buf,
            entries,
        }
    }

    /// Re-indexes a single modified file and returns a refreshed `EndpointIndex`.
    pub fn with_updated_file(&self, file_path: &Path) -> Self {
        let mut entries: Vec<EndpointEntry> = self
            .entries
            .iter()
            .filter(|e| e.file_path != file_path)
            .cloned()
            .collect();

        if file_path.is_file()
            && let Some(lang) = detect_candidate_lang(file_path)
            && std::fs::metadata(file_path).is_ok_and(|m| m.len() <= MAX_FILE_BYTES)
            && let Ok(text) = std::fs::read_to_string(file_path)
            && passes_keyword_prefilter(&text, lang)
        {
            let module = nearest_module_name(&self.root, file_path);
            let file_name = file_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let rel_path = file_path
                .strip_prefix(&self.root)
                .unwrap_or(file_path)
                .to_string_lossy()
                .replace('\\', "/");
            let ctx = FileExtractCtx {
                file_path,
                rel_path: &rel_path,
                file_name: &file_name,
                module: &module,
            };
            let mut parser = Parser::new();
            match lang {
                CandidateLang::Java => {
                    let _ = parser.set_language(&tree_sitter_java::LANGUAGE.into());
                    extract_java_endpoints(&mut parser, &text, &ctx, &mut entries);
                }
                CandidateLang::Python => {
                    let _ = parser.set_language(&tree_sitter_python::LANGUAGE.into());
                    extract_python_endpoints(&mut parser, &text, &ctx, &mut entries);
                }
                CandidateLang::Go => {
                    let _ = parser.set_language(&tree_sitter_go::LANGUAGE.into());
                    extract_go_endpoints(&mut parser, &text, &ctx, &mut entries);
                }
            }
        }

        sort_and_dedup(&mut entries);
        Self {
            root: self.root.clone(),
            entries,
        }
    }

    /// Searches indexed endpoints with IDEA-style URL + optional HTTP method ranking.
    ///
    /// Examples:
    /// - `""` -> first `limit` endpoints sorted by path
    /// - `"/openapi/detection"` -> prefix/substring matches on path
    /// - `"POST imageCheck"` -> filters to `POST` endpoints matching `imageCheck`
    /// - `"imageCheck"` -> matches path, handler, file name, or module
    pub fn search(&self, query: &str, limit: usize) -> Vec<EndpointEntry> {
        if limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.entries.iter().take(limit).cloned().collect();
        }

        let (method_filter, needle) = split_method_prefix(trimmed);
        let needle_lower = needle.to_ascii_lowercase();
        let needle_tokens: Vec<&str> = needle_lower
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .collect();

        let mut scored: Vec<(i32, usize)> = Vec::new();
        for (idx, ep) in self.entries.iter().enumerate() {
            if let Some(m) = method_filter
                && ep.method != m
                && ep.method != HttpMethod::Any
            {
                continue;
            }
            if needle_tokens.is_empty() {
                scored.push((100, idx));
                continue;
            }
            if let Some(score) = score_endpoint(ep, &needle_lower, &needle_tokens) {
                scored.push((score, idx));
            }
        }

        scored.sort_by(|(sa, ia), (sb, ib)| {
            sb.cmp(sa)
                .then_with(|| self.entries[*ia].path.len().cmp(&self.entries[*ib].path.len()))
                .then_with(|| self.entries[*ia].path.cmp(&self.entries[*ib].path))
                .then_with(|| self.entries[*ia].method.cmp(&self.entries[*ib].method))
        });

        scored
            .into_iter()
            .take(limit)
            .map(|(_, idx)| self.entries[idx].clone())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateLang {
    Java,
    Python,
    Go,
}

struct FileExtractCtx<'a> {
    file_path: &'a Path,
    rel_path: &'a str,
    file_name: &'a str,
    module: &'a str,
}

fn detect_candidate_lang(path: &Path) -> Option<CandidateLang> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("java") {
        Some(CandidateLang::Java)
    } else if ext.eq_ignore_ascii_case("py") {
        Some(CandidateLang::Python)
    } else if ext.eq_ignore_ascii_case("go") {
        Some(CandidateLang::Go)
    } else {
        None
    }
}

fn passes_keyword_prefilter(text: &str, lang: CandidateLang) -> bool {
    match lang {
        CandidateLang::Java => {
            let has_spring = text.contains("RequestMapping")
                || text.contains("GetMapping")
                || text.contains("PostMapping")
                || text.contains("PutMapping")
                || text.contains("DeleteMapping")
                || text.contains("PatchMapping");
            let has_jaxrs = (text.contains("jakarta.ws.rs") || text.contains("javax.ws.rs"))
                && text.contains("@Path");
            has_spring || has_jaxrs
        }
        CandidateLang::Python => {
            let has_framework = text.contains("fastapi")
                || text.contains("FastAPI")
                || text.contains("APIRouter")
                || text.contains("flask")
                || text.contains("Flask")
                || text.contains("Blueprint");
            let has_route = text.contains(".get(")
                || text.contains(".post(")
                || text.contains(".put(")
                || text.contains(".delete(")
                || text.contains(".patch(")
                || text.contains(".route(")
                || text.contains(".api_route(");
            has_framework && has_route
        }
        CandidateLang::Go => {
            text.contains(".GET(")
                || text.contains(".POST(")
                || text.contains(".PUT(")
                || text.contains(".DELETE(")
                || text.contains(".PATCH(")
                || text.contains(".HEAD(")
                || text.contains(".OPTIONS(")
                || text.contains(".Any(")
                || text.contains(".Handle(")
                || text.contains(".HandleFunc(")
        }
    }
}

fn collect_candidates(
    dir: &Path,
    current_module: &str,
    out: &mut Vec<(PathBuf, String, CandidateLang)>,
) {
    if out.len() >= MAX_CANDIDATE_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };

    let mut subdirs = Vec::new();
    let mut files = Vec::new();
    let mut has_module_marker = false;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if SKIPPED_DIRS.iter().any(|s| *s == name_str) {
                continue;
            }
            subdirs.push(path);
        } else if ft.is_file() {
            if MODULE_MARKERS.iter().any(|m| *m == name_str) {
                has_module_marker = true;
            }
            if let Some(lang) = detect_candidate_lang(&path)
                && entry.metadata().is_ok_and(|m| m.len() <= MAX_FILE_BYTES)
            {
                files.push((path, lang));
            }
        }
    }

    let module = if has_module_marker {
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| current_module.to_owned())
    } else {
        current_module.to_owned()
    };

    for (path, lang) in files {
        if out.len() >= MAX_CANDIDATE_FILES {
            return;
        }
        out.push((path, module.clone(), lang));
    }
    for sub in subdirs {
        collect_candidates(&sub, &module, out);
    }
}

fn nearest_module_name(root: &Path, file_path: &Path) -> String {
    let mut cur = file_path.parent();
    while let Some(dir) = cur {
        if MODULE_MARKERS.iter().any(|m| dir.join(m).is_file())
            && let Some(name) = dir.file_name()
        {
            return name.to_string_lossy().into_owned();
        }
        if dir == root {
            break;
        }
        cur = dir.parent();
    }
    root.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn sort_and_dedup(entries: &mut Vec<EndpointEntry>) {
    entries.sort_by(|a, b| {
        a.path
            .cmp(&b.path)
            .then_with(|| a.method.cmp(&b.method))
            .then_with(|| a.file_path.cmp(&b.file_path))
            .then_with(|| a.line.cmp(&b.line))
    });
    entries.dedup_by(|a, b| {
        a.path == b.path
            && a.method == b.method
            && a.file_path == b.file_path
            && a.line == b.line
    });
}

fn split_method_prefix(query: &str) -> (Option<HttpMethod>, &str) {
    let mut parts = query.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or_default();
    if let Some(rest) = parts.next()
        && let Some(method) = HttpMethod::parse_token(first)
    {
        return (Some(method), rest.trim());
    }
    if parts.next().is_none()
        && let Some(method) = HttpMethod::parse_token(first)
    {
        return (Some(method), "");
    }
    (None, query)
}

fn score_endpoint(ep: &EndpointEntry, full_lower: &str, tokens: &[&str]) -> Option<i32> {
    let path_lower = ep.path.to_ascii_lowercase();
    let handler_lower = ep.handler.to_ascii_lowercase();
    let file_lower = ep.file_name.to_ascii_lowercase();
    let module_lower = ep.module.to_ascii_lowercase();

    // Multi-token query: every token must match somewhere in path/handler/file/module/method.
    if tokens.len() > 1 {
        let method_lower = ep.method.as_str().to_ascii_lowercase();
        let mut total = 0;
        for tok in tokens {
            if path_lower.contains(tok) {
                total += 60;
            } else if handler_lower.contains(tok) || file_lower.contains(tok) {
                total += 35;
            } else if module_lower.contains(tok) || method_lower == *tok {
                total += 20;
            } else if subsequence_match(&path_lower, tok) {
                total += 15;
            } else {
                return None;
            }
        }
        return Some(total);
    }

    let q = full_lower;
    let q_no_slash = q.trim_start_matches('/');
    let path_no_slash = path_lower.trim_start_matches('/');

    if path_lower == q || (!q_no_slash.is_empty() && path_no_slash == q_no_slash) {
        return Some(1000);
    }
    if path_lower.starts_with(q) || (!q_no_slash.is_empty() && path_no_slash.starts_with(q_no_slash))
    {
        return Some(850);
    }
    if let Some(pos) = path_lower.find(q) {
        // Segment boundary match (right after `/`) scores higher than mid-word match.
        let bonus = if pos == 0 || path_lower.as_bytes().get(pos - 1) == Some(&b'/') {
            80
        } else {
            0
        };
        return Some(700 + bonus - (pos as i32).min(100));
    }
    if handler_lower.contains(q) {
        return Some(520);
    }
    if file_lower.contains(q) {
        return Some(460);
    }
    if module_lower.contains(q) {
        return Some(380);
    }
    if subsequence_match(&path_lower, q) {
        return Some(300);
    }
    None
}

fn subsequence_match(haystack: &str, needle: &str) -> bool {
    let mut h_chars = haystack.chars();
    for nc in needle.chars() {
        if !h_chars.any(|hc| hc == nc) {
            return false;
        }
    }
    true
}

fn join_url_paths(prefix: &str, suffix: &str) -> String {
    let p = prefix.trim();
    let s = suffix.trim();
    let mut parts: Vec<&str> = Vec::new();
    for seg in p.split('/').chain(s.split('/')) {
        let seg = seg.trim();
        if !seg.is_empty() {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    source.get(node.byte_range()).unwrap_or_default()
}

fn utf16_col_for_node(node: Node<'_>, source: &str) -> (u32, u32) {
    let start = node.start_position();
    let line = start.row as u32;
    let byte_start = node.start_byte();
    let line_start = source[..byte_start]
        .rfind('\n')
        .map(|idx| idx + 1)
        .unwrap_or(0);
    let col = source[line_start..byte_start].encode_utf16().count() as u32;
    (line, col)
}

fn unquote_string_literal(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() >= 6 && (s.starts_with("\"\"\"") && s.ends_with("\"\"\"") || s.starts_with("'''") && s.ends_with("'''")) {
        return Some(s[3..s.len() - 3].to_owned());
    }
    // Python prefixed strings like r"/api" or f"/api/{id}" or u"/api"
    let stripped = s.trim_start_matches(['r', 'R', 'u', 'U', 'b', 'B', 'f', 'F']);
    if stripped.len() >= 2 {
        let first = stripped.as_bytes()[0];
        let last = stripped.as_bytes()[stripped.len() - 1];
        if (first == b'"' && last == b'"')
            || (first == b'\'' && last == b'\'')
            || (first == b'`' && last == b'`')
        {
            return Some(stripped[1..stripped.len() - 1].to_owned());
        }
    }
    None
}

// ============================================================================
// Java (Spring Web + JAX-RS)
// ============================================================================

fn extract_java_endpoints(
    parser: &mut Parser,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    out: &mut Vec<EndpointEntry>,
) {
    let Some(tree) = parser.parse(source, None) else {
        return;
    };
    let root = tree.root_node();
    let mut constants = HashMap::new();
    collect_java_constants(root, source, &mut constants);

    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        visit_java_type(child, source, ctx, &constants, out);
    }
}

fn collect_java_constants(node: Node<'_>, source: &str, constants: &mut HashMap<String, String>) {
    if node.kind() == "field_declaration" || node.kind() == "constant_declaration" {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "variable_declarator"
                && let Some(name_node) = child.child_by_field_name("name")
                && let Some(val_node) = child.child_by_field_name("value")
                && let Some(val) = eval_java_string_expr(val_node, source, constants)
            {
                constants.insert(node_text(name_node, source).to_owned(), val);
            }
        }
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_java_constants(child, source, constants);
    }
}

fn visit_java_type(
    node: Node<'_>,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    constants: &HashMap<String, String>,
    out: &mut Vec<EndpointEntry>,
) {
    let kind = node.kind();
    if kind != "class_declaration" && kind != "interface_declaration" {
        return;
    }

    let type_name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, source))
        .unwrap_or_default();

    let mut class_spring_paths: Vec<String> = Vec::new();
    let mut class_jaxrs_paths: Vec<String> = Vec::new();

    if let Some(mods) = find_child_of_kind(node, "modifiers") {
        let mut mc = mods.walk();
        for ann in mods.children(&mut mc) {
            let Some(ann_name) = java_annotation_simple_name(ann, source) else {
                continue;
            };
            match ann_name.as_str() {
                "RequestMapping" => {
                    class_spring_paths.extend(extract_java_mapping_paths(ann, source, constants));
                }
                "FeignClient" => {
                    class_spring_paths.extend(extract_java_named_attr_paths(
                        ann,
                        source,
                        constants,
                        &["path"],
                    ));
                }
                "Path" => {
                    class_jaxrs_paths.extend(extract_java_mapping_paths(ann, source, constants));
                }
                _ => {}
            }
        }
    }

    if class_spring_paths.is_empty() {
        class_spring_paths.push(String::new());
    }
    if class_jaxrs_paths.is_empty() {
        class_jaxrs_paths.push(String::new());
    }

    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    let mut bc = body.walk();
    for member in body.children(&mut bc) {
        match member.kind() {
            "class_declaration" | "interface_declaration" => {
                visit_java_type(member, source, ctx, constants, out);
            }
            "method_declaration" => {
                extract_java_method_endpoints(
                    member,
                    type_name,
                    &class_spring_paths,
                    &class_jaxrs_paths,
                    source,
                    ctx,
                    constants,
                    out,
                );
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_java_method_endpoints(
    method_node: Node<'_>,
    type_name: &str,
    class_spring_paths: &[String],
    class_jaxrs_paths: &[String],
    source: &str,
    ctx: &FileExtractCtx<'_>,
    constants: &HashMap<String, String>,
    out: &mut Vec<EndpointEntry>,
) {
    let Some(mods) = find_child_of_kind(method_node, "modifiers") else {
        return;
    };
    let name_node = method_node
        .child_by_field_name("name")
        .unwrap_or(method_node);
    let method_name = node_text(name_node, source);
    let handler = if type_name.is_empty() {
        method_name.to_owned()
    } else {
        format!("{type_name}.{method_name}")
    };
    let (line, col) = utf16_col_for_node(name_node, source);

    let mut jaxrs_methods: Vec<HttpMethod> = Vec::new();
    let mut jaxrs_paths: Vec<String> = Vec::new();

    let mut mc = mods.walk();
    for ann in mods.children(&mut mc) {
        let Some(ann_name) = java_annotation_simple_name(ann, source) else {
            continue;
        };
        let spring_methods: Option<Vec<HttpMethod>> = match ann_name.as_str() {
            "GetMapping" => Some(vec![HttpMethod::Get]),
            "PostMapping" => Some(vec![HttpMethod::Post]),
            "PutMapping" => Some(vec![HttpMethod::Put]),
            "DeleteMapping" => Some(vec![HttpMethod::Delete]),
            "PatchMapping" => Some(vec![HttpMethod::Patch]),
            "RequestMapping" => Some(extract_java_request_methods(ann, source)),
            _ => None,
        };
        if let Some(methods) = spring_methods {
            let mut m_paths = extract_java_mapping_paths(ann, source, constants);
            if m_paths.is_empty() {
                m_paths.push(String::new());
            }
            for cp in class_spring_paths {
                for mp in &m_paths {
                    let full_path = join_url_paths(cp, mp);
                    for &http_method in &methods {
                        out.push(EndpointEntry {
                            method: http_method,
                            path: full_path.clone(),
                            handler: handler.clone(),
                            file_name: ctx.file_name.to_owned(),
                            module: ctx.module.to_owned(),
                            file_path: ctx.file_path.to_path_buf(),
                            rel_path: ctx.rel_path.to_owned(),
                            line,
                            col,
                            framework: EndpointFramework::Spring,
                        });
                    }
                }
            }
            continue;
        }

        // JAX-RS annotations
        match ann_name.as_str() {
            "GET" => jaxrs_methods.push(HttpMethod::Get),
            "POST" => jaxrs_methods.push(HttpMethod::Post),
            "PUT" => jaxrs_methods.push(HttpMethod::Put),
            "DELETE" => jaxrs_methods.push(HttpMethod::Delete),
            "PATCH" => jaxrs_methods.push(HttpMethod::Patch),
            "HEAD" => jaxrs_methods.push(HttpMethod::Head),
            "OPTIONS" => jaxrs_methods.push(HttpMethod::Options),
            "Path" => jaxrs_paths.extend(extract_java_mapping_paths(ann, source, constants)),
            _ => {}
        }
    }

    if !jaxrs_methods.is_empty() {
        if jaxrs_paths.is_empty() {
            jaxrs_paths.push(String::new());
        }
        for cp in class_jaxrs_paths {
            for mp in &jaxrs_paths {
                let full_path = join_url_paths(cp, mp);
                for &http_method in &jaxrs_methods {
                    out.push(EndpointEntry {
                        method: http_method,
                        path: full_path.clone(),
                        handler: handler.clone(),
                        file_name: ctx.file_name.to_owned(),
                        module: ctx.module.to_owned(),
                        file_path: ctx.file_path.to_path_buf(),
                        rel_path: ctx.rel_path.to_owned(),
                        line,
                        col,
                        framework: EndpointFramework::JaxRs,
                    });
                }
            }
        }
    }
}

fn find_child_of_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut c = node.walk();
    node.children(&mut c).find(|ch| ch.kind() == kind)
}

fn java_annotation_simple_name(ann: Node<'_>, source: &str) -> Option<String> {
    if ann.kind() != "annotation" && ann.kind() != "marker_annotation" {
        return None;
    }
    let name_node = ann.child_by_field_name("name")?;
    let raw = node_text(name_node, source);
    Some(raw.rsplit('.').next().unwrap_or(raw).to_owned())
}

fn extract_java_mapping_paths(
    ann: Node<'_>,
    source: &str,
    constants: &HashMap<String, String>,
) -> Vec<String> {
    extract_java_named_attr_paths(ann, source, constants, &["value", "path"])
}

fn extract_java_named_attr_paths(
    ann: Node<'_>,
    source: &str,
    constants: &HashMap<String, String>,
    attr_names: &[&str],
) -> Vec<String> {
    let Some(args) = ann.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    let mut cursor = args.walk();
    let mut saw_named_pair = false;

    for child in args.children(&mut cursor) {
        if child.kind() == "element_value_pair" {
            saw_named_pair = true;
            let key = child
                .child_by_field_name("key")
                .map(|k| node_text(k, source))
                .unwrap_or_default();
            if attr_names.contains(&key)
                && let Some(val) = child.child_by_field_name("value")
            {
                collect_java_string_values(val, source, constants, &mut paths);
            }
        }
    }

    if !saw_named_pair && attr_names.contains(&"value") {
        let mut cursor = args.walk();
        for child in args.children(&mut cursor) {
            if matches!(child.kind(), "(" | ")" | ",") {
                continue;
            }
            collect_java_string_values(child, source, constants, &mut paths);
        }
    }
    paths
}

fn collect_java_string_values(
    node: Node<'_>,
    source: &str,
    constants: &HashMap<String, String>,
    out: &mut Vec<String>,
) {
    if node.kind() == "element_value_array_initializer" || node.kind() == "array_initializer" {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if matches!(child.kind(), "{" | "}" | ",") {
                continue;
            }
            if let Some(s) = eval_java_string_expr(child, source, constants) {
                out.push(s);
            }
        }
    } else if let Some(s) = eval_java_string_expr(node, source, constants) {
        out.push(s);
    }
}

fn eval_java_string_expr(
    node: Node<'_>,
    source: &str,
    constants: &HashMap<String, String>,
) -> Option<String> {
    match node.kind() {
        "string_literal" => unquote_string_literal(node_text(node, source)),
        "identifier" => constants.get(node_text(node, source)).cloned(),
        "field_access" => {
            let field = node.child_by_field_name("field")?;
            constants.get(node_text(field, source)).cloned()
        }
        "binary_expression" => {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            let l = eval_java_string_expr(left, source, constants)?;
            let r = eval_java_string_expr(right, source, constants)?;
            Some(format!("{l}{r}"))
        }
        "parenthesized_expression" => {
            let mut c = node.walk();
            for ch in node.children(&mut c) {
                if !matches!(ch.kind(), "(" | ")") {
                    return eval_java_string_expr(ch, source, constants);
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_java_request_methods(ann: Node<'_>, source: &str) -> Vec<HttpMethod> {
    let Some(args) = ann.child_by_field_name("arguments") else {
        return vec![HttpMethod::Any];
    };
    let mut methods = Vec::new();
    let mut cursor = args.walk();
    for child in args.children(&mut cursor) {
        if child.kind() == "element_value_pair"
            && child
                .child_by_field_name("key")
                .is_some_and(|k| node_text(k, source) == "method")
            && let Some(val) = child.child_by_field_name("value")
        {
            collect_java_http_methods(val, source, &mut methods);
        }
    }
    if methods.is_empty() {
        vec![HttpMethod::Any]
    } else {
        methods
    }
}

fn collect_java_http_methods(node: Node<'_>, source: &str, out: &mut Vec<HttpMethod>) {
    let text = node_text(node, source);
    for token in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some(m) = HttpMethod::parse_token(token)
            && m != HttpMethod::Any
            && !out.contains(&m)
        {
            out.push(m);
        }
    }
}

// ============================================================================
// Python (FastAPI + Flask)
// ============================================================================

fn extract_python_endpoints(
    parser: &mut Parser,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    out: &mut Vec<EndpointEntry>,
) {
    let Some(tree) = parser.parse(source, None) else {
        return;
    };
    let root = tree.root_node();

    let mut constants: HashMap<String, String> = HashMap::new();
    let mut router_prefixes: HashMap<String, (String, EndpointFramework)> = HashMap::new();
    collect_python_prefixes_and_constants(root, source, &mut constants, &mut router_prefixes);

    let default_fw = if source.contains("fastapi") || source.contains("FastAPI") || source.contains("APIRouter") {
        EndpointFramework::FastApi
    } else {
        EndpointFramework::Flask
    };

    visit_python_routes(root, source, ctx, &constants, &router_prefixes, default_fw, out);
}

fn collect_python_prefixes_and_constants(
    node: Node<'_>,
    source: &str,
    constants: &mut HashMap<String, String>,
    router_prefixes: &mut HashMap<String, (String, EndpointFramework)>,
) {
    if node.kind() == "assignment"
        && let Some(left) = node.child_by_field_name("left")
        && left.kind() == "identifier"
        && let Some(right) = node.child_by_field_name("right")
    {
        let var_name = node_text(left, source).to_owned();
        if right.kind() == "string"
            && let Some(val) = unquote_string_literal(node_text(right, source))
        {
            constants.insert(var_name, val);
        } else if right.kind() == "call"
            && let Some(func) = right.child_by_field_name("function")
        {
            let callee = node_text(func, source);
            let callee_short = callee.rsplit('.').next().unwrap_or(callee);
            if callee_short == "APIRouter" {
                let prefix = python_call_keyword_string(right, source, "prefix", constants)
                    .unwrap_or_default();
                router_prefixes.insert(var_name, (prefix, EndpointFramework::FastApi));
            } else if callee_short == "Blueprint" {
                let prefix = python_call_keyword_string(right, source, "url_prefix", constants)
                    .unwrap_or_default();
                router_prefixes.insert(var_name, (prefix, EndpointFramework::Flask));
            } else if callee_short == "FastAPI" {
                router_prefixes.insert(var_name, (String::new(), EndpointFramework::FastApi));
            } else if callee_short == "Flask" {
                router_prefixes.insert(var_name, (String::new(), EndpointFramework::Flask));
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_python_prefixes_and_constants(child, source, constants, router_prefixes);
    }
}

fn visit_python_routes(
    node: Node<'_>,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    constants: &HashMap<String, String>,
    router_prefixes: &HashMap<String, (String, EndpointFramework)>,
    default_fw: EndpointFramework,
    out: &mut Vec<EndpointEntry>,
) {
    if node.kind() == "decorated_definition" {
        let def_node = node.child_by_field_name("definition");
        let name_node = def_node.and_then(|d| d.child_by_field_name("name")).unwrap_or(node);
        let handler = node_text(name_node, source).to_owned();
        let (line, col) = utf16_col_for_node(name_node, source);

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() != "decorator" {
                continue;
            }
            let Some(call) = find_child_of_kind(child, "call") else {
                continue;
            };
            let Some(func) = call.child_by_field_name("function") else {
                continue;
            };
            if func.kind() != "attribute" {
                continue;
            }
            let receiver = func
                .child_by_field_name("object")
                .map(|o| node_text(o, source))
                .unwrap_or_default();
            let attr = func
                .child_by_field_name("attribute")
                .map(|a| node_text(a, source))
                .unwrap_or_default();

            let (methods, is_route_call) = match attr {
                "get" => (vec![HttpMethod::Get], true),
                "post" => (vec![HttpMethod::Post], true),
                "put" => (vec![HttpMethod::Put], true),
                "delete" => (vec![HttpMethod::Delete], true),
                "patch" => (vec![HttpMethod::Patch], true),
                "head" => (vec![HttpMethod::Head], true),
                "options" => (vec![HttpMethod::Options], true),
                "route" | "api_route" => {
                    let ms = python_call_methods_arg(call, source);
                    (
                        if ms.is_empty() {
                            vec![HttpMethod::Get]
                        } else {
                            ms
                        },
                        true,
                    )
                }
                _ => (Vec::new(), false),
            };
            if !is_route_call {
                continue;
            }

            let route_path = python_call_first_or_kw_string(call, source, &["path", "rule"], constants)
                .unwrap_or_default();
            let (prefix, fw) = router_prefixes
                .get(receiver)
                .map(|(p, f)| (p.as_str(), *f))
                .unwrap_or(("", default_fw));
            let full_path = join_url_paths(prefix, &route_path);

            for method in methods {
                out.push(EndpointEntry {
                    method,
                    path: full_path.clone(),
                    handler: handler.clone(),
                    file_name: ctx.file_name.to_owned(),
                    module: ctx.module.to_owned(),
                    file_path: ctx.file_path.to_path_buf(),
                    rel_path: ctx.rel_path.to_owned(),
                    line,
                    col,
                    framework: fw,
                });
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        visit_python_routes(child, source, ctx, constants, router_prefixes, default_fw, out);
    }
}

fn python_eval_string(node: Node<'_>, source: &str, constants: &HashMap<String, String>) -> Option<String> {
    match node.kind() {
        "string" => unquote_string_literal(node_text(node, source)),
        "identifier" => constants.get(node_text(node, source)).cloned(),
        "binary_operator" => {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            Some(format!(
                "{}{}",
                python_eval_string(left, source, constants)?,
                python_eval_string(right, source, constants)?
            ))
        }
        _ => None,
    }
}

fn python_call_keyword_string(
    call: Node<'_>,
    source: &str,
    kw_name: &str,
    constants: &HashMap<String, String>,
) -> Option<String> {
    let args = call.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    for arg in args.children(&mut cursor) {
        if arg.kind() == "keyword_argument"
            && arg
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, source) == kw_name)
            && let Some(val) = arg.child_by_field_name("value")
        {
            return python_eval_string(val, source, constants);
        }
    }
    None
}

fn python_call_first_or_kw_string(
    call: Node<'_>,
    source: &str,
    kw_names: &[&str],
    constants: &HashMap<String, String>,
) -> Option<String> {
    let args = call.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    for arg in args.children(&mut cursor) {
        if matches!(arg.kind(), "(" | ")" | ",") {
            continue;
        }
        if arg.kind() == "keyword_argument" {
            if let Some(name) = arg.child_by_field_name("name")
                && kw_names.contains(&node_text(name, source))
                && let Some(val) = arg.child_by_field_name("value")
            {
                return python_eval_string(val, source, constants);
            }
        } else if let Some(val) = python_eval_string(arg, source, constants) {
            return Some(val);
        }
    }
    None
}

fn python_call_methods_arg(call: Node<'_>, source: &str) -> Vec<HttpMethod> {
    let Some(args) = call.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cursor = args.walk();
    for arg in args.children(&mut cursor) {
        if arg.kind() == "keyword_argument"
            && arg
                .child_by_field_name("name")
                .is_some_and(|n| node_text(n, source) == "methods")
            && let Some(val) = arg.child_by_field_name("value")
        {
            let text = node_text(val, source);
            for tok in text.split(|c: char| !c.is_ascii_alphanumeric()) {
                if let Some(m) = HttpMethod::parse_token(tok)
                    && m != HttpMethod::Any
                    && !out.contains(&m)
                {
                    out.push(m);
                }
            }
        }
    }
    out
}

// ============================================================================
// Go (Gin / Echo / net/http)
// ============================================================================

fn extract_go_endpoints(
    parser: &mut Parser,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    out: &mut Vec<EndpointEntry>,
) {
    let Some(tree) = parser.parse(source, None) else {
        return;
    };
    let root = tree.root_node();
    let mut group_prefixes: HashMap<String, String> = HashMap::new();
    visit_go_node(root, source, ctx, &mut group_prefixes, out);
}

fn visit_go_node(
    node: Node<'_>,
    source: &str,
    ctx: &FileExtractCtx<'_>,
    group_prefixes: &mut HashMap<String, String>,
    out: &mut Vec<EndpointEntry>,
) {
    // Track `g := r.Group("/api")` / `g = r.Group("/api")`
    if (node.kind() == "short_var_declaration" || node.kind() == "assignment_statement")
        && let Some(left) = node.child_by_field_name("left")
        && let Some(right) = node.child_by_field_name("right")
        && let Some(lhs_ident) = first_named_child(left)
        && lhs_ident.kind() == "identifier"
        && let Some(rhs_call) = first_named_child(right)
        && rhs_call.kind() == "call_expression"
        && let Some((recv, method_name)) = go_selector_call(rhs_call, source)
        && method_name == "Group"
        && let Some(group_path) = go_call_string_arg(rhs_call, source, 0)
    {
        let parent_prefix = group_prefixes.get(recv).map(String::as_str).unwrap_or("");
        let combined = join_url_paths(parent_prefix, &group_path);
        group_prefixes.insert(node_text(lhs_ident, source).to_owned(), combined);
    }

    if node.kind() == "call_expression"
        && let Some((recv, method_name)) = go_selector_call(node, source)
    {
        let prefix = group_prefixes.get(recv).map(String::as_str).unwrap_or("");
        let (line, col) = utf16_col_for_node(node, source);

        match method_name {
            "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" | "OPTIONS" | "Any" => {
                if let Some(route_path) = go_call_string_arg(node, source, 0)
                    && let Some(http_method) = HttpMethod::parse_token(method_name)
                {
                    let handler = go_call_arg_summary(node, source, 1)
                        .unwrap_or_else(|| format!("{recv}.{method_name}"));
                    out.push(EndpointEntry {
                        method: http_method,
                        path: join_url_paths(prefix, &route_path),
                        handler,
                        file_name: ctx.file_name.to_owned(),
                        module: ctx.module.to_owned(),
                        file_path: ctx.file_path.to_path_buf(),
                        rel_path: ctx.rel_path.to_owned(),
                        line,
                        col,
                        framework: EndpointFramework::GoHttp,
                    });
                }
            }
            "Handle" => {
                // Gin: `r.Handle("POST", "/path", handler)` vs net/http: `mux.Handle("/path", handler)`
                if let Some(arg0) = go_call_string_arg(node, source, 0) {
                    if let Some(http_method) = HttpMethod::parse_token(&arg0)
                        && let Some(route_path) = go_call_string_arg(node, source, 1)
                    {
                        let handler = go_call_arg_summary(node, source, 2)
                            .unwrap_or_else(|| "Handle".to_owned());
                        out.push(EndpointEntry {
                            method: http_method,
                            path: join_url_paths(prefix, &route_path),
                            handler,
                            file_name: ctx.file_name.to_owned(),
                            module: ctx.module.to_owned(),
                            file_path: ctx.file_path.to_path_buf(),
                            rel_path: ctx.rel_path.to_owned(),
                            line,
                            col,
                            framework: EndpointFramework::GoHttp,
                        });
                    } else {
                        let (http_method, route_path) = parse_go_net_http_pattern(&arg0);
                        let handler = go_call_arg_summary(node, source, 1)
                            .unwrap_or_else(|| "Handle".to_owned());
                        out.push(EndpointEntry {
                            method: http_method,
                            path: join_url_paths(prefix, route_path),
                            handler,
                            file_name: ctx.file_name.to_owned(),
                            module: ctx.module.to_owned(),
                            file_path: ctx.file_path.to_path_buf(),
                            rel_path: ctx.rel_path.to_owned(),
                            line,
                            col,
                            framework: EndpointFramework::GoHttp,
                        });
                    }
                }
            }
            "HandleFunc" => {
                if let Some(pattern) = go_call_string_arg(node, source, 0) {
                    let (http_method, route_path) = parse_go_net_http_pattern(&pattern);
                    let handler = go_call_arg_summary(node, source, 1)
                        .unwrap_or_else(|| "HandleFunc".to_owned());
                    out.push(EndpointEntry {
                        method: http_method,
                        path: join_url_paths(prefix, route_path),
                        handler,
                        file_name: ctx.file_name.to_owned(),
                        module: ctx.module.to_owned(),
                        file_path: ctx.file_path.to_path_buf(),
                        rel_path: ctx.rel_path.to_owned(),
                        line,
                        col,
                        framework: EndpointFramework::GoHttp,
                    });
                }
            }
            _ => {}
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        visit_go_node(child, source, ctx, group_prefixes, out);
    }
}

fn first_named_child(node: Node<'_>) -> Option<Node<'_>> {
    let mut c = node.walk();
    node.named_children(&mut c).next()
}

fn go_selector_call<'a>(call: Node<'_>, source: &'a str) -> Option<(&'a str, &'a str)> {
    let func = call.child_by_field_name("function")?;
    if func.kind() != "selector_expression" {
        return None;
    }
    let operand = func.child_by_field_name("operand")?;
    let field = func.child_by_field_name("field")?;
    Some((node_text(operand, source), node_text(field, source)))
}

fn go_call_nth_arg(call: Node<'_>, idx: usize) -> Option<Node<'_>> {
    let args = call.child_by_field_name("arguments")?;
    let mut c = args.walk();
    args.named_children(&mut c).nth(idx)
}

fn go_call_string_arg(call: Node<'_>, source: &str, idx: usize) -> Option<String> {
    let arg = go_call_nth_arg(call, idx)?;
    if matches!(arg.kind(), "interpreted_string_literal" | "raw_string_literal") {
        unquote_string_literal(node_text(arg, source))
    } else {
        None
    }
}

fn go_call_arg_summary(call: Node<'_>, source: &str, idx: usize) -> Option<String> {
    let arg = go_call_nth_arg(call, idx)?;
    match arg.kind() {
        "identifier" | "selector_expression" => Some(node_text(arg, source).to_owned()),
        "func_literal" => Some("func(...)".to_owned()),
        _ => None,
    }
}

/// Parses Go 1.22+ ServeMux pattern like `"POST /items/{id}"` or classic `"/items"`.
fn parse_go_net_http_pattern(pattern: &str) -> (HttpMethod, &str) {
    let trimmed = pattern.trim();
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace)
        && let Some(m) = HttpMethod::parse_token(first)
    {
        return (m, rest.trim());
    }
    (HttpMethod::Any, trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_spring_boot_and_feign_routes_with_constants_and_modules() {
        let dir = tempfile::tempdir().unwrap();
        let mod_dir = dir.path().join("ruijian-finance-platform");
        let java_dir = mod_dir.join("src/main/java/com/ruijian/openapi");
        std::fs::create_dir_all(&java_dir).unwrap();
        std::fs::write(mod_dir.join("pom.xml"), "<project/>").unwrap();
        std::fs::write(
            java_dir.join("DetectionOpenapiController.java"),
            r#"
package com.ruijian.openapi;

import org.springframework.web.bind.annotation.*;

@RestController
@RequestMapping("/openapi/detection")
public class DetectionOpenapiController {
    private static final String VIDEO = "/videoCheck";

    @PostMapping("/imageCheck")
    public Object imageCheck() { return null; }

    @RequestMapping(value = VIDEO, method = {RequestMethod.POST, RequestMethod.GET})
    public Object videoCheck() { return null; }

    @GetMapping
    public Object rootHealth() { return null; }
}
"#,
        )
        .unwrap();

        let idx = EndpointIndex::scan(dir.path());
        assert_eq!(idx.len(), 4);

        let post_img = idx.search("/openapi/detection/imageCheck", 10);
        assert_eq!(post_img.len(), 1);
        assert_eq!(post_img[0].method, HttpMethod::Post);
        assert_eq!(post_img[0].path, "/openapi/detection/imageCheck");
        assert_eq!(post_img[0].module, "ruijian-finance-platform");
        assert_eq!(post_img[0].file_name, "DetectionOpenapiController.java");
        assert_eq!(post_img[0].handler, "DetectionOpenapiController.imageCheck");
        assert_eq!(post_img[0].line, 11);

        let method_filtered = idx.search("POST videoCheck", 10);
        assert_eq!(method_filtered.len(), 1);
        assert_eq!(method_filtered[0].method, HttpMethod::Post);
        assert_eq!(method_filtered[0].path, "/openapi/detection/videoCheck");

        let root_get = idx.search("GET /openapi/detection", 10);
        assert!(root_get.iter().any(|e| e.path == "/openapi/detection" && e.method == HttpMethod::Get));
    }

    #[test]
    fn extracts_fastapi_and_flask_routes_with_prefixes() {
        let dir = tempfile::tempdir().unwrap();
        let py_dir = dir.path().join("ai-service");
        std::fs::create_dir_all(&py_dir).unwrap();
        std::fs::write(py_dir.join("pyproject.toml"), "[project]\nname='ai'\n").unwrap();
        std::fs::write(
            py_dir.join("router.py"),
            r#"
from fastapi import APIRouter

router = APIRouter(prefix="/api/v1/items")

@router.get("/{item_id}")
async def get_item(item_id: int):
    return {}

@router.api_route("/batch", methods=["POST", "DELETE"])
def batch_items():
    return {}
"#,
        )
        .unwrap();
        std::fs::write(
            py_dir.join("legacy.py"),
            r#"
from flask import Blueprint

bp = Blueprint("users", __name__, url_prefix="/legacy")

@bp.route("/ping", methods=["GET"])
def ping():
    return "ok"
"#,
        )
        .unwrap();

        let idx = EndpointIndex::scan(dir.path());
        assert_eq!(idx.len(), 4);

        let hits = idx.search("/api/v1/items", 10);
        assert_eq!(hits.len(), 3);
        assert!(hits.iter().any(|e| e.path == "/api/v1/items/{item_id}" && e.method == HttpMethod::Get && e.framework == EndpointFramework::FastApi));
        assert!(hits.iter().any(|e| e.path == "/api/v1/items/batch" && e.method == HttpMethod::Post));
        assert!(hits.iter().any(|e| e.path == "/api/v1/items/batch" && e.method == HttpMethod::Delete));

        let flask = idx.search("/legacy/ping", 10);
        assert_eq!(flask.len(), 1);
        assert_eq!(flask[0].framework, EndpointFramework::Flask);
        assert_eq!(flask[0].module, "ai-service");
    }

    #[test]
    fn extracts_go_gin_groups_and_net_http_routes() {
        let dir = tempfile::tempdir().unwrap();
        let go_dir = dir.path().join("gateway-svc");
        std::fs::create_dir_all(&go_dir).unwrap();
        std::fs::write(go_dir.join("go.mod"), "module gateway-svc\n").unwrap();
        std::fs::write(
            go_dir.join("routes.go"),
            r#"
package main

import "net/http"

func register(r *gin.Engine, mux *http.ServeMux) {
    api := r.Group("/api")
    v1 := api.Group("/v1")
    v1.POST("/orders/create", createOrder)
    v1.GET("/orders/:id", getOrder)
    mux.HandleFunc("DELETE /internal/cache", clearCache)
}
"#,
        )
        .unwrap();

        let idx = EndpointIndex::scan(dir.path());
        assert_eq!(idx.len(), 3);

        let create = idx.search("/api/v1/orders/create", 10);
        assert_eq!(create.len(), 1);
        assert_eq!(create[0].method, HttpMethod::Post);
        assert_eq!(create[0].handler, "createOrder");
        assert_eq!(create[0].module, "gateway-svc");

        let del = idx.search("DELETE /internal/cache", 10);
        assert_eq!(del.len(), 1);
        assert_eq!(del[0].method, HttpMethod::Delete);
        assert_eq!(del[0].handler, "clearCache");
    }

    #[test]
    fn skips_site_packages_and_target_and_supports_incremental_update() {
        let dir = tempfile::tempdir().unwrap();
        let ignored = dir.path().join("venv/lib/site-packages/fastapi");
        std::fs::create_dir_all(&ignored).unwrap();
        std::fs::write(
            ignored.join("demo.py"),
            "from fastapi import FastAPI\napp = FastAPI()\n@app.get('/ignored')\ndef x(): pass\n",
        )
        .unwrap();

        let ctrl = dir.path().join("src/AppController.java");
        std::fs::create_dir_all(ctrl.parent().unwrap()).unwrap();
        std::fs::write(
            &ctrl,
            "@RestController\npublic class AppController {\n  @GetMapping(\"/v1/ping\")\n  public String ping() { return \"ok\"; }\n}\n",
        )
        .unwrap();

        let idx = EndpointIndex::scan(dir.path());
        assert_eq!(idx.len(), 1);
        assert_eq!(idx.search("ignored", 10).len(), 0);

        std::fs::write(
            &ctrl,
            "@RestController\npublic class AppController {\n  @PostMapping(\"/v2/pong\")\n  public String pong() { return \"ok\"; }\n}\n",
        )
        .unwrap();
        let updated = idx.with_updated_file(&ctrl);
        assert_eq!(updated.len(), 1);
        assert_eq!(updated.search("/v1/ping", 10).len(), 0);
        assert_eq!(updated.search("/v2/pong", 10)[0].method, HttpMethod::Post);
    }
}
