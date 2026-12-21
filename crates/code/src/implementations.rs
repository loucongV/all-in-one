//! Structural gutter navigation markers (`I↓` Go to Implementation / `I↑` Go to Super)
//! and workspace-level implementation/super-declaration fallback resolution.
//!
//! Works alongside LSP (`goto_implementation` / `goto_definition`) so Java interfaces,
//! abstract classes, `@Override` methods, Rust traits, TypeScript interfaces, and Go
//! interfaces always show IDEA-style gutter navigation icons and jump reliably even
//! before a language server has finished indexing.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use ide_core::{IpcPath, LanguageId, Location, Pos, Range};
use ide_lsp::path_to_uri_string;

use crate::kernel::identifier_at_pos;

const MAX_SCAN_FILES: usize = 4_000;
const MAX_FILE_BYTES: u64 = 1024 * 1024;
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".idea",
    ".vscode",
    ".worktrees",
    "target",
    "node_modules",
    "build",
    "dist",
    "out",
    ".gradle",
    "__pycache__",
];

/// Direction of an IDEA-style gutter navigation icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GutterNavDirection {
    /// Downward arrow (`I↓`): jump from interface / trait / abstract method to concrete implementation(s).
    ToImplementations,
    /// Upward arrow (`I↑`): jump from implementing / `@Override` method or class up to interface / super declaration.
    ToSuper,
}

/// A single navigable declaration on a source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GutterNavMarker {
    /// 0-based buffer row.
    pub line: u32,
    /// 0-based UTF-16 column of the symbol/method identifier.
    pub col: u32,
    /// Method or type identifier name (e.g. `checkDelete` or `AppService`).
    pub symbol_name: String,
    /// Enclosing interface / class / trait name when this marker is on a method.
    pub owner_type: Option<String>,
    pub direction: GutterNavDirection,
    pub is_type_decl: bool,
}

/// Scans a source buffer for IDEA-style gutter navigation markers (`I↓` / `I↑`).
pub fn scan_gutter_nav_markers(language: &LanguageId, text: &str) -> Vec<GutterNavMarker> {
    match language.as_str() {
        "java" | "kotlin" => scan_java_like_markers(text),
        "rust" => scan_rust_markers(text),
        "typescript" | "tsx" => scan_typescript_markers(text),
        "go" => scan_go_markers(text),
        _ => Vec::new(),
    }
}

/// Resolves concrete implementation locations across `workspace_root` for a symbol at `(line, col)`.
///
/// Used as a fast fallback when LSP `goto_implementation` is unavailable or returns empty,
/// and when clicking a `ToImplementations` (`I↓`) gutter icon.
pub fn find_implementations_in_workspace(
    workspace_root: &Path,
    current_file: &Path,
    language: &LanguageId,
    text: &str,
    line: u32,
    col: u32,
) -> Vec<Location> {
    let markers = scan_gutter_nav_markers(language, text);
    let target = markers
        .iter()
        .find(|m| m.line == line && m.direction == GutterNavDirection::ToImplementations);

    let (owner_type, method_name) = if let Some(m) = target {
        if m.is_type_decl {
            (m.symbol_name.clone(), None)
        } else if let Some(ref owner) = m.owner_type {
            (owner.clone(), Some(m.symbol_name.clone()))
        } else {
            return Vec::new();
        }
    } else {
        // Cursor may be on a call site or interface method without a pre-matched marker.
        let Some((ident, _)) = identifier_at_pos(text, line, col) else {
            return Vec::new();
        };
        let enclosing = find_enclosing_interface_or_trait(language, text, line);
        match enclosing {
            Some(owner) if owner == ident => (owner, None),
            Some(owner) => (owner, Some(ident)),
            None => (ident, None),
        }
    };

    let exts = extensions_for_language(language);
    if exts.is_empty() {
        return Vec::new();
    }

    let mut files = Vec::new();
    collect_source_files(workspace_root, exts, &mut files);

    let mut results = Vec::new();
    let mut seen: HashSet<(PathBuf, u32)> = HashSet::new();

    for path in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(src) = fs::read_to_string(&path) else {
            continue;
        };
        if !src.contains(&owner_type) {
            continue;
        }
        let matches = match language.as_str() {
            "java" | "kotlin" => {
                find_java_like_impl_in_file(&src, &owner_type, method_name.as_deref())
            }
            "rust" => find_rust_impl_in_file(&src, &owner_type, method_name.as_deref()),
            "typescript" | "tsx" => {
                find_ts_impl_in_file(&src, &owner_type, method_name.as_deref())
            }
            "go" => find_go_impl_in_file(&src, method_name.as_deref()),
            _ => Vec::new(),
        };

        for (hit_line, hit_col, hit_len) in matches {
            if path == current_file && hit_line == line {
                continue;
            }
            if seen.insert((path.clone(), hit_line)) {
                results.push(Location {
                    path: IpcPath::from(path.clone()),
                    uri: Some(path_to_uri_string(&path)),
                    range: Range::new(
                        Pos::new(hit_line, hit_col),
                        Pos::new(hit_line, hit_col + hit_len),
                    ),
                });
            }
        }
    }

    results.sort_by(|a, b| a.uri.cmp(&b.uri).then(a.range.start.line.cmp(&b.range.start.line)));
    results
}

