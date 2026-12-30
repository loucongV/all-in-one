//! Symbol navigation, live `ProjectIndex` verification, overload arity disambiguation,
//! lexical hover/declaration heuristics, and parallel ripgrep usage fallback.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use ide_core::{CancellationToken, IpcPath, LanguageId, Location, Pos, Range};
use ide_index::{ProjectIndex, SymbolMatch};
use ide_search::{SearchContext, SearchQuery, SearchScope};

use crate::kernel::{CodeKernel, DEFAULT_INDEX_EXCLUDES};
use crate::paths::normalize_comparable_path;

/// Maximum unique candidate files inspected on disk during live index verification.
const MAX_VERIFIED_INDEX_FILES: usize = 16;
/// Maximum file size read when extracting single-line previews (2 MiB).
const MAX_PREVIEW_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum preview characters shown in location choosers.
const MAX_PREVIEW_CHARS: usize = 140;
/// Maximum characters scanned after `(` when counting call/parameter arity.
const MAX_ARITY_SCAN_CHARS: usize = 1024;

/// A symbol usage / caller location paired with an optional trimmed single-line code preview.
#[derive(Debug, Clone)]
pub struct UsageMatch {
    pub location: Location,
    pub preview: Option<String>,
}

/// Parsed `package` and `import` declarations from the header of a source file,
/// normalized to lowercase `/`-separated path fragments so Windows case-insensitive
/// paths match identically to POSIX paths.
struct ParsedFileImports {
    explicit_suffixes_by_name: HashMap<String, Vec<String>>,
    package_prefixes_lower: Vec<String>,
}

impl ParsedFileImports {
    fn parse(text: &str) -> Self {
        let mut explicit_suffixes_by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut package_prefixes_lower: Vec<String> = Vec::new();

        for raw in text.lines().take(200) {
            let trimmed = raw.trim();
            if let Some(pkg) = trimmed
                .strip_prefix("package ")
                .map(|s| s.trim_end_matches(';').trim())
                && !pkg.is_empty()
            {
                package_prefixes_lower.push(format!("{}/", pkg.replace('.', "/")).to_ascii_lowercase());
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("import ") {
                let rest = rest.trim_end_matches(';').trim();
                let rest = rest.strip_prefix("static ").unwrap_or(rest).trim();
                if let Some(prefix) = rest.strip_suffix(".*") {
                    package_prefixes_lower
                        .push(format!("{}/", prefix.replace('.', "/")).to_ascii_lowercase());
                } else if let Some((_, short_name)) = rest.rsplit_once('.') {
                    explicit_suffixes_by_name
                        .entry(short_name.to_owned())
                        .or_default()
                        .push(rest.replace('.', "/").to_ascii_lowercase());
                }
            }
        }

        Self {
            explicit_suffixes_by_name,
            package_prefixes_lower,
        }
    }

    fn has_explicit_imports(&self) -> bool {
        !self.explicit_suffixes_by_name.is_empty()
    }

    fn has_package_prefixes(&self) -> bool {
        !self.package_prefixes_lower.is_empty()
    }

    fn matches_explicit_import(&self, normalized_path_lower: &str, type_name: &str) -> bool {
        let Some(suffixes) = self.explicit_suffixes_by_name.get(type_name) else {
            return false;
        };
        suffixes
            .iter()
            .any(|suffix| normalized_path_lower.contains(suffix.as_str()))
    }

    fn matches_package_prefix(&self, normalized_path_lower: &str) -> bool {
        self.package_prefixes_lower
            .iter()
            .any(|prefix| normalized_path_lower.contains(prefix.as_str()))
    }
}

impl CodeKernel {
    /// Extracts the identifier under 0-based `(line, col_utf16)` and queries `ProjectIndex`
    /// for in-workspace symbol definitions (used while LSP is warming up, missing, or slow).
    ///
    /// Narrows hits by receiver type, explicit imports, subproject boundary, and package, then
    /// verifies surviving candidates against live disk text (healing stale index entries via
    /// tree-sitter) and disambiguates overloaded methods by call-site arity.
    pub fn index_fallback_definitions(
        &self,
        index: &ProjectIndex,
        text: &str,
        line: u32,
        col_utf16: u32,
        current_path: &Path,
        subproject_root: Option<&Path>,
    ) -> Vec<Location> {
        let Some((ident, word_range)) = identifier_at_pos(text, line, col_utf16) else {
            return Vec::new();
        };
        let raw_hits = index.symbols_named(&ident, None, 64);
        if raw_hits.is_empty() {
            return Vec::new();
        }

        let current_norm = normalize_comparable_path(current_path);
        let subproject_norm = subproject_root.map(normalize_comparable_path);

        // Pre-compute normalized paths once per hit so narrowing steps and final sorting
        // avoid re-normalizing and lowercasing the same path 4-5 times per candidate.
        #[derive(Clone)]
        struct IndexedCandidate {
            hit: SymbolMatch,
            norm_path: String,
            norm_path_lower: String,
        }

        // Exclude the exact token under the cursor.
        let mut candidates: Vec<IndexedCandidate> = raw_hits
            .into_iter()
            .filter_map(|symbol_match| {
                let norm_path = normalize_comparable_path(Path::new(symbol_match.path.as_os_str()));
                let is_cursor_token = norm_path == current_norm
                    && symbol_match.range.start.line == line
                    && col_utf16 >= symbol_match.range.start.col
                    && col_utf16 <= symbol_match.range.end.col;
                if is_cursor_token {
                    return None;
                }
                let norm_path_lower = norm_path.to_ascii_lowercase();
                Some(IndexedCandidate {
                    hit: symbol_match,
                    norm_path,
                    norm_path_lower,
                })
            })
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }

        // Prefer real definitions over prototypes/forward declarations when available.
        if candidates.iter().any(|cand| cand.hit.definition) {
            candidates.retain(|cand| cand.hit.definition);
        }

        let imports = ParsedFileImports::parse(text);