/// Resolves parent interface / trait / superclass declaration locations across `workspace_root`
/// for an implementing class or `@Override` method at `(line, col)` (`I↑`).
pub fn find_super_declarations_in_workspace(
    workspace_root: &Path,
    current_file: &Path,
    language: &LanguageId,
    text: &str,
    line: u32,
    col: u32,
) -> Vec<Location> {
    let markers = scan_gutter_nav_markers(language, text);
    let target = markers
        .iter()
        .find(|m| m.line == line && m.direction == GutterNavDirection::ToSuper);

    let (supertypes, method_name) = match language.as_str() {
        "java" | "kotlin" => {
            let supers = find_java_like_supertypes_at_line(text, line);
            let method = target
                .filter(|m| !m.is_type_decl)
                .map(|m| m.symbol_name.clone())
                .or_else(|| {
                    if target.is_some_and(|m| m.is_type_decl) {
                        None
                    } else {
                        identifier_at_pos(text, line, col).map(|(id, _)| id)
                    }
                });
            (supers, method)
        }
        "rust" => {
            let supers = find_rust_trait_for_impl_at_line(text, line)
                .into_iter()
                .collect::<Vec<_>>();
            let method = target
                .filter(|m| !m.is_type_decl)
                .map(|m| m.symbol_name.clone());
            (supers, method)
        }
        "typescript" | "tsx" => {
            let supers = find_java_like_supertypes_at_line(text, line);
            let method = target
                .filter(|m| !m.is_type_decl)
                .map(|m| m.symbol_name.clone());
            (supers, method)
        }
        _ => (Vec::new(), None),
    };

    if supertypes.is_empty() {
        return Vec::new();
    }

    let exts = extensions_for_language(language);
    let mut files = Vec::new();
    collect_source_files(workspace_root, exts, &mut files);

    let mut results = Vec::new();
    let mut seen: HashSet<(PathBuf, u32)> = HashSet::new();

    for path in files {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        let Ok(src) = fs::read_to_string(&path) else {
            continue;
        };
        for super_name in &supertypes {
            if !src.contains(super_name.as_str()) {
                continue;
            }
            let hits = find_type_and_method_decl_in_file(
                language,
                &src,
                super_name,
                method_name.as_deref(),
            );
            for (hit_line, hit_col, hit_len) in hits {
                if path == current_file && hit_line == line {
                    continue;
                }
                if seen.insert((path.clone(), hit_line)) {
                    results.push(Location {
                        path: IpcPath::from(path.clone()),
                        uri: Some(path_to_uri_string(&path)),
                        range: Range::new(
                            Pos::new(hit_line, hit_col),
                            Pos::new(hit_line, hit_col + hit_len),
                        ),
                    });
                }
            }
        }
    }

    results.sort_by(|a, b| a.uri.cmp(&b.uri).then(a.range.start.line.cmp(&b.range.start.line)));
    results
}