        let matches_type_path = |cand: &IndexedCandidate, type_name: &str| -> bool {
            let container_matches = cand.hit.container.as_deref() == Some(type_name);
            let stem_matches = Path::new(cand.hit.path.as_os_str())
                .file_stem()
                .and_then(|stem| stem.to_str())
                == Some(type_name);
            container_matches || stem_matches
        };
        let matches_import_path = |cand: &IndexedCandidate, type_name: &str| -> bool {
            imports.matches_explicit_import(&cand.norm_path_lower, type_name)
        };
        let matches_subproject = |cand: &IndexedCandidate| -> bool {
            subproject_norm.as_ref().is_some_and(|root| {
                cand.norm_path == *root
                    || cand
                        .norm_path
                        .strip_prefix(root.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        };
        let matches_same_file =
            |cand: &IndexedCandidate| -> bool { cand.norm_path == current_norm };

        // Narrow step 1: Member access (`receiver.method`, `Receiver::method`, `receiver->method`)
        // resolves the receiver's declared type in the current file so `service.foo()` jumps
        // straight to `Service.foo()` instead of showing a chooser with both `Service` and `Impl`.
        let receiver_token = extract_member_receiver(text, line, word_range.start.col);
        if let Some(ref receiver) = receiver_token {
            if receiver == "this" || receiver == "self" {
                narrow_if_non_empty(&mut candidates, matches_same_file);
            } else if let Some(receiver_type) = resolve_receiver_type_in_file(text, receiver) {
                narrow_if_non_empty(&mut candidates, |cand| {
                    matches_type_path(cand, &receiver_type)
                });
                narrow_if_non_empty(&mut candidates, |cand| {
                    matches_import_path(cand, &receiver_type)
                });
            }
        } else {
            // Bare call / type reference: prefer explicit import match, else same-file definition.
            let narrowed_by_import =
                narrow_if_non_empty(&mut candidates, |cand| matches_import_path(cand, &ident));
            if !narrowed_by_import {
                narrow_if_non_empty(&mut candidates, matches_same_file);
            }
        }

        // Narrow step 2: Prefer hits inside the active subproject when multi-repo siblings exist.
        if candidates.len() > 1 {
            narrow_if_non_empty(&mut candidates, matches_subproject);
        }

        // Narrow step 3: Prefer explicitly imported containers or current-package types.
        if candidates.len() > 1 && imports.has_explicit_imports() {
            narrow_if_non_empty(&mut candidates, |cand| {
                cand.hit
                    .container
                    .as_deref()
                    .is_some_and(|container| matches_import_path(cand, container))
            });
        }
        if candidates.len() > 1 && imports.has_package_prefixes() {
            narrow_if_non_empty(&mut candidates, |cand| {
                imports.matches_package_prefix(&cand.norm_path_lower)
            });
        }

        let narrowed_hits: Vec<SymbolMatch> =
            candidates.into_iter().map(|cand| cand.hit).collect();

        // Verify candidate hits against live disk text so externally modified files (e.g.
        // edited by an Agent or across WSL 9P) never surface stale/shifted line numbers.
        let (mut hits, file_text_by_norm_path) = self.verify_and_refresh_index_hits(
            index,
            &ident,
            &current_norm,
            line,
            col_utf16,
            narrowed_hits,
        );
        if hits.is_empty() {
            return Vec::new();
        }

        // Narrow step 4: Disambiguate overloaded methods by call-site argument count.
        if hits.len() > 1 {
            hits = narrow_hits_by_call_arity(
                text,
                line,
                word_range.end.col,
                hits,
                &file_text_by_norm_path,
            );
        }

        hits.sort_by_key(|symbol_match| {
            let norm = normalize_comparable_path(Path::new(symbol_match.path.as_os_str()));
            let is_same = norm == current_norm;
            let in_subproject = subproject_norm.as_ref().is_some_and(|root| {
                norm == *root
                    || norm
                        .strip_prefix(root.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            });
            (!is_same, !in_subproject, symbol_match.range.start.line)
        });
        hits.into_iter()
            .take(24)
            .map(|symbol_match| Location::file(symbol_match.path.into_path_buf(), symbol_match.range))
            .collect()
    }

    /// Fast ripgrep-backed definition fallback via OpenIDEA `ide-search` for when both LSP and
    /// `ProjectIndex` miss a symbol (for example, a newly created file not yet indexed).
    /// Only returns lines that actually *declare* the target type or method—never call sites.
    pub fn find_definition_by_search(
        &self,
        search_root: &Path,
        current_file: &Path,
        language: &LanguageId,
        text: &str,
        line: u32,
        col: u32,
    ) -> Vec<Location> {
        let Some((ident, _)) = identifier_at_pos(text, line, col) else {
            return Vec::new();
        };
        if ident.len() < 2 {
            return Vec::new();
        }
        let include = language_usage_file_masks(language);
        let query = SearchQuery {
            pattern: ident.clone(),
            is_regex: false,
            case_sensitive: true,
            whole_word: true,
            include,
            exclude: DEFAULT_INDEX_EXCLUDES.iter().map(|s| (*s).to_owned()).collect(),
            scope: SearchScope::Project,
            max_matches: 200,
            context: SearchContext::ExceptCommentsAndStringLiterals,
            include_excluded: false,
            skip_large_files: true,
        };
        let cancel = CancellationToken::new();
        let search_results = std::sync::Mutex::new(Vec::new());
        if ide_search::search(
            search_root,
            &query,
            &|_| None,
            &cancel,
            &|file_matches| {
                search_results.lock().expect("results lock").push(file_matches);
            },
        )
        .is_err()
        {
            return Vec::new();
        }

        let current_norm = normalize_comparable_path(current_file);
        let imports = ParsedFileImports::parse(text);
        let mut declarations: Vec<(u8, Location)> = Vec::new();

        for file_matches in search_results.into_inner().expect("results lock") {
            let file_path = PathBuf::from(file_matches.path.as_os_str());
            let file_norm = normalize_comparable_path(&file_path);
            let file_norm_lower = file_norm.to_ascii_lowercase();
            let same_file = file_norm == current_norm;
            let priority = if imports.matches_explicit_import(&file_norm_lower, &ident) {
                0u8
            } else if imports.matches_package_prefix(&file_norm_lower) {
                1u8
            } else {
                2u8
            };
            let uri = ide_lsp::path_to_uri_string(&file_path);

            for line_match in file_matches.matches {
                if same_file && line_match.line == line {
                    continue;
                }
                let trimmed = line_match.text.trim();
                if is_comment_line(trimmed) || !line_declares_symbol(trimmed, &ident, language) {
                    continue;
                }
                let (start_col, end_col) = line_match
                    .ranges
                    .iter()
                    .copied()
                    .find(|&(start, _)| !utf16_col_in_comment_or_string(&line_match.text, start as usize))
                    .map(|(start, end)| (start + line_match.text_offset, end + line_match.text_offset))
                    .unwrap_or((0, ident.len() as u32));
                declarations.push((
                    priority,
                    Location {
                        path: file_matches.path.clone(),
                        uri: Some(uri.clone()),
                        range: Range::new(
                            Pos::new(line_match.line, start_col),
                            Pos::new(line_match.line, end_col),
                        ),
                    },
                ));
            }
        }

        if let Some(best_priority) = declarations.iter().map(|(priority, _)| *priority).min()
            && best_priority < 2
        {
            declarations.retain(|(priority, _)| *priority == best_priority);
        }
        declarations
            .into_iter()
            .take(24)
            .map(|(_, loc)| loc)
            .collect()
    }

    /// Parallel ripgrep-backed Find Usages / Callers fallback via OpenIDEA `ide-search`.
    /// Scans the live in-memory buffer for `current_file` so unsaved callers (such as a newly
    /// added `private` method call) are always included with exact current line numbers, skips
    /// comments and string literals, and ranks direct call sites ahead of general references.
    #[allow(clippy::too_many_arguments)]
    pub fn find_usages_fallback(
        &self,
        search_root: &Path,
        current_file: &Path,
        language: &LanguageId,
        text: &str,
        line: u32,
        col: u32,
        limit: usize,
    ) -> Vec<UsageMatch> {
        let Some((ident, _)) = identifier_at_pos(text, line, col) else {
            return Vec::new();
        };
        if ident.len() < 2 {
            return Vec::new();
        }
        let include = language_usage_file_masks(language);
        let query = SearchQuery {
            pattern: ident.clone(),
            is_regex: false,
            case_sensitive: true,
            whole_word: true,
            include,
            exclude: DEFAULT_INDEX_EXCLUDES.iter().map(|s| (*s).to_owned()).collect(),
            scope: SearchScope::Project,
            max_matches: (limit as u32).saturating_mul(2).max(160),
            context: SearchContext::ExceptCommentsAndStringLiterals,
            include_excluded: false,
            skip_large_files: true,
        };
        let cancel = CancellationToken::new();
        let search_results = std::sync::Mutex::new(Vec::new());
        if ide_search::search(
            search_root,
            &query,
            &|_| None,
            &cancel,
            &|file_matches| {
                search_results.lock().expect("results lock").push(file_matches);
            },
        )
        .is_err()
        {
            return Vec::new();
        }

        let current_norm = normalize_comparable_path(current_file);
        let mut ranked_usages: Vec<(u8, UsageMatch)> = Vec::new();
        let mut seen_file_lines: HashSet<(String, u32)> = HashSet::new();

        // Scan the live in-memory buffer for `current_file` first.
        let current_uri = ide_lsp::path_to_uri_string(current_file);
        for (idx, raw_line) in text.split('\n').enumerate() {
            let line_num = idx as u32;
            if line_num == line {
                continue;
            }
            let trimmed = raw_line.trim();
            if is_non_usage_line(trimmed) {
                continue;
            }
            if let Some(byte_pos) = find_whole_word(raw_line, &ident) {
                let start_col = raw_line[..byte_pos].encode_utf16().count() as u32;
                if utf16_col_in_comment_or_string(raw_line, start_col as usize) {
                    continue;
                }
                if !seen_file_lines.insert((current_norm.clone(), line_num)) {
                    continue;
                }
                let end_col = start_col + ident.encode_utf16().count() as u32;
                let rank = usage_line_rank(trimmed, &ident);
                ranked_usages.push((
                    rank,
                    UsageMatch {
                        location: Location {
                            path: IpcPath::from(current_file.to_path_buf()),
                            uri: Some(current_uri.clone()),
                            range: Range::new(
                                Pos::new(line_num, start_col),
                                Pos::new(line_num, end_col),
                            ),
                        },
                        preview: Some(trimmed.to_owned()),
                    },
                ));
            }
        }

        for file_matches in search_results.into_inner().expect("results lock") {
            let file_path = PathBuf::from(file_matches.path.as_os_str());
            let file_norm = normalize_comparable_path(&file_path);
            if file_norm == current_norm {
                continue;
            }
            let uri = ide_lsp::path_to_uri_string(&file_path);
            for line_match in file_matches.matches {
                if !seen_file_lines.insert((file_norm.clone(), line_match.line)) {
                    continue;
                }
                let trimmed = line_match.text.trim();
                if is_non_usage_line(trimmed) {
                    continue;
                }
                let code_range = line_match
                    .ranges
                    .iter()
                    .copied()
                    .find(|&(start, _)| {
                        !utf16_col_in_comment_or_string(&line_match.text, start as usize)
                    });
                let Some((rel_start, rel_end)) = code_range else {
                    continue;
                };
                let (start_col, end_col) = (
                    rel_start + line_match.text_offset,
                    rel_end + line_match.text_offset,
                );
                let rank = usage_line_rank(trimmed, &ident);
                ranked_usages.push((
                    rank,
                    UsageMatch {
                        location: Location {
                            path: file_matches.path.clone(),
                            uri: Some(uri.clone()),
                            range: Range::new(
                                Pos::new(line_match.line, start_col),
                                Pos::new(line_match.line, end_col),
                            ),
                        },
                        preview: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    },
                ));
            }
        }

        ranked_usages.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.location.path.as_os_str().cmp(b.1.location.path.as_os_str()))
                .then_with(|| a.1.location.range.start.line.cmp(&b.1.location.range.start.line))
        });
        ranked_usages
            .into_iter()
            .take(limit)
            .map(|(_, usage)| usage)
            .collect()
    }

    /// Verifies `ProjectIndex` candidate hits against the current file contents on disk.
    /// If any candidate line drifted (e.g. external edits or Agent changes not yet reflected in
    /// the index), re-parses the live file via tree-sitter (`self.syntax.tags`), queues an
    /// incremental `index.update(...)`, and deduplicates hits by `(normalized_path, start.line)`.
    fn verify_and_refresh_index_hits(
        &self,
        index: &ProjectIndex,
        ident: &str,
        current_norm: &str,
        cursor_line: u32,
        cursor_col_utf16: u32,
        hits: Vec<SymbolMatch>,
    ) -> (Vec<SymbolMatch>, HashMap<String, String>) {
        let mut grouped: Vec<(String, PathBuf, Vec<SymbolMatch>)> = Vec::new();
        let mut group_index_by_norm: HashMap<String, usize> = HashMap::new();
        for hit in hits {
            let path = PathBuf::from(hit.path.as_os_str());
            let norm = normalize_comparable_path(&path);
            if let Some(&idx) = group_index_by_norm.get(&norm) {
                grouped[idx].2.push(hit);
            } else if grouped.len() < MAX_VERIFIED_INDEX_FILES {
                group_index_by_norm.insert(norm.clone(), grouped.len());
                grouped.push((norm, path, vec![hit]));
            }
        }

        let mut verified: Vec<SymbolMatch> = Vec::new();
        let mut file_text_by_norm_path: HashMap<String, String> = HashMap::new();
        let mut stale_changed: Vec<PathBuf> = Vec::new();
        let mut stale_removed: Vec<PathBuf> = Vec::new();

        for (norm, path, file_hits) in grouped {
            match std::fs::read_to_string(&path) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    stale_removed.push(path);
                }
                Err(_) => {
                    verified.extend(file_hits);
                }
                Ok(disk_text) => {
                    let has_stale_line = file_hits.iter().any(|hit| {
                        disk_text
                            .split('\n')
                            .nth(hit.range.start.line as usize)
                            .is_none_or(|line_str| find_whole_word(line_str, ident).is_none())
                    });

                    let mut resolved_hits = if has_stale_line || file_hits.len() > 1 {
                        let lang = self.detect_language(&path, disk_text.lines().next());
                        if self.syntax().has_symbols(&lang) {
                            let live_tags = self.syntax().tags(&lang, &disk_text);
                            let mut matching: Vec<_> = live_tags
                                .into_iter()
                                .filter(|tag| tag.name == ident)
                                .filter(|tag| {
                                    !(norm == current_norm
                                        && tag.range.start.line == cursor_line
                                        && cursor_col_utf16 >= tag.range.start.col
                                        && cursor_col_utf16 <= tag.range.end.col)
                                })
                                .collect();
                            if matching.iter().any(|tag| tag.definition) {
                                matching.retain(|tag| tag.definition);
                            }

                            // Preserve container narrowing (e.g. `AppPackageService`) when the
                            // incoming hit group was already narrowed to a single container.
                            let unique_container = {
                                let first = file_hits.first().and_then(|h| h.container.as_deref());
                                if first.is_some()
                                    && file_hits.iter().all(|h| h.container.as_deref() == first)
                                {
                                    first.map(str::to_owned)
                                } else {
                                    None
                                }
                            };
                            if let Some(ref wanted_container) = unique_container {
                                let in_container: Vec<_> = matching
                                    .iter()
                                    .filter(|tag| {
                                        tag.container.as_deref() == Some(wanted_container.as_str())
                                    })
                                    .cloned()
                                    .collect();
                                if !in_container.is_empty() {
                                    matching = in_container;
                                }
                            }

                            let template = &file_hits[0];
                            let live_matches: Vec<SymbolMatch> = matching
                                .into_iter()
                                .map(|tag| SymbolMatch {
                                    name: tag.name,
                                    kind: tag.kind,
                                    container: tag.container,
                                    path: template.path.clone(),
                                    rel_path: template.rel_path.clone(),
                                    range: tag.range,
                                    definition: tag.definition,
                                    flavor: tag.flavor,
                                    score: template.score,
                                    indices: template.indices.clone(),
                                })
                                .collect();

                            let ranges_differ = has_stale_line
                                || live_matches.len() != file_hits.len()
                                || live_matches
                                    .iter()
                                    .zip(file_hits.iter())
                                    .any(|(a, b)| a.range.start.line != b.range.start.line);
                            if ranges_differ {
                                stale_changed.push(path.clone());
                            }
                            live_matches
                        } else if has_stale_line {
                            stale_changed.push(path.clone());
                            Vec::new()
                        } else {
                            file_hits
                        }
                    } else {
                        file_hits
                    };

                    let mut seen_lines: HashSet<u32> = HashSet::new();
                    resolved_hits.retain(|hit| seen_lines.insert(hit.range.start.line));

                    if !resolved_hits.is_empty() {
                        file_text_by_norm_path.insert(norm, disk_text);
                        verified.extend(resolved_hits);
                    }
                }
            }
        }