fn extensions_for_language(language: &LanguageId) -> &'static [&'static str] {
    match language.as_str() {
        "java" => &["java"],
        "kotlin" => &["kt", "kts"],
        "rust" => &["rs"],
        "typescript" | "tsx" => &["ts", "tsx"],
        "go" => &["go"],
        _ => &[],
    }
}

fn collect_source_files(root: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if out.len() >= MAX_SCAN_FILES {
            return;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if path.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name) {
                    stack.push(path);
                }
            } else if let Some(ext) = path.extension().and_then(|s| s.to_str())
                && exts.iter().any(|e| ext.eq_ignore_ascii_case(e))
            {
                out.push(path);
                if out.len() >= MAX_SCAN_FILES {
                    return;
                }
            }
        }
    }
}

/// Brace-aware Java/Kotlin structural scanner for interfaces, abstract classes, and `@Override` methods.
fn scan_java_like_markers(text: &str) -> Vec<GutterNavMarker> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ScopeKind {
        Interface,
        AbstractClass,
        ConcreteImplClass,
        OtherClass,
    }
    struct Scope {
        kind: ScopeKind,
        name: String,
        body_depth: i32,
    }

    let mut markers = Vec::new();
    let mut scopes: Vec<Scope> = Vec::new();
    let mut depth: i32 = 0;
    let mut in_block_comment = false;
    let mut saw_override = false;

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx as u32;
        let code = strip_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();

        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("@Override") {
            saw_override = true;
            // `@Override public Foo bar(...)` on a single line continues below.
            if trimmed == "@Override" {
                continue;
            }
        } else if trimmed.starts_with('@') {
            // Keep `saw_override` across sibling annotations like `@Transactional` / `@Nullable`.
            continue;
        }

        // Check for interface / abstract class / implementing class headers.
        if let Some((kind, name, col)) = parse_java_type_header(raw_line, trimmed) {
            let body_depth = depth + brace_delta(trimmed).max(1);
            let scope_kind = match kind {
                "interface" => {
                    markers.push(GutterNavMarker {
                        line: line_no,
                        col,
                        symbol_name: name.clone(),
                        owner_type: None,
                        direction: GutterNavDirection::ToImplementations,
                        is_type_decl: true,
                    });
                    ScopeKind::Interface
                }
                "abstract_class" => {
                    markers.push(GutterNavMarker {
                        line: line_no,
                        col,
                        symbol_name: name.clone(),
                        owner_type: None,
                        direction: GutterNavDirection::ToImplementations,
                        is_type_decl: true,
                    });
                    ScopeKind::AbstractClass
                }
                "impl_class" => {
                    markers.push(GutterNavMarker {
                        line: line_no,
                        col,
                        symbol_name: name.clone(),
                        owner_type: None,
                        direction: GutterNavDirection::ToSuper,
                        is_type_decl: true,
                    });
                    ScopeKind::ConcreteImplClass
                }
                _ => ScopeKind::OtherClass,
            };
            scopes.push(Scope {
                kind: scope_kind,
                name,
                body_depth,
            });
            saw_override = false;
        } else if let Some(scope) = scopes.last()
            && depth == scope.body_depth
        {
            match scope.kind {
                ScopeKind::Interface => {
                    if !trimmed.starts_with("default ")
                        && !trimmed.starts_with("static ")
                        && !trimmed.starts_with("private ")
                        && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
                        && !trimmed.contains('=')
                    {
                        markers.push(GutterNavMarker {
                            line: line_no,
                            col,
                            symbol_name: mname,
                            owner_type: Some(scope.name.clone()),
                            direction: GutterNavDirection::ToImplementations,
                            is_type_decl: false,
                        });
                    }
                    saw_override = false;
                }
                ScopeKind::AbstractClass => {
                    if trimmed.split_whitespace().any(|w| w == "abstract")
                        && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
                    {
                        markers.push(GutterNavMarker {
                            line: line_no,
                            col,
                            symbol_name: mname,
                            owner_type: Some(scope.name.clone()),
                            direction: GutterNavDirection::ToImplementations,
                            is_type_decl: false,
                        });
                        saw_override = false;
                    } else if saw_override
                        && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
                    {
                        markers.push(GutterNavMarker {
                            line: line_no,
                            col,
                            symbol_name: mname,
                            owner_type: Some(scope.name.clone()),
                            direction: GutterNavDirection::ToSuper,
                            is_type_decl: false,
                        });
                        saw_override = false;
                    }
                }
                ScopeKind::ConcreteImplClass | ScopeKind::OtherClass => {
                    if saw_override
                        && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
                    {
                        markers.push(GutterNavMarker {
                            line: line_no,
                            col,
                            symbol_name: mname,
                            owner_type: Some(scope.name.clone()),
                            direction: GutterNavDirection::ToSuper,
                            is_type_decl: false,
                        });
                        saw_override = false;
                    } else if !trimmed.ends_with(',') && !trimmed.ends_with('(') {
                        saw_override = false;
                    }
                }
            }
        } else if !trimmed.starts_with('@') {
            saw_override = false;
        }

        depth = (depth + brace_delta(trimmed)).max(0);
        while let Some(top) = scopes.last() {
            if depth < top.body_depth {
                scopes.pop();
            } else {
                break;
            }
        }
    }

    markers
}

fn scan_rust_markers(text: &str) -> Vec<GutterNavMarker> {
    enum RustScope {
        Trait(String, i32),
        ImplTrait(String, i32),
    }
    let mut markers = Vec::new();
    let mut scope: Option<RustScope> = None;
    let mut depth: i32 = 0;
    let mut in_block_comment = false;

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx as u32;
        let code = strip_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some((trait_name, col)) = parse_rust_trait_header(raw_line, trimmed) {
            let body_depth = depth + brace_delta(trimmed).max(1);
            markers.push(GutterNavMarker {
                line: line_no,
                col,
                symbol_name: trait_name.clone(),
                owner_type: None,
                direction: GutterNavDirection::ToImplementations,
                is_type_decl: true,
            });
            scope = Some(RustScope::Trait(trait_name, body_depth));
        } else if let Some((trait_name, col)) = parse_rust_impl_for_header(raw_line, trimmed) {
            let body_depth = depth + brace_delta(trimmed).max(1);
            markers.push(GutterNavMarker {
                line: line_no,
                col,
                symbol_name: trait_name.clone(),
                owner_type: None,
                direction: GutterNavDirection::ToSuper,
                is_type_decl: true,
            });
            scope = Some(RustScope::ImplTrait(trait_name, body_depth));
        } else if let Some(ref sc) = scope {
            let (owner, body_depth, dir) = match sc {
                RustScope::Trait(t, d) => (t, *d, GutterNavDirection::ToImplementations),
                RustScope::ImplTrait(t, d) => (t, *d, GutterNavDirection::ToSuper),
            };
            if depth == body_depth
                && let Some((fn_name, col)) = parse_rust_fn_name(raw_line, trimmed)
            {
                markers.push(GutterNavMarker {
                    line: line_no,
                    col,
                    symbol_name: fn_name,
                    owner_type: Some(owner.clone()),
                    direction: dir,
                    is_type_decl: false,
                });
            }
        }

        depth = (depth + brace_delta(trimmed)).max(0);
        if let Some(ref sc) = scope {
            let bd = match sc {
                RustScope::Trait(_, d) | RustScope::ImplTrait(_, d) => *d,
            };
            if depth < bd {
                scope = None;
            }
        }
    }

    markers
}

fn scan_typescript_markers(text: &str) -> Vec<GutterNavMarker> {
    let mut markers = Vec::new();
    let mut scope: Option<(String, i32, bool)> = None; // (name, body_depth, is_interface)
    let mut depth: i32 = 0;
    let mut in_block_comment = false;

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx as u32;
        let code = strip_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some((kind, name, col)) = parse_java_type_header(raw_line, trimmed) {
            let body_depth = depth + brace_delta(trimmed).max(1);
            if kind == "interface" || kind == "abstract_class" {
                markers.push(GutterNavMarker {
                    line: line_no,
                    col,
                    symbol_name: name.clone(),
                    owner_type: None,
                    direction: GutterNavDirection::ToImplementations,
                    is_type_decl: true,
                });
                scope = Some((name, body_depth, true));
            } else if kind == "impl_class" {
                markers.push(GutterNavMarker {
                    line: line_no,
                    col,
                    symbol_name: name.clone(),
                    owner_type: None,
                    direction: GutterNavDirection::ToSuper,
                    is_type_decl: true,
                });
                scope = Some((name, body_depth, false));
            }
        } else if let Some((ref owner, bd, true)) = scope
            && depth == bd
            && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
        {
            markers.push(GutterNavMarker {
                line: line_no,
                col,
                symbol_name: mname,
                owner_type: Some(owner.clone()),
                direction: GutterNavDirection::ToImplementations,
                is_type_decl: false,
            });
        }

        depth = (depth + brace_delta(trimmed)).max(0);
        if let Some((_, bd, _)) = scope
            && depth < bd
        {
            scope = None;
        }
    }

    markers
}