        if !stale_changed.is_empty() || !stale_removed.is_empty() {
            index.update(&stale_changed, &stale_removed);
        }

        (verified, file_text_by_norm_path)
    }
}

/// Extracts the `(start_char_col, end_char_col)` span (0-based Unicode scalar indices,
/// matching `gpui-base` `RopeExt`) of a navigable identifier at `char_col` on a single source
/// line without heap allocations, returning `None` for comments, string literals, numeric
/// literals, or language keywords.
/// Used for instant `0ms` `Ctrl+Hover` underline highlighting without blocking on LSP.
pub fn navigable_identifier_on_line(
    line_text: &str,
    char_col: u32,
    language: &LanguageId,
) -> Option<(u32, u32)> {
    let trimmed = line_text.trim();
    if is_comment_line(trimmed) {
        return None;
    }

    // Locate the target character (or immediate predecessor) in a single zero-allocation pass.
    let target_idx = char_col as usize;
    let mut prev: Option<(usize, usize, char)> = None;
    let mut curr: Option<(usize, usize, char)> = None;
    let mut last: Option<(usize, usize, char)> = None;

    for (c_idx, (b_idx, ch)) in line_text.char_indices().enumerate() {
        last = Some((c_idx, b_idx, ch));
        if c_idx == target_idx {
            curr = Some((c_idx, b_idx, ch));
            break;
        }
        prev = Some((c_idx, b_idx, ch));
    }

    let (probe_char_idx, probe_byte) = match (curr, prev, last) {
        (Some((c_idx, b_idx, ch)), _, _) if is_ident_char(ch) => (c_idx, b_idx),
        (Some(_), Some((p_idx, p_byte, p_ch)), _) if is_ident_char(p_ch) => (p_idx, p_byte),
        (None, _, Some((l_idx, l_byte, l_ch))) if is_ident_char(l_ch) => (l_idx, l_byte),
        _ => return None,
    };

    let mut start_byte = probe_byte;
    let mut start_char = probe_char_idx;
    for (b_idx, ch) in line_text[..probe_byte].char_indices().rev() {
        if !is_ident_char(ch) {
            break;
        }
        start_byte = b_idx;
        start_char -= 1;
    }

    let mut end_byte = probe_byte;
    let mut end_char = probe_char_idx;
    for (rel_byte, ch) in line_text[probe_byte..].char_indices() {
        if !is_ident_char(ch) {
            break;
        }
        end_byte = probe_byte + rel_byte + ch.len_utf8();
        end_char += 1;
    }

    let ident = &line_text[start_byte..end_byte];
    if ident.is_empty() || ident.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }

    let start_utf16 = line_text[..start_byte].encode_utf16().count();
    if utf16_col_in_comment_or_string_for_lang(line_text, start_utf16, language) {
        return None;
    }

    if is_language_keyword(language, ident) {
        return None;
    }

    Some((start_char as u32, end_char as u32))
}

/// Returns true when the identifier under `(line, col_utf16)` is itself on a type/method/function
/// or local-variable/parameter/field declaration site (e.g. `public class Foo`, `public void bar(`,
/// `String name = ...`, `let x = ...`), so `Ctrl+Click` / `Ctrl+B` pivots to Find Usages like IDEA.
pub fn is_declaration_at_pos(
    text: &str,
    line: u32,
    col_utf16: u32,
    language: &LanguageId,
) -> bool {
    let Some((ident, word_range)) = identifier_at_pos(text, line, col_utf16) else {
        return false;
    };
    let Some(line_str) = text.split('\n').nth(line as usize) else {
        return false;
    };
    if line_declares_symbol(line_str.trim(), &ident, language) {
        return true;
    }
    find_value_decl_col_on_line(line_str, &ident, language)
        .is_some_and(|decl_col| decl_col == word_range.start.col)
}

/// Resolves an in-file local variable, method/function parameter, or class field declaration for
/// the identifier under 0-based `(line, col_utf16)`, respecting lexical `{ ... }` block scoping
/// (or indentation scoping in Python) so sibling blocks/methods never shadow the enclosing scope.
///
/// Returns `None` for member accesses on another object (`other.foo`) or direct Java/C# method
/// calls (`foo(...)`), letting those flow to `ProjectIndex` / workspace search.
pub fn find_in_file_value_declaration(
    current_file: &Path,
    language: &LanguageId,
    text: &str,
    line: u32,
    col_utf16: u32,
) -> Option<Location> {
    let (ident, word_range) = identifier_at_pos(text, line, col_utf16)?;
    if is_language_keyword(language, &ident) {
        return None;
    }

    let receiver = extract_member_receiver(text, line, word_range.start.col);
    let only_field_scope = match receiver.as_deref() {
        Some("this" | "self") => true,
        Some(_) => return None,
        None => false,
    };

    let lines: Vec<&str> = text.split('\n').collect();
    let cur_line_idx = usize::try_from(line).ok()?;
    let cur_line = *lines.get(cur_line_idx)?;

    // In Java/C#, a bare `foo(...)` invocation is a method/constructor call rather than a local
    // variable reference; let method resolution handle it.
    if !only_field_scope
        && matches!(language.as_str(), "java" | "csharp")
        && utf16_col_followed_by_open_paren(cur_line, word_range.end.col)
    {
        return None;
    }

    let make_loc = |decl_line: usize, decl_col: u32| -> Location {
        let end_col = decl_col + ident.encode_utf16().count() as u32;
        Location {
            path: IpcPath::from(current_file.to_path_buf()),
            uri: Some(ide_lsp::path_to_uri_string(current_file)),
            range: Range::new(
                Pos::new(decl_line as u32, decl_col),
                Pos::new(decl_line as u32, end_col),
            ),
        }
    };

    // 1. Same-line earlier declaration (e.g. `for (int i = 0; i < n; i++)` clicking `i < n`).
    if !only_field_scope
        && let Some(decl_col) = find_value_decl_col_on_line(cur_line, &ident, language)
        && decl_col < word_range.start.col
    {
        return Some(make_loc(cur_line_idx, decl_col));
    }

    // 2. Python indentation-aware backward scan.
    if language.as_str() == "python" {
        let mut min_indent = line_indent_cols(cur_line);
        for idx in (0..cur_line_idx).rev() {
            let raw = lines[idx];
            let trimmed = raw.trim();
            if is_comment_line(trimmed) {
                continue;
            }
            let indent = line_indent_cols(raw);
            if indent > min_indent {
                continue;
            }
            min_indent = indent;
            if let Some(decl_col) = find_value_decl_col_on_line(raw, &ident, language) {
                return Some(make_loc(idx, decl_col));
            }
        }
        return None;
    }

    // 3. Brace-scoped backward scan (Java/Kotlin/Rust/Go/TS/JS/C/C#/C++):
    // Walking upward from the cursor, `}` enters a closed sibling/inner block (`brace_balance += 1`)
    // whose declarations are out of scope; `{` exits that block (`brace_balance -= 1`), or when
    // `brace_balance == 0` steps out into an enclosing outer scope (method/class).
    let rust_lifetimes = language.as_str() == "rust";
    let mut brace_balance: i32 = 0;
    let mut enclosing_depth: usize = 0;
    // Account for any `{` or `}` on the cursor's own line *before* the clicked identifier
    // (e.g. `} else { deepfakeCheckReqBOBuilder.fileUrl(...);`).
    let cursor_prefix_end = utf16_col_to_byte_offset(cur_line, word_range.start.col);
    apply_line_braces_backward(
        &cur_line[..cursor_prefix_end],
        rust_lifetimes,
        &mut brace_balance,
        &mut enclosing_depth,
    );

    for idx in (0..cur_line_idx).rev() {
        let raw = lines[idx];
        let trimmed = raw.trim();
        let in_scope_before_line = brace_balance == 0;

        if in_scope_before_line && !is_comment_line(trimmed) {
            let allow_match = if only_field_scope {
                // For `this.x` / `self.x`, skip method-local variables/parameters and match
                // class/struct field declarations (outside the innermost method body).
                enclosing_depth >= 1 && is_likely_field_decl_line(trimmed, &ident, language)
            } else {
                true
            };
            if allow_match
                && let Some(decl_col) = find_value_decl_col_on_line(raw, &ident, language)
            {
                return Some(make_loc(idx, decl_col));
            }
        }

        apply_line_braces_backward(raw, rust_lifetimes, &mut brace_balance, &mut enclosing_depth);
    }

    // 4. Forward fallback for class/struct fields declared below the current method.
    let mut depth = 0i32;
    for (idx, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        let at_field_level = depth == 1;
        if idx > cur_line_idx
            && at_field_level
            && !is_comment_line(trimmed)
            && is_likely_field_decl_line(trimmed, &ident, language)
            && let Some(decl_col) = find_value_decl_col_on_line(raw, &ident, language)
        {
            return Some(make_loc(idx, decl_col));
        }
        depth += line_brace_net_delta(raw, rust_lifetimes);
        if depth < 0 {
            depth = 0;
        }
    }

    None
}