fn scan_go_markers(text: &str) -> Vec<GutterNavMarker> {
    let mut markers = Vec::new();
    let mut scope: Option<(String, i32)> = None;
    let mut depth: i32 = 0;
    let mut in_block_comment = false;

    for (line_idx, raw_line) in text.lines().enumerate() {
        let line_no = line_idx as u32;
        let code = strip_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("type ")
            && rest.contains(" interface")
            && let Some(name) = rest.split_whitespace().next()
            && is_ident(name)
        {
            let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
            let body_depth = depth + brace_delta(trimmed).max(1);
            markers.push(GutterNavMarker {
                line: line_no,
                col,
                symbol_name: name.to_owned(),
                owner_type: None,
                direction: GutterNavDirection::ToImplementations,
                is_type_decl: true,
            });
            scope = Some((name.to_owned(), body_depth));
        } else if let Some((ref owner, bd)) = scope
            && depth == bd
            && let Some((mname, col)) = parse_method_name_before_paren(raw_line, trimmed)
        {
            markers.push(GutterNavMarker {
                line: line_no,
                col,
                symbol_name: mname,
                owner_type: Some(owner.clone()),
                direction: GutterNavDirection::ToImplementations,
                is_type_decl: false,
            });
        }

        depth = (depth + brace_delta(trimmed)).max(0);
        if let Some((_, bd)) = scope
            && depth < bd
        {
            scope = None;
        }
    }

    markers
}

fn find_enclosing_interface_or_trait(
    language: &LanguageId,
    text: &str,
    target_line: u32,
) -> Option<String> {
    let markers = scan_gutter_nav_markers(language, text);
    markers
        .iter()
        .rev()
        .find(|m| m.is_type_decl && m.line <= target_line)
        .map(|m| m.symbol_name.clone())
}

fn find_java_like_impl_in_file(
    src: &str,
    owner_type: &str,
    method_name: Option<&str>,
) -> Vec<(u32, u32, u32)> {
    let mut hits = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0usize;
    let mut in_block_comment = false;

    while i < lines.len() {
        let code = strip_line_comments(lines[i], &mut in_block_comment);
        let trimmed = code.trim();
        if is_class_implementing_or_extending(trimmed, owner_type) {
            let class_line = i as u32;
            if let Some(mname) = method_name {
                // Scan inside this class body for the implementing method signature.
                let mut depth = brace_delta(trimmed);
                let mut j = i + 1;
                let mut inner_comment = in_block_comment;
                while j < lines.len() {
                    let body_code = strip_line_comments(lines[j], &mut inner_comment);
                    let body_trim = body_code.trim();
                    if depth <= 1
                        && !body_trim.starts_with("return ")
                        && !body_trim.starts_with("if ")
                        && !body_trim.starts_with("for ")
                        && !body_trim.starts_with("while ")
                        && let Some((found, col)) =
                            parse_method_name_before_paren(lines[j], body_trim)
                        && found == mname
                        && !body_trim.ends_with(';')
                    {
                        hits.push((j as u32, col, mname.encode_utf16().count() as u32));
                        break;
                    }
                    depth += brace_delta(body_trim);
                    if depth <= 0 && body_trim.contains('}') {
                        break;
                    }
                    j += 1;
                }
            } else if let Some((_, class_name, col)) = parse_java_type_header(lines[i], trimmed) {
                hits.push((class_line, col, class_name.encode_utf16().count() as u32));
            }
        }
        i += 1;
    }

    hits
}