/// Extracts the identifier token around 0-based `(line, col_utf16)` along with its UTF-16 range.
pub fn identifier_at_pos(text: &str, line: u32, col_utf16: u32) -> Option<(String, Range)> {
    let line_str = text.split('\n').nth(line as usize)?;
    let mut byte_at_col = line_str.len();
    let mut acc_u16 = 0u32;
    for (byte_idx, ch) in line_str.char_indices() {
        if acc_u16 >= col_utf16 {
            byte_at_col = byte_idx;
            break;
        }
        acc_u16 += ch.len_utf16() as u32;
    }

    let bytes = line_str.as_bytes();
    let probe = if byte_at_col < bytes.len()
        && line_str[byte_at_col..]
            .chars()
            .next()
            .is_some_and(is_ident_char)
    {
        byte_at_col
    } else if byte_at_col > 0 {
        let prev = line_str[..byte_at_col]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)?;
        if line_str[prev..].chars().next().is_some_and(is_ident_char) {
            prev
        } else {
            return None;
        }
    } else {
        return None;
    };

    let start_b = line_str[..probe]
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| is_ident_char(ch))
        .last()
        .map(|(idx, _)| idx)
        .unwrap_or(probe);
    let end_b = line_str[probe..]
        .char_indices()
        .take_while(|&(_, ch)| is_ident_char(ch))
        .last()
        .map(|(idx, ch)| probe + idx + ch.len_utf8())
        .unwrap_or(probe);

    if end_b <= start_b {
        return None;
    }
    let word = line_str[start_b..end_b].to_owned();
    if word.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let start_col = line_str[..start_b].encode_utf16().count() as u32;
    let end_col = line_str[..end_b].encode_utf16().count() as u32;
    Some((
        word,
        Range::new(Pos::new(line, start_col), Pos::new(line, end_col)),
    ))
}

/// Reads a single 0-based line from a local file for display in the Usages/Locations picker.
pub fn read_location_line_preview(path: &Path, line: u32) -> Option<String> {
    let mut cache = HashMap::new();
    read_location_line_preview_cached(path, line, &mut cache)
}

/// Reads a single 0-based line preview while caching file contents per unique path so batch
/// enrichment of many hits in the same file only reads each file from disk once.
pub fn read_location_line_preview_cached(
    path: &Path,
    line: u32,
    file_text_cache: &mut HashMap<PathBuf, Option<String>>,
) -> Option<String> {
    let entry = file_text_cache.entry(path.to_path_buf()).or_insert_with(|| {
        let meta = std::fs::metadata(path).ok()?;
        if meta.len() > MAX_PREVIEW_FILE_BYTES {
            return None;
        }
        std::fs::read_to_string(path).ok()
    });
    let text = entry.as_deref()?;
    let trimmed = text.lines().nth(line as usize)?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(MAX_PREVIEW_CHARS).collect())
    }
}

fn is_ident_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
}

fn is_non_usage_line(trimmed: &str) -> bool {
    is_comment_line(trimmed) || trimmed.starts_with("import ") || trimmed.starts_with("package ")
}

/// Narrows `hits` in-place when at least one element matches `predicate`.
/// Returns `true` if the predicate matched at least one element.
fn narrow_if_non_empty<T: Clone>(hits: &mut Vec<T>, predicate: impl Fn(&T) -> bool) -> bool {
    if !hits.iter().any(&predicate) {
        return false;
    }
    hits.retain(predicate);
    true
}

fn is_language_keyword(language: &LanguageId, ident: &str) -> bool {
    let is_common = matches!(
        ident,
        "if" | "else"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "default"
            | "break"
            | "continue"
            | "return"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "true"
            | "false"
            | "null"
            | "void"
            | "class"
            | "interface"
            | "enum"
            | "extends"
            | "implements"
            | "import"
            | "package"
            | "public"
            | "private"
            | "protected"
            | "static"
            | "final"
            | "abstract"
            | "const"
            | "var"
            | "let"
            | "this"
            | "super"
    );
    if is_common {
        return true;
    }
    match language.as_str() {
        "java" | "kotlin" | "csharp" => matches!(
            ident,
            "boolean"
                | "byte"
                | "char"
                | "short"
                | "int"
                | "long"
                | "float"
                | "double"
                | "throws"
                | "synchronized"
                | "volatile"
                | "transient"
                | "native"
                | "strictfp"
                | "instanceof"
                | "assert"
                | "record"
                | "sealed"
                | "permits"
                | "val"
                | "fun"
                | "object"
                | "override"
                | "open"
                | "data"
                | "when"
                | "is"
                | "in"
                | "as"
                | "string"
                | "bool"
                | "decimal"
                | "namespace"
                | "using"
                | "readonly"
                | "virtual"
                | "async"
                | "await"
                | "struct"
                | "foreach"
                | "base"
                | "out"
                | "ref"
                | "params"
        ),
        "rust" => matches!(
            ident,
            "fn" | "mut"
                | "pub"
                | "struct"
                | "trait"
                | "impl"
                | "use"
                | "mod"
                | "match"
                | "loop"
                | "move"
                | "ref"
                | "where"
                | "type"
                | "async"
                | "await"
                | "unsafe"
                | "extern"
                | "crate"
                | "self"
                | "Self"
                | "as"
                | "in"
                | "dyn"
        ),
        "go" => matches!(
            ident,
            "func"
                | "struct"
                | "type"
                | "map"
                | "chan"
                | "go"
                | "defer"
                | "select"
                | "range"
                | "fallthrough"
                | "goto"
                | "nil"
        ),
        "typescript" | "tsx" | "javascript" | "jsx" => matches!(
            ident,
            "function"
                | "export"
                | "from"
                | "async"
                | "await"
                | "type"
                | "readonly"
                | "typeof"
                | "instanceof"
                | "in"
                | "of"
                | "as"
                | "undefined"
                | "delete"
                | "yield"
        ),
        "python" => matches!(
            ident,
            "def"
                | "elif"
                | "pass"
                | "from"
                | "as"
                | "with"
                | "lambda"
                | "yield"
                | "and"
                | "or"
                | "not"
                | "in"
                | "is"
                | "None"
                | "True"
                | "False"
                | "async"
                | "await"
                | "raise"
                | "except"
                | "global"
                | "nonlocal"
        ),
        _ => false,
    }
}