fn find_rust_impl_in_file(
    src: &str,
    trait_name: &str,
    method_name: Option<&str>,
) -> Vec<(u32, u32, u32)> {
    let mut hits = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut in_block_comment = false;

    for (i, raw_line) in lines.iter().enumerate() {
        let code = strip_line_comments(raw_line, &mut in_block_comment);
        let trimmed = code.trim();
        let Some((found_trait, col)) = parse_rust_impl_for_header(raw_line, trimmed) else {
            continue;
        };
        if found_trait != trait_name {
            continue;
        }
        if let Some(mname) = method_name {
            let mut depth = brace_delta(trimmed);
            let mut j = i + 1;
            let mut inner_comment = in_block_comment;
            while j < lines.len() {
                let body_code = strip_line_comments(lines[j], &mut inner_comment);
                let body_trim = body_code.trim();
                if depth <= 1
                    && let Some((fn_name, fn_col)) = parse_rust_fn_name(lines[j], body_trim)
                    && fn_name == mname
                {
                    hits.push((j as u32, fn_col, mname.encode_utf16().count() as u32));
                    break;
                }
                depth += brace_delta(body_trim);
                if depth <= 0 && body_trim.contains('}') {
                    break;
                }
                j += 1;
            }
        } else {
            hits.push((i as u32, col, found_trait.encode_utf16().count() as u32));
        }
    }

    hits
}

fn find_ts_impl_in_file(
    src: &str,
    owner_type: &str,
    method_name: Option<&str>,
) -> Vec<(u32, u32, u32)> {
    find_java_like_impl_in_file(src, owner_type, method_name)
}

fn find_go_impl_in_file(src: &str, method_name: Option<&str>) -> Vec<(u32, u32, u32)> {
    let Some(mname) = method_name else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for (i, line) in src.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("func (")
            && let Some(after_recv) = trimmed.split_once(')').map(|(_, r)| r.trim_start())
            && after_recv.starts_with(mname)
            && after_recv
                .get(mname.len()..)
                .is_some_and(|r| r.starts_with('('))
            && let Some(col) = find_word_utf16_col(line, mname)
        {
            hits.push((i as u32, col, mname.encode_utf16().count() as u32));
        }
    }
    hits
}

fn find_type_and_method_decl_in_file(
    language: &LanguageId,
    src: &str,
    type_name: &str,
    method_name: Option<&str>,
) -> Vec<(u32, u32, u32)> {
    let markers = scan_gutter_nav_markers(language, src);
    let mut hits = Vec::new();
    for m in &markers {
        if let Some(mname) = method_name {
            if !m.is_type_decl
                && m.owner_type.as_deref() == Some(type_name)
                && m.symbol_name == mname
            {
                hits.push((m.line, m.col, m.symbol_name.encode_utf16().count() as u32));
            }
        } else if m.is_type_decl && m.symbol_name == type_name {
            hits.push((m.line, m.col, m.symbol_name.encode_utf16().count() as u32));
        }
    }
    hits
}

fn find_java_like_supertypes_at_line(text: &str, target_line: u32) -> Vec<String> {
    let mut last_supers = Vec::new();
    let mut in_block_comment = false;
    for (idx, line) in text.lines().enumerate() {
        if idx as u32 > target_line {
            break;
        }
        let code = strip_line_comments(line, &mut in_block_comment);
        let trimmed = code.trim();
        if trimmed.contains("implements ") || trimmed.contains("extends ") {
            let supers = extract_supertypes_from_header(trimmed);
            if !supers.is_empty() {
                last_supers = supers;
            }
        }
    }
    last_supers
}

fn find_rust_trait_for_impl_at_line(text: &str, target_line: u32) -> Option<String> {
    let mut last_trait = None;
    let mut in_block_comment = false;
    for (idx, line) in text.lines().enumerate() {
        if idx as u32 > target_line {
            break;
        }
        let code = strip_line_comments(line, &mut in_block_comment);
        if let Some((trait_name, _)) = parse_rust_impl_for_header(line, code.trim()) {
            last_trait = Some(trait_name);
        }
    }
    last_trait
}

fn extract_supertypes_from_header(header: &str) -> Vec<String> {
    let mut out = Vec::new();
    for kw in ["implements ", "extends "] {
        if let Some((_, after)) = header.split_once(kw) {
            let before_brace = after.split('{').next().unwrap_or(after);
            let before_next_kw = before_brace
                .split("implements ")
                .next()
                .unwrap_or(before_brace)
                .split("extends ")
                .next()
                .unwrap_or(before_brace);
            for item in split_top_level_commas(before_next_kw) {
                let simple = item
                    .trim()
                    .split('<')
                    .next()
                    .unwrap_or("")
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .trim();
                if is_ident(simple) && !out.iter().any(|s| s == simple) {
                    out.push(simple.to_owned());
                }
            }
        }
    }
    out
}

fn is_class_implementing_or_extending(trimmed: &str, owner_type: &str) -> bool {
    if !trimmed.contains("class ") && !trimmed.contains("enum ") && !trimmed.contains("record ") {
        return false;
    }
    let supers = extract_supertypes_from_header(trimmed);
    supers.iter().any(|s| s == owner_type)
}

fn parse_java_type_header(raw_line: &str, trimmed: &str) -> Option<(&'static str, String, u32)> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.is_empty() {
        return None;
    }
    let has_abstract = tokens.contains(&"abstract");
    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == "interface" {
            let raw_name = tokens.get(idx + 1)?;
            let name = strip_type_suffix(raw_name);
            if is_ident(name) {
                let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
                return Some(("interface", name.to_owned(), col));
            }
        } else if *tok == "class" || *tok == "record" {
            let raw_name = tokens.get(idx + 1)?;
            let name = strip_type_suffix(raw_name);
            if is_ident(name) {
                let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
                let kind = if has_abstract {
                    "abstract_class"
                } else if trimmed.contains("implements ") || trimmed.contains("extends ") {
                    "impl_class"
                } else {
                    "class"
                };
                return Some((kind, name.to_owned(), col));
            }
        }
    }
    None
}

fn parse_rust_trait_header(raw_line: &str, trimmed: &str) -> Option<(String, u32)> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == "trait" {
            let raw_name = tokens.get(idx + 1)?;
            let name = strip_type_suffix(raw_name);
            if is_ident(name) {
                let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
                return Some((name.to_owned(), col));
            }
        }
    }
    None
}

fn parse_rust_impl_for_header(raw_line: &str, trimmed: &str) -> Option<(String, u32)> {
    if !trimmed.starts_with("impl") {
        return None;
    }
    let (before_for, _) = trimmed.split_once(" for ")?;
    let candidate = before_for
        .split_whitespace()
        .last()?
        .split('<')
        .next()?
        .rsplit("::")
        .next()?;
    let name = strip_type_suffix(candidate);
    if is_ident(name) {
        let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
        Some((name.to_owned(), col))
    } else {
        None
    }
}

fn parse_rust_fn_name(raw_line: &str, trimmed: &str) -> Option<(String, u32)> {
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    for (idx, tok) in tokens.iter().enumerate() {
        if *tok == "fn" {
            let raw_name = tokens.get(idx + 1)?;
            let name = raw_name.split(['(', '<']).next()?;
            if is_ident(name) {
                let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
                return Some((name.to_owned(), col));
            }
        }
    }
    None
}

fn parse_method_name_before_paren(raw_line: &str, trimmed: &str) -> Option<(String, u32)> {
    let paren = trimmed.find('(')?;
    let before = trimmed[..paren].trim_end();
    if before.is_empty() {
        return None;
    }
    let name = before
        .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .next()?;
    if !is_ident(name) || is_control_keyword(name) {
        return None;
    }
    let col = find_word_utf16_col(raw_line, name).unwrap_or(0);
    Some((name.to_owned(), col))
}