fn line_declares_symbol(trimmed: &str, ident: &str, language: &LanguageId) -> bool {
    if trimmed.is_empty()
        || trimmed.starts_with("import ")
        || trimmed.starts_with("package ")
        || trimmed.starts_with("return ")
        || trimmed.starts_with("new ")
    {
        return false;
    }

    // Type declarations across Java/Kotlin/Rust/Go/TS/JS/Python/C++
    const TYPE_KEYWORDS: &[&str] = &[
        "class ",
        "interface ",
        "enum ",
        "record ",
        "@interface ",
        "struct ",
        "trait ",
        "type ",
        "object ",
    ];
    for kw in TYPE_KEYWORDS {
        if let Some(idx) = trimmed.find(kw) {
            let boundary_ok = idx == 0
                || !trimmed[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(is_ident_char);
            if !boundary_ok {
                continue;
            }
            let after = trimmed[idx + kw.len()..].trim_start();
            let name_end = after
                .find(|c: char| !is_ident_char(c))
                .unwrap_or(after.len());
            if &after[..name_end] == ident {
                return true;
            }
        }
    }

    // Explicit function keywords (Rust/Go/TS/JS/Python/Kotlin)
    const FN_KEYWORDS: &[&str] = &["fn ", "func ", "function ", "def ", "fun "];
    for kw in FN_KEYWORDS {
        if let Some(idx) = trimmed.find(kw) {
            let after = trimmed[idx + kw.len()..].trim_start();
            // Handle Go receiver `func (s *Svc) MethodName(`
            let after_recv = if *kw == "func " && after.starts_with('(') {
                after
                    .find(')')
                    .map(|p| after[p + 1..].trim_start())
                    .unwrap_or(after)
            } else {
                after
            };
            let name_end = after_recv
                .find(|c: char| !is_ident_char(c))
                .unwrap_or(after_recv.len());
            if &after_recv[..name_end] == ident {
                return true;
            }
        }
    }

    // Java / C# / C++ method declarations: `[modifiers] ReturnType methodName(...)`
    // Must have `ident(` NOT preceded by `.`, `::`, `->`, `new `, `=`, or control-flow keywords,
    // and must have a return type / visibility modifier before `ident`.
    if matches!(language.as_str(), "java" | "kotlin" | "csharp" | "c" | "cpp")
        && let Some(pos) = find_whole_word(trimmed, ident)
    {
        let after = trimmed[pos + ident.len()..].trim_start();
        if after.starts_with('(') {
            let before = trimmed[..pos].trim_end();
            if !before.is_empty()
                && !before.ends_with("->")
                && !before.ends_with([
                    '.', ':', '=', '(', ',', '?', '!', '+', '-', '*', '/', '&', '|',
                ])
                && !before.ends_with("new")
                && !before.ends_with("return")
                && !before.ends_with("throw")
                && !before.ends_with("case")
                && !trimmed.starts_with("if ")
                && !trimmed.starts_with("if(")
                && !trimmed.starts_with("for ")
                && !trimmed.starts_with("for(")
                && !trimmed.starts_with("while ")
                && !trimmed.starts_with("while(")
                && !trimmed.starts_with("switch ")
                && !trimmed.starts_with("switch(")
                && !trimmed.starts_with("catch ")
                && !trimmed.starts_with("catch(")
            {
                return true;
            }
        }
    }

    false
}

/// Narrows overloaded method/function candidates by matching call-site argument count against each
/// declaration's formal parameter count. Conservative: returns `hits` unchanged if the call site
/// or any candidate has varargs (`...`), complex generic tokens in arguments, or unparseable syntax.
fn narrow_hits_by_call_arity(
    caller_text: &str,
    caller_line: u32,
    caller_word_end_col_utf16: u32,
    hits: Vec<SymbolMatch>,
    file_text_by_norm_path: &HashMap<String, String>,
) -> Vec<SymbolMatch> {
    let Some(call_arity) =
        extract_paren_arity(caller_text, caller_line, caller_word_end_col_utf16, false)
    else {
        return hits;
    };

    let mut matched = Vec::new();
    for hit in &hits {
        let norm = normalize_comparable_path(Path::new(hit.path.as_os_str()));
        let Some(disk_text) = file_text_by_norm_path.get(&norm) else {
            return hits;
        };
        let Some(decl_arity) =
            extract_paren_arity(disk_text, hit.range.start.line, hit.range.end.col, true)
        else {
            return hits;
        };
        if decl_arity == call_arity {
            matched.push(hit.clone());
        }
    }

    if !matched.is_empty() && matched.len() < hits.len() {
        matched
    } else {
        hits
    }
}

/// Counts top-level comma-separated items inside the `(...)` immediately following
/// `(line, col_utf16)` in `text` without heap allocations.
/// When `is_param_list` is true, tracks `<...>` generic brackets and rejects varargs (`...`).
/// When `is_param_list` is false (call site), bails out conservatively if `<` appears inside
/// arguments alongside a comma so comparison/generic expressions are never miscounted.
fn extract_paren_arity(
    text: &str,
    line: u32,
    col_utf16: u32,
    is_param_list: bool,
) -> Option<usize> {
    let mut byte_offset = 0usize;
    for (idx, raw_line) in text.split('\n').enumerate() {
        if idx as u32 == line {
            let mut col = 0u32;
            let mut in_line_byte = raw_line.len();
            for (b, ch) in raw_line.char_indices() {
                if col >= col_utf16 {
                    in_line_byte = b;
                    break;
                }
                col += ch.len_utf16() as u32;
            }
            byte_offset += in_line_byte;
            break;
        }
        byte_offset += raw_line.len() + 1;
    }
    let after_open = text.get(byte_offset..)?.trim_start().strip_prefix('(')?;

    let mut depth_paren = 1usize;
    let mut depth_bracket = 0usize;
    let mut depth_brace = 0usize;
    let mut depth_angle = 0usize;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    let mut has_non_ws = false;
    let mut commas = 0usize;
    let mut saw_angle_in_call = false;

    let mut chars = after_open.chars().take(MAX_ARITY_SCAN_CHARS).peekable();
    while let Some(ch) = chars.next() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') {
            for comment_ch in chars.by_ref() {
                if comment_ch == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev_star = false;
            for comment_ch in chars.by_ref() {
                if prev_star && comment_ch == '/' {
                    break;
                }
                prev_star = comment_ch == '*';
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                has_non_ws = true;
                in_string = Some(ch);
            }
            '(' => {
                has_non_ws = true;
                depth_paren += 1;
            }
            ')' => {
                depth_paren -= 1;
                if depth_paren == 0 {
                    if !is_param_list && saw_angle_in_call && commas > 0 {
                        return None;
                    }
                    return Some(if has_non_ws { commas + 1 } else { 0 });
                }
            }
            '[' => {
                has_non_ws = true;
                depth_bracket += 1;
            }
            ']' => {
                depth_bracket = depth_bracket.saturating_sub(1);
            }
            '{' => {
                has_non_ws = true;
                depth_brace += 1;
            }
            '}' => {
                depth_brace = depth_brace.saturating_sub(1);
            }
            '<' => {
                has_non_ws = true;
                if is_param_list {
                    depth_angle += 1;
                } else {
                    saw_angle_in_call = true;
                }
            }
            '>' => {
                has_non_ws = true;
                if is_param_list {
                    depth_angle = depth_angle.saturating_sub(1);
                }
            }
            '.' if is_param_list
                && depth_paren == 1
                && depth_bracket == 0
                && depth_brace == 0
                && depth_angle == 0 =>
            {
                if chars.peek() == Some(&'.') {
                    chars.next();
                    if chars.peek() == Some(&'.') {
                        // Varargs parameter (`String... args`): skip arity narrowing.
                        return None;
                    }
                }
                has_non_ws = true;
            }
            ',' if depth_paren == 1
                && depth_bracket == 0
                && depth_brace == 0
                && depth_angle == 0 =>
            {
                commas += 1;
            }
            c if !c.is_whitespace() => {
                has_non_ws = true;
            }
            _ => {}
        }
    }

    None
}

/// Extracts the receiver identifier immediately preceding `.`, `::`, or `->` before
/// `ident_start_col_utf16` on `line` (e.g. `runtimeInstanceService` in
/// `runtimeInstanceService.queryRunningReplicaCount(...)`).
fn extract_member_receiver(text: &str, line: u32, ident_start_col_utf16: u32) -> Option<String> {
    let line_str = text.lines().nth(line as usize)?;
    let mut byte_idx = 0usize;
    let mut col = 0u32;
    for (idx, ch) in line_str.char_indices() {
        if col >= ident_start_col_utf16 {
            byte_idx = idx;
            break;
        }
        col += ch.len_utf16() as u32;
        byte_idx = idx + ch.len_utf8();
    }
    let before = line_str[..byte_idx].trim_end();
    let before_op = before
        .strip_suffix('.')
        .or_else(|| before.strip_suffix("::"))
        .or_else(|| before.strip_suffix("->"))?
        .trim_end();
    if before_op.is_empty() {
        return None;
    }
    let start = before_op
        .rfind(|c: char| !is_ident_char(c))
        .map_or(0, |i| i + 1);
    let receiver = &before_op[start..];
    if receiver.is_empty() || receiver.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(receiver.to_owned())
}

/// Resolves the declared type name of `receiver` inside `text` (supporting Java/Kotlin/Go/TS/Rust
/// field, parameter, and local variable declarations, plus UpperCamelCase static receivers).
fn resolve_receiver_type_in_file(text: &str, receiver: &str) -> Option<String> {
    if receiver.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return Some(receiver.to_owned());
    }

    for raw in text.lines() {
        let line = raw.trim();
        if !line.contains(receiver) || is_comment_line(line) {
            continue;
        }
        if let Some(pos) = find_whole_word(line, receiver) {
            // Pattern 1 (Rust/TS/Kotlin/Python): `receiver: TypeName` / `receiver: &TypeName`
            let after = line[pos + receiver.len()..].trim_start();
            if let Some(rest) = after.strip_prefix(':') {
                let cleaned = rest
                    .trim_start()
                    .trim_start_matches('&')
                    .trim_start_matches("mut ")
                    .trim_start_matches("Arc<")
                    .trim_start_matches("Box<")
                    .trim_start_matches("Option<");
                if let Some(ty) = take_leading_type_ident(cleaned) {
                    return Some(ty);
                }
            }
            // Pattern 2 (Java/C#/C++): `TypeName<...> receiver` (field / param / local)
            let before = line[..pos].trim_end();
            if let Some(ty) = take_trailing_type_ident(before) {
                return Some(ty);
            }
        }
    }

    // Fallback: Java/Spring camelCase field convention (`runtimeInstanceService` -> `RuntimeInstanceService`)
    let mut chars = receiver.chars();
    let first = chars.next()?;
    let pascal = format!("{}{}", first.to_ascii_uppercase(), chars.as_str());
    if text.contains(&pascal) {
        return Some(pascal);
    }
    None
}

fn find_whole_word(haystack: &str, word: &str) -> Option<usize> {
    let mut offset = 0usize;
    while let Some(rel) = haystack[offset..].find(word) {
        let start = offset + rel;
        let end = start + word.len();
        let before_ok = haystack[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !is_ident_char(c));
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !is_ident_char(c));
        if before_ok && after_ok {
            return Some(start);
        }
        let step = haystack[start..].chars().next().map_or(1, char::len_utf8);
        offset = start + step;
    }
    None
}

fn take_leading_type_ident(s: &str) -> Option<String> {
    let end = s.find(|c: char| !is_ident_char(c)).unwrap_or(s.len());
    let candidate = &s[..end];
    is_plausible_type_name(candidate).then(|| candidate.to_owned())
}