fn strip_type_suffix(raw: &str) -> &str {
    raw.split(['<', '{', '(', ':', ',']).next().unwrap_or(raw)
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn is_control_keyword(s: &str) -> bool {
    matches!(
        s,
        "if" | "for"
            | "while"
            | "switch"
            | "catch"
            | "synchronized"
            | "return"
            | "new"
            | "throw"
            | "super"
            | "this"
            | "assert"
    )
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut angle = 0i32;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '<' => angle += 1,
            '>' => angle = (angle - 1).max(0),
            ',' if angle == 0 => {
                out.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    if start <= s.len() {
        out.push(&s[start..]);
    }
    out
}

fn find_word_utf16_col(line: &str, word: &str) -> Option<u32> {
    let mut search_from = 0usize;
    while let Some(rel) = line[search_from..].find(word) {
        let byte_pos = search_from + rel;
        let end_pos = byte_pos + word.len();
        let before_ok = byte_pos == 0
            || !line[..byte_pos]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        let after_ok = end_pos == line.len()
            || !line[end_pos..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        if before_ok && after_ok {
            return Some(line[..byte_pos].encode_utf16().count() as u32);
        }
        search_from = end_pos;
    }
    None
}

fn brace_delta(code: &str) -> i32 {
    let mut delta = 0i32;
    let mut in_str = false;
    let mut quote = '"';
    let mut escaped = false;
    for ch in code.chars() {
        if in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                in_str = true;
                quote = ch;
            }
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

fn strip_line_comments(line: &str, in_block_comment: &mut bool) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if *in_block_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        if let Some(ch) = line[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_java_interface_and_impl_and_resolves_both_directions() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let iface_path = root.join("AppService.java");
        let impl_path = root.join("AppServiceImpl.java");

        let iface_src = r#"package com.example;

public interface AppService {
    AppDeleteCheckVO checkDelete(Long id);

    void delete(Long id);

    /** 查询环境端点 */
    List<AppEndpointVO> endpoints(Long appId, Long domainId);
}
"#;
        let impl_src = r#"package com.example.impl;

public class AppServiceImpl implements AppService {
    @Override
    public AppDeleteCheckVO checkDelete(Long id) {
        return null;
    }

    @Override
    public void delete(Long id) {
    }

    @Override
    public List<AppEndpointVO> endpoints(Long appId, Long domainId) {
        return List.of();
    }
}
"#;
        fs::write(&iface_path, iface_src).unwrap();
        fs::write(&impl_path, impl_src).unwrap();

        let java = LanguageId::new("java");
        let iface_markers = scan_gutter_nav_markers(&java, iface_src);
        assert_eq!(iface_markers.len(), 4);
        assert_eq!(iface_markers[0].symbol_name, "AppService");
        assert_eq!(iface_markers[0].direction, GutterNavDirection::ToImplementations);
        assert_eq!(iface_markers[1].symbol_name, "checkDelete");
        assert_eq!(iface_markers[1].owner_type.as_deref(), Some("AppService"));
        assert_eq!(iface_markers[3].symbol_name, "endpoints");

        let impl_markers = scan_gutter_nav_markers(&java, impl_src);
        assert_eq!(impl_markers.len(), 4);
        assert_eq!(impl_markers[0].symbol_name, "AppServiceImpl");
        assert_eq!(impl_markers[0].direction, GutterNavDirection::ToSuper);
        assert_eq!(impl_markers[1].symbol_name, "checkDelete");
        assert_eq!(impl_markers[1].direction, GutterNavDirection::ToSuper);

        // Jump down from `AppService.checkDelete` -> `AppServiceImpl.checkDelete`
        let impls = find_implementations_in_workspace(
            root,
            &iface_path,
            &java,
            iface_src,
            iface_markers[1].line,
            iface_markers[1].col,
        );
        assert_eq!(impls.len(), 1);
        assert!(impls[0].path.ends_with("AppServiceImpl.java"));
        assert_eq!(impls[0].range.start.line, 4);

        // Jump up from `AppServiceImpl.endpoints` -> `AppService.endpoints`
        let supers = find_super_declarations_in_workspace(
            root,
            &impl_path,
            &java,
            impl_src,
            impl_markers[3].line,
            impl_markers[3].col,
        );
        assert_eq!(supers.len(), 1);
        assert!(supers[0].path.ends_with("AppService.java"));
        assert_eq!(supers[0].range.start.line, 8);
    }
}