fn take_trailing_type_ident(before: &str) -> Option<String> {
    let mut s = before.trim_end();
    loop {
        if let Some(stripped) = s.strip_suffix("[]") {
            s = stripped.trim_end();
        } else if let Some(stripped) = s.strip_suffix('*').or_else(|| s.strip_suffix('&')) {
            s = stripped.trim_end();
        } else if s.ends_with('>') {
            let mut depth = 0i32;
            let mut open_idx = None;
            for (idx, ch) in s.char_indices().rev() {
                match ch {
                    '>' => depth += 1,
                    '<' => {
                        depth -= 1;
                        if depth == 0 {
                            open_idx = Some(idx);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(idx) = open_idx {
                s = s[..idx].trim_end();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    let start = s.rfind(|c: char| !is_ident_char(c)).map_or(0, |i| i + 1);
    let candidate = &s[start..];
    is_plausible_type_name(candidate).then(|| candidate.to_owned())
}

fn is_plausible_type_name(candidate: &str) -> bool {
    let Some(first) = candidate.chars().next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    !matches!(
        candidate,
        "Override"
            | "Autowired"
            | "Resource"
            | "Nullable"
            | "NonNull"
            | "NotNull"
            | "SuppressWarnings"
    )
}

fn line_indent_cols(line: &str) -> usize {
    line.bytes()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .map(|b| if b == b'\t' { 4 } else { 1 })
        .sum()
}

fn utf16_col_to_byte_offset(line: &str, target_u16: u32) -> usize {
    let mut u16_acc = 0u32;
    for (b_idx, ch) in line.char_indices() {
        if u16_acc >= target_u16 {
            return b_idx;
        }
        u16_acc += ch.len_utf16() as u32;
    }
    line.len()
}

fn utf16_col_followed_by_open_paren(line: &str, end_u16: u32) -> bool {
    let byte_off = utf16_col_to_byte_offset(line, end_u16);
    line.get(byte_off..)
        .is_some_and(|rest| rest.trim_start().starts_with('('))
}

/// Scans code braces (`{`, `}`) on a single line outside string literals and comments without
/// heap allocations, returning `(unmatched_leading_closes, unmatched_trailing_opens)`.
fn scan_line_brace_summary(line: &str, rust_lifetimes: bool) -> (i32, i32) {
    let mut leading_closes = 0i32;
    let mut trailing_opens = 0i32;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => {
                // Skip Rust lifetime tokens (`'a`, `'static`, `'_`) so they don't open a char literal.
                if !(rust_lifetimes && is_rust_lifetime_start(&chars)) {
                    in_single = true;
                }
            }
            '/' if chars.peek() == Some(&'/') => break,
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev_star = false;
                for c in chars.by_ref() {
                    if prev_star && c == '/' {
                        break;
                    }
                    prev_star = c == '*';
                }
            }
            '{' => trailing_opens += 1,
            '}' => {
                if trailing_opens > 0 {
                    trailing_opens -= 1;
                } else {
                    leading_closes += 1;
                }
            }
            _ => {}
        }
    }
    (leading_closes, trailing_opens)
}

/// Returns `true` when `'` is followed by a Rust lifetime identifier (`'a`, `'static`, `'_`)
/// rather than a character literal (`'a'`, `'\n'`).
fn is_rust_lifetime_start(chars: &std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    let mut look = chars.clone();
    let Some(first) = look.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    match look.next() {
        Some('\'') => false, // `'a'` char literal
        _ => true,           // `'a`, `'static`, `'_`
    }
}

fn apply_line_braces_backward(
    line: &str,
    rust_lifetimes: bool,
    brace_balance: &mut i32,
    enclosing_depth: &mut usize,
) {
    let (leading_closes, trailing_opens) = scan_line_brace_summary(line, rust_lifetimes);
    // Walking backward: first apply trailing `{`s (exiting blocks or stepping into outer scope),
    // then apply leading `}`s (entering closed sibling blocks).
    if trailing_opens > 0 {
        if *brace_balance >= trailing_opens {
            *brace_balance -= trailing_opens;
        } else {
            let overflow = (trailing_opens - *brace_balance) as usize;
            *brace_balance = 0;
            *enclosing_depth += overflow;
        }
    }
    *brace_balance += leading_closes;
}

fn line_brace_net_delta(line: &str, rust_lifetimes: bool) -> i32 {
    let (leading_closes, trailing_opens) = scan_line_brace_summary(line, rust_lifetimes);
    trailing_opens - leading_closes
}

fn is_likely_field_decl_line(trimmed: &str, ident: &str, language: &LanguageId) -> bool {
    // Reject method/constructor parameter lists (e.g. `public void check(String secretKey) {`):
    // field declarations never have an unclosed `(` before the field name.
    let has_open_paren_before_ident = find_whole_word(trimmed, ident)
        .is_some_and(|pos| trimmed[..pos].contains('('));
    match language.as_str() {
        "java" | "csharp" => {
            if has_open_paren_before_ident || trimmed.ends_with('{') {
                return false;
            }
            if trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("public ")
                || trimmed.starts_with("static ")
                || trimmed.starts_with("final ")
                || trimmed.starts_with("volatile ")
                || trimmed.starts_with("transient ")
            {
                return true;
            }
            // Package-private field declaration ending with `;` (not a parameter list).
            trimmed.ends_with(';') && find_whole_word(trimmed, ident).is_some()
        }
        "typescript" | "tsx" | "javascript" | "jsx" => {
            if has_open_paren_before_ident {
                return false;
            }
            trimmed.starts_with("private ")
                || trimmed.starts_with("protected ")
                || trimmed.starts_with("public ")
                || trimmed.starts_with("readonly ")
                || trimmed.starts_with("static ")
                || (trimmed.ends_with(';') && trimmed.contains(':'))
        }
        "rust" => {
            if has_open_paren_before_ident {
                return false;
            }
            trimmed.starts_with("pub ")
                || trimmed.starts_with("pub(")
                || (trimmed.ends_with(',') && trimmed.contains(':'))
        }
        "kotlin" => trimmed.contains("val ") || trimmed.contains("var "),
        _ => !has_open_paren_before_ident,
    }
}

/// Checks whether `before` (the code slice immediately preceding `ident` separated by whitespace)
/// ends with a plausible Java / C# / C / C++ type token (e.g. `String`, `List<Foo>`,
/// `DeepfakeCheckReqBO.DeepfakeCheckReqBOBuilder`, `int[]`, `var`, `byte`, `String...`).
fn before_ends_with_typed_var_prefix(before_raw: &str) -> bool {
    // Must have whitespace (or pointer `*` / `&` in C/C++) separating type from identifier,
    // never a bare member dot like `obj.ident`.
    if !before_raw.ends_with(|c: char| c.is_whitespace() || c == '*' || c == '&') {
        return false;
    }
    let mut s = before_raw.trim_end();
    if s.is_empty() {
        return false;
    }
    // Strip trailing array brackets, varargs, pointer/ref sigils, and generic `<...>`.
    loop {
        if let Some(rest) = s
            .strip_suffix("[]")
            .or_else(|| s.strip_suffix("..."))
            .or_else(|| s.strip_suffix('*'))
            .or_else(|| s.strip_suffix('&'))
        {
            s = rest.trim_end();
        } else if s.ends_with('>') {
            let mut depth = 0i32;
            let mut open_idx = None;
            for (idx, ch) in s.char_indices().rev() {
                match ch {
                    '>' => depth += 1,
                    '<' => {
                        depth -= 1;
                        if depth == 0 {
                            open_idx = Some(idx);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if let Some(idx) = open_idx {
                s = s[..idx].trim_end();
            } else {
                return false;
            }
        } else {
            break;
        }
    }
    let start = s.rfind(|c: char| !is_ident_char(c)).map_or(0, |i| i + 1);
    let token = &s[start..];
    if token.is_empty() {
        return false;
    }
    // Reject annotations immediately before identifier (`@Nullable`) without a type after them,
    // and reject control-flow / operator / declaration keywords.
    if start > 0 && s.as_bytes()[start - 1] == b'@' {
        return false;
    }
    if matches!(
        token,
        "return"
            | "throw"
            | "new"
            | "case"
            | "default"
            | "else"
            | "if"
            | "for"
            | "while"
            | "do"
            | "switch"
            | "try"
            | "catch"
            | "finally"
            | "instanceof"
            | "extends"
            | "implements"
            | "throws"
            | "package"
            | "import"
            | "class"
            | "interface"
            | "enum"
            | "record"
            | "struct"
            | "trait"
            | "assert"
            | "yield"
            | "await"
            | "typeof"
            | "delete"
            | "in"
            | "of"
            | "as"
            | "is"
            | "public"
            | "private"
            | "protected"
            | "static"
            | "final"
            | "abstract"
            | "synchronized"
            | "volatile"
            | "transient"
            | "native"
            | "override"
            | "void"
    ) {
        return false;
    }
    // Accept Java/C#/C/C++ primitives, `var`, `auto`, or UpperCamelCase / nested type names.
    if matches!(
        token,
        "var"
            | "auto"
            | "int"
            | "long"
            | "short"
            | "byte"
            | "char"
            | "boolean"
            | "bool"
            | "float"
            | "double"
            | "size_t"
            | "usize"
            | "isize"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "string"
            | "object"
            | "decimal"
    ) {
        return true;
    }
    // UpperCamelCase type (including qualified nested types like `Outer.Inner` where `token` is `Inner`).
    is_plausible_type_name(token)
}

/// Checks if `raw_line` declares a local variable, parameter, or field named `ident`, returning
/// the 0-based UTF-16 start column of `ident` at the declaration site.
fn find_value_decl_col_on_line(
    raw_line: &str,
    ident: &str,
    language: &LanguageId,
) -> Option<u32> {
    let trimmed = raw_line.trim();
    if is_comment_line(trimmed)
        || trimmed.starts_with("import ")
        || trimmed.starts_with("package ")
        || trimmed.starts_with("return ")
    {
        return None;
    }

    let mut search_from = 0usize;
    while let Some(rel) = raw_line[search_from..].find(ident) {
        let start = search_from + rel;
        let end = start + ident.len();
        search_from = end;

        let before = &raw_line[..start];
        let after = &raw_line[end..];
        let before_ok = before.chars().next_back().is_none_or(|c| !is_ident_char(c));
        let after_ok = after.chars().next().is_none_or(|c| !is_ident_char(c));
        if !before_ok || !after_ok {
            continue;
        }
        let u16_col = before.encode_utf16().count();
        if utf16_col_in_comment_or_string(raw_line, u16_col) {
            continue;
        }

        let after_trim = after.trim_start();
        let before_trim = before.trim_end();
        let matched = match language.as_str() {
            "java" | "csharp" | "c" | "cpp" => {
                let valid_after = (after_trim.starts_with('=')
                    && !after_trim.starts_with("==")
                    && !after_trim.starts_with("=>"))
                    || after_trim.starts_with(';')
                    || after_trim.starts_with(',')
                    || after_trim.starts_with(')')
                    || (after_trim.starts_with(':') && !after_trim.starts_with("::"));
                valid_after && before_ends_with_typed_var_prefix(before)
            }
            "kotlin" => {
                let kw_decl = before_trim.ends_with("val")
                    || before_trim.ends_with("var")
                    || (before_trim.ends_with("for") && after_trim.starts_with("in "));
                let typed_param = (after_trim.starts_with(':') && !after_trim.starts_with("::"))
                    && (before_trim.is_empty()
                        || before_trim.ends_with(['(', ','])
                        || before_trim.ends_with("val")
                        || before_trim.ends_with("var"));
                kw_decl || typed_param
            }
            "rust" => {
                let let_decl = before_trim.ends_with("let")
                    || before_trim.ends_with("let mut")
                    || before_trim.ends_with("const")
                    || before_trim.ends_with("static")
                    || before_trim.ends_with("static mut")
                    || (before_trim.ends_with("for") && after_trim.starts_with("in "));
                let param_or_field = after_trim.starts_with(':')
                    && !after_trim.starts_with("::")
                    && (before_trim.ends_with(['(', ','])
                        || before_trim.ends_with("mut")
                        || before_trim.ends_with("pub")
                        || before_trim.is_empty())
                    && (trimmed.starts_with("fn ")
                        || trimmed.starts_with("pub ")
                        || trimmed.starts_with("async fn ")
                        || trimmed.contains("fn ")
                        || trimmed.ends_with(',')
                        || trimmed.ends_with(')'));
                let_decl || param_or_field
            }
            "typescript" | "tsx" | "javascript" | "jsx" => {
                let kw_decl = before_trim.ends_with("const")
                    || before_trim.ends_with("let")
                    || before_trim.ends_with("var");
                let typed_param_or_prop = (after_trim.starts_with(':')
                    || after_trim.starts_with("?:"))
                    && !after_trim.starts_with("::")
                    && (before_trim.is_empty()
                        || before_trim.ends_with(['(', ','])
                        || before_trim.ends_with("readonly")
                        || before_trim.ends_with("private")
                        || before_trim.ends_with("protected")
                        || before_trim.ends_with("public")
                        || before_trim.ends_with("static"));
                kw_decl || typed_param_or_prop
            }
            "go" => {
                let short_decl = after_trim.starts_with(":=")
                    || (after_trim.starts_with(',') && after_trim.contains(":="));
                let kw_decl = before_trim.ends_with("var") || before_trim.ends_with("const");
                let fn_param = trimmed.starts_with("func ")
                    && (before_trim.ends_with(['(', ',']))
                    && !after_trim.starts_with(['(', '=', '.']);
                short_decl || kw_decl || fn_param
            }
            "python" => {
                let simple_assign = before_trim.is_empty()
                    && ((after_trim.starts_with('=') && !after_trim.starts_with("=="))
                        || after_trim.starts_with(':'));
                let loop_or_as = (before_trim.ends_with("for") && after_trim.starts_with("in "))
                    || before_trim.ends_with("as");
                let def_param = trimmed.starts_with("def ")
                    && before_trim.ends_with(['(', ','])
                    && after_trim.starts_with([',', ')', ':', '=']);
                simple_assign || loop_or_as || def_param
            }
            _ => false,
        };

        if matched {
            return Some(u16_col as u32);
        }
    }
    None
}

fn language_usage_file_masks(language: &LanguageId) -> Vec<String> {
    let masks: &[&str] = match language.as_str() {
        "java" | "kotlin" => &["*.java", "*.kt"],
        "csharp" => &["*.cs"],
        "rust" => &["*.rs"],
        "typescript" | "tsx" | "javascript" | "jsx" => {
            &["*.ts", "*.tsx", "*.js", "*.jsx", "*.mjs", "*.cjs", "*.vue"]
        }
        "go" => &["*.go"],
        "python" => &["*.py"],
        "c" | "cpp" => &["*.c", "*.h", "*.cc", "*.cpp", "*.hpp"],
        _ => &[],
    };
    masks.iter().map(|s| (*s).to_owned()).collect()
}

/// Lightweight single-line lexer check returning true when UTF-16 column `target_col`
/// falls inside a string literal or trailing line comment (`//`, or `#` in Python/shell/YAML).
fn utf16_col_in_comment_or_string(line: &str, target_col: usize) -> bool {
    utf16_col_in_comment_or_string_impl(line, target_col, false, true)
}

fn utf16_col_in_comment_or_string_for_lang(
    line: &str,
    target_col: usize,
    language: &LanguageId,
) -> bool {
    let hash_comments = matches!(language.as_str(), "python" | "bash" | "sh" | "yaml" | "toml");
    let rust_lifetimes = language.as_str() == "rust";
    utf16_col_in_comment_or_string_impl(line, target_col, hash_comments, rust_lifetimes)
}

fn utf16_col_in_comment_or_string_impl(
    line: &str,
    target_col: usize,
    hash_comments: bool,
    rust_lifetimes: bool,
) -> bool {
    let mut col = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if col >= target_col {
            return in_double || in_single;
        }
        if escaped {
            escaped = false;
        } else if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => {
                    if !(rust_lifetimes && is_rust_lifetime_start(&chars)) {
                        in_single = true;
                    }
                }
                '#' if hash_comments => return true,
                '/' if matches!(chars.peek(), Some('/' | '*')) => return true,
                _ => {}
            }
        }
        col += ch.len_utf16();
    }
    false
}

/// Ranks usage lines so direct call sites (`obj.foo(`, `foo(`, `Type::foo`) surface first
/// without allocating intermediate formatted strings.
fn usage_line_rank(trimmed_line: &str, ident: &str) -> u8 {
    let mut best_rank = 2u8;
    let mut search_from = 0usize;
    while let Some(rel) = trimmed_line[search_from..].find(ident) {
        let start = search_from + rel;
        let end = start + ident.len();
        let before = &trimmed_line[..start];
        let after = &trimmed_line[end..];
        let before_ok = before.chars().next_back().is_none_or(|c| !is_ident_char(c));
        let after_ok = after.chars().next().is_none_or(|c| !is_ident_char(c));
        if before_ok && after_ok {
            let has_call_paren = after.starts_with('(');
            let is_member_or_scope =
                before.ends_with('.') || before.ends_with("::") || before.ends_with("->");
            if (is_member_or_scope && has_call_paren) || before.ends_with("::") {
                return 0;
            }
            if has_call_paren {
                best_rank = best_rank.min(1);
            }
        }
        let step = trimmed_line[start..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        search_from = start + step;
    }
    best_rank
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use tempfile::tempdir;

    use super::*;
    use crate::kernel::LspPoolConfig;

    #[test]
    fn finds_method_callers_excluding_declaration_comments_and_strings() {
        let dir = tempdir().unwrap();
        let cache = dir.path().join(".cache");
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();

        let service_file = repo.join("OrderService.java");
        let service_src = "\
public class OrderService {
    public void createOrder(String id) {
        // createOrder(commentOnly)
        String msg = \"createOrder(inString)\";
    }
}
";
        std::fs::write(&service_file, service_src).unwrap();

        let controller_file = repo.join("OrderController.java");
        std::fs::write(
            &controller_file,
            "\
public class OrderController {
    private OrderService orderService;
    public void submit() {
        orderService.createOrder(\"1001\");
    }
}
",
        )
        .unwrap();

        let kernel = CodeKernel::new(cache, LspPoolConfig::default()).unwrap();
        let usages = kernel.find_usages_fallback(
            &repo,
            &service_file,
            &LanguageId::new("java"),
            service_src,
            1,
            18,
            50,
        );
        assert_eq!(usages.len(), 1, "expected only the real caller, got: {usages:?}");
        let hit_path = usages[0].location.path.as_os_str().to_string_lossy();
        assert!(
            hit_path.ends_with("OrderController.java"),
            "unexpected path: {hit_path}"
        );
        assert_eq!(usages[0].location.range.start.line, 3);
        assert!(
            usages[0]
                .preview
                .as_deref()
                .is_some_and(|p| p.contains("orderService.createOrder"))
        );
    }

    #[test]
    fn narrows_member_call_definition_by_receiver_type_without_ambiguous_chooser() {
        let dir = tempdir().unwrap();
        let cache = dir.path().join(".cache");
        let repo = dir.path().join("repo");
        let pkg = repo.join("src/main/java/com/demo");
        std::fs::create_dir_all(&pkg).unwrap();

        let iface_file = pkg.join("RuntimeInstanceService.java");
        std::fs::write(
            &iface_file,
            "\
package com.demo;
public interface RuntimeInstanceService {
    int queryRunningReplicaCount(String app);
}
",
        )
        .unwrap();

        let impl_file = pkg.join("RuntimeInstanceServiceImpl.java");
        std::fs::write(
            &impl_file,
            "\
package com.demo;
public class RuntimeInstanceServiceImpl implements RuntimeInstanceService {
    @Override
    public int queryRunningReplicaCount(String app) {
        return 1;
    }
}
",
        )
        .unwrap();

        let caller_file = pkg.join("DeployHandler.java");
        let caller_src = "\
package com.demo;
import com.demo.RuntimeInstanceService;
public class DeployHandler {
    private final RuntimeInstanceService runtimeInstanceService;
    public void check(String app) {
        int count = runtimeInstanceService.queryRunningReplicaCount(app);
    }
}
";
        std::fs::write(&caller_file, caller_src).unwrap();

        let kernel = CodeKernel::new(cache, LspPoolConfig::default()).unwrap();
        let index = kernel.open_index(&repo).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while index.symbols_named("queryRunningReplicaCount", None, 16).len() < 2
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(25));
        }

        let locs = kernel.index_fallback_definitions(
            &index,
            caller_src,
            5,
            48,
            &caller_file,
            Some(&repo),
        );
        assert_eq!(
            locs.len(),
            1,
            "expected direct single-target jump to RuntimeInstanceService, got: {locs:?}"
        );
        let target = locs[0].path.as_os_str().to_string_lossy();
        assert!(
            target.ends_with("RuntimeInstanceService.java"),
            "expected interface declaration, got: {target}"
        );
    }

    #[test]
    fn resolves_class_definition_from_parameter_type_without_showing_usages() {
        let dir = tempdir().unwrap();
        let cache = dir.path().join(".cache");
        let repo = dir.path().join("repo");
        let dto_dir = repo.join("src/main/java/com/demo/dto");
        let svc_dir = repo.join("src/main/java/com/demo/service");
        std::fs::create_dir_all(&dto_dir).unwrap();
        std::fs::create_dir_all(&svc_dir).unwrap();

        let dto_file = dto_dir.join("AppPackageQueryDTO.java");
        let dto_src = "\
package com.demo.dto;
public class AppPackageQueryDTO {
    private String name;
}
";
        std::fs::write(&dto_file, dto_src).unwrap();

        let svc_file = svc_dir.join("AppPackageService.java");
        let svc_src = "\
package com.demo.service;
import com.demo.dto.AppPackageQueryDTO;
public interface AppPackageService {
    PageResult<AppPackageVO> pagePackages(Long appId, AppPackageQueryDTO query);
}
";
        std::fs::write(&svc_file, svc_src).unwrap();

        let java = LanguageId::new("java");
        assert!(!is_declaration_at_pos(svc_src, 3, 58, &java));
        assert!(!is_declaration_at_pos(svc_src, 3, 18, &java));
        assert!(is_declaration_at_pos(svc_src, 3, 32, &java));
        assert!(is_declaration_at_pos(dto_src, 1, 18, &java));

        let kernel = CodeKernel::new(cache, LspPoolConfig::default()).unwrap();
        let defs = kernel.find_definition_by_search(&repo, &svc_file, &java, svc_src, 3, 58);
        assert_eq!(defs.len(), 1, "expected only the class declaration, got: {defs:?}");
        let hit = defs[0].path.as_os_str().to_string_lossy();
        assert!(hit.ends_with("AppPackageQueryDTO.java"), "unexpected hit: {hit}");
        assert_eq!(defs[0].range.start.line, 1);
    }

    #[test]
    fn refreshes_stale_index_hits_and_disambiguates_overloaded_methods() {
        let dir = tempdir().unwrap();
        let cache = dir.path().join(".cache");
        let repo = dir.path().join("repo");
        let svc_dir = repo.join("src/main/java/com/demo/service");
        let ctrl_dir = repo.join("src/main/java/com/demo/web");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::create_dir_all(&ctrl_dir).unwrap();

        let svc_file = svc_dir.join("AppPackageService.java");
        let initial_svc = "\
package com.demo.service;
public class AppPackageService {
    public String pagePackages(Long appId) {
        return \"one\";
    }
    public String pagePackages(Long appId, String query) {
        return \"two\";
    }
}
";
        std::fs::write(&svc_file, initial_svc).unwrap();

        let ctrl_file = ctrl_dir.join("AppController.java");
        let ctrl_src = "\
package com.demo.web;
import com.demo.service.AppPackageService;
public class AppController {
    private final AppPackageService appPackageService;
    public String list(Long id, String query) {
        return appPackageService.pagePackages(id, query);
    }
}
";
        std::fs::write(&ctrl_file, ctrl_src).unwrap();

        let kernel = CodeKernel::new(cache, LspPoolConfig::default()).unwrap();
        let index = kernel.open_index(&repo).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while index.symbols_named("pagePackages", None, 16).len() < 2
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(25));
        }

        let updated_svc = "\
package com.demo.service;
public class AppPackageService {

    // Added comments and query builder lines above so old line 2 is blank and line 5 is `.eq(...)`
    private void helper() {
        query.eq(true, \"status\");
    }

    public String pagePackages(Long appId) {
        return \"one\";
    }

    public String pagePackages(Long appId, String query) {
        return \"two\";
    }
}
";
        std::fs::write(&svc_file, updated_svc).unwrap();

        let defs = kernel.index_fallback_definitions(
            &index,
            ctrl_src,
            5,
            36,
            &ctrl_file,
            Some(&repo),
        );
        assert_eq!(defs.len(), 1, "expected single arity-matched live overload, got: {defs:?}");
        assert_eq!(
            defs[0].range.start.line, 12,
            "expected live line 12 (2-param overload), got line {}",
            defs[0].range.start.line
        );
    }

    #[test]
    fn hover_highlights_private_method_and_types_but_not_keywords_or_strings() {
        let java = LanguageId::new("java");
        let line = "    private String buildDefaultInstallSnippet(DevopsAppPackageVersion entity) {";
        assert_eq!(navigable_identifier_on_line(line, 6, &java), None);
        assert_eq!(navigable_identifier_on_line(line, 14, &java), Some((12, 18)));
        assert_eq!(navigable_identifier_on_line(line, 25, &java), Some((19, 45)));
        assert_eq!(navigable_identifier_on_line(line, 52, &java), Some((46, 69)));
        assert_eq!(navigable_identifier_on_line(line, 72, &java), Some((70, 76)));
        assert_eq!(
            navigable_identifier_on_line("    // buildDefaultInstallSnippet", 10, &java),
            None
        );
        assert_eq!(
            navigable_identifier_on_line("    String s = \"buildDefaultInstallSnippet\";", 20, &java),
            None
        );
    }

    #[test]
    fn resolves_local_variable_parameter_and_field_declarations_respecting_scope() {
        let path = PathBuf::from("/repo/DeepfakeService.java");
        let java = LanguageId::new("java");
        let src = "\
public class DeepfakeService {
    private final String secretKey;

    public void otherMethod() {
        String deepfakeCheckReqBOBuilder = \"unrelated\";
        System.out.println(deepfakeCheckReqBOBuilder);
    }

    public void check(ReqContext reqContext, String secretKey) {
        DeepfakeCheckReqBO.DeepfakeCheckReqBOBuilder deepfakeCheckReqBOBuilder = DeepfakeCheckReqBO.builder();
        // comment mentioning deepfakeCheckReqBOBuilder
        if (reqContext.isFastDetect()) {
            String inner = \"x\";
            deepfakeCheckReqBOBuilder.fileBase64(inner);
        } else {
            deepfakeCheckReqBOBuilder.fileUrl(reqContext.getDetectURL());
            doSomething(deepfakeCheckReqBOBuilder, reqContext);
            String s = this.secretKey + secretKey;
        }
        for (int i = 0; i < 10; i++) {
            int j = i;
        }
    }
}
";
        // 1. Clicking `deepfakeCheckReqBOBuilder` inside `else` jumps to line 9 (NOT line 4 in `otherMethod`!).
        let else_line = 15u32;
        let col_builder = src
            .lines()
            .nth(else_line as usize)
            .unwrap()
            .find("deepfakeCheckReqBOBuilder")
            .unwrap() as u32;
        let loc = find_in_file_value_declaration(&path, &java, src, else_line, col_builder + 4)
            .expect("must resolve local builder declaration");
        assert_eq!(loc.range.start.line, 9);
        assert!(is_declaration_at_pos(src, 9, loc.range.start.col + 2, &java));
        assert!(!is_declaration_at_pos(src, else_line, col_builder + 2, &java));

        // 2. Clicking the TYPE `DeepfakeCheckReqBOBuilder` on line 9 is NOT treated as declaring the variable.
        let col_type = src
            .lines()
            .nth(9)
            .unwrap()
            .find("DeepfakeCheckReqBOBuilder")
            .unwrap() as u32;
        assert!(!is_declaration_at_pos(src, 9, col_type + 2, &java));

        // 3. Clicking `reqContext` inside `else` jumps to parameter on line 8.
        let col_req = src
            .lines()
            .nth(else_line as usize)
            .unwrap()
            .find("reqContext")
            .unwrap() as u32;
        let loc_req = find_in_file_value_declaration(&path, &java, src, else_line, col_req + 2)
            .expect("must resolve parameter declaration");
        assert_eq!(loc_req.range.start.line, 8);

        // 4. Clicking `.fileUrl` (member on receiver) must return None so method resolution handles it.
        let col_method = src
            .lines()
            .nth(else_line as usize)
            .unwrap()
            .find("fileUrl")
            .unwrap() as u32;
        assert!(
            find_in_file_value_declaration(&path, &java, src, else_line, col_method + 2).is_none()
        );

        // 5. `doSomething(deepfakeCheckReqBOBuilder, reqContext)` is a call, NOT a declaration.
        let call_line = 16u32;
        let col_call_arg = src
            .lines()
            .nth(call_line as usize)
            .unwrap()
            .find("deepfakeCheckReqBOBuilder")
            .unwrap() as u32;
        assert!(!is_declaration_at_pos(src, call_line, col_call_arg + 2, &java));
        let loc_from_arg =
            find_in_file_value_declaration(&path, &java, src, call_line, col_call_arg + 2)
                .expect("must resolve from call argument");
        assert_eq!(loc_from_arg.range.start.line, 9);

        // 6. `this.secretKey` jumps to class field on line 1, while bare `secretKey` jumps to param on line 8!
        let field_use_line = 17u32;
        let line17 = src.lines().nth(field_use_line as usize).unwrap();
        let col_this_sk = line17.find("this.secretKey").unwrap() as u32 + 5;
        let col_bare_sk = line17.rfind("secretKey").unwrap() as u32;
        assert_eq!(
            find_in_file_value_declaration(&path, &java, src, field_use_line, col_this_sk)
                .unwrap()
                .range
                .start
                .line,
            1
        );
        assert_eq!(
            find_in_file_value_declaration(&path, &java, src, field_use_line, col_bare_sk)
                .unwrap()
                .range
                .start
                .line,
            8
        );

        // 7. Same-line `for (int i = 0; i < 10; i++)` resolves `i < 10` back to `int i = 0`.
        let for_line = 19u32;
        let col_i_cond = src
            .lines()
            .nth(for_line as usize)
            .unwrap()
            .find("i < 10")
            .unwrap() as u32;
        let loc_i = find_in_file_value_declaration(&path, &java, src, for_line, col_i_cond)
            .expect("must resolve for-loop variable");
        assert_eq!(loc_i.range.start.line, 19);
        assert!(loc_i.range.start.col < col_i_cond);
    }

    #[test]
    fn resolves_local_vars_in_rust_ts_go_and_python() {
        let rust = LanguageId::new("rust");
        let rs_src = "fn run(input: &str) {\n    let mut builder = String::new();\n    builder.push_str(input);\n}\n";
        let loc_rs =
            find_in_file_value_declaration(Path::new("/a.rs"), &rust, rs_src, 2, 6).unwrap();
        assert_eq!(loc_rs.range.start.line, 1);

        let ts = LanguageId::new("typescript");
        let ts_src = "function f(req: Req) {\n  const token = req.id;\n  console.log(token);\n}\n";
        let loc_ts =
            find_in_file_value_declaration(Path::new("/a.ts"), &ts, ts_src, 2, 16).unwrap();
        assert_eq!(loc_ts.range.start.line, 1);

        let go = LanguageId::new("go");
        let go_src = "func handle(ctx Context) {\n\tcfg, err := load(ctx)\n\tuse(cfg, err)\n}\n";
        let loc_go =
            find_in_file_value_declaration(Path::new("/a.go"), &go, go_src, 2, 6).unwrap();
        assert_eq!(loc_go.range.start.line, 1);

        let py = LanguageId::new("python");
        let py_src = "def check(req):\n    if True:\n        hidden = 1\n    builder = make(req)\n    return builder\n";
        let loc_py =
            find_in_file_value_declaration(Path::new("/a.py"), &py, py_src, 4, 13).unwrap();
        assert_eq!(loc_py.range.start.line, 3);
    }

    #[test]
    fn non_ascii_whole_word_and_rust_lifetimes_never_panic_or_misparsed() {
        // Non-ASCII prefix matching inside a longer identifier must advance by UTF-8 char length.
        assert_eq!(find_whole_word("中文名变量 = 中文名", "中文名"), Some("中文名变量 = ".len()));
        assert_eq!(usage_line_rank("中文名变量.中文名()", "中文名"), 0);

        // Rust lifetimes `'a` / `'static` must not swallow subsequent identifiers as char literals.
        let rust = LanguageId::new("rust");
        let line = "fn parse<'a>(input: &'a str, target: &'static MyType) -> usize {";
        let col = line[..line.find("MyType").unwrap()].chars().count() as u32;
        let span = navigable_identifier_on_line(line, col, &rust).expect("MyType must be navigable");
        let s: String = line.chars().skip(span.0 as usize).take((span.1 - span.0) as usize).collect();
        assert_eq!(s, "MyType");

        // Python trailing `#` comments must not be navigable.
        let py = LanguageId::new("python");
        let py_line = "x = compute() # fakeSymbol";
        let py_col = py_line[..py_line.find("fakeSymbol").unwrap()].chars().count() as u32;
        assert_eq!(navigable_identifier_on_line(py_line, py_col, &py), None);
    }
}
