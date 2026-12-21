//! Core facade over OpenIDEA's standalone Rust crates with lazy subproject LSP governance.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ide_core::event::NullSink;
use ide_core::{CancellationToken, DocId, LanguageId, Location, OutlineItem, Pos, Range, SharedSink};
use ide_index::{FileMatch, IndexRoots, IndexStatus, ProjectIndex, SymbolFilter, SymbolMatch};
use ide_language::{FoldRange, LanguageRegistry, Syntax, SyntaxCache};
use ide_lsp::types::{GotoKind, Hover, ServerInfo, VirtualDocument};
use ide_lsp::{LspManager, ServersFn};
use ide_search::{FileMatches, SearchContext, SearchQuery, SearchScope, SearchSummary};
use ide_tools::{InstallEvent, ToolInfo, ToolKind, ToolStatus, Tools};
use tokio::sync::Mutex as AsyncMutex;

use crate::highlight::{HighlightEngine, HighlightSpan};
use crate::subproject::{CodeLanguage, SubprojectKey, detect_subproject_root};

/// Default directory names excluded from background indexing to keep polyglot workspaces fast.
pub const DEFAULT_INDEX_EXCLUDES: &[&str] = &[
    "**/.git/**",
    "**/.idea/**",
    "**/.worktrees/**",
    "**/target/**",
    "**/node_modules/**",
    "**/dist/**",
    "**/build/**",
    "**/logs/**",
];

/// Configuration for the lazy subproject LSP pool.
#[derive(Debug, Clone)]
pub struct LspPoolConfig {
    /// Maximum number of subproject LSP managers kept alive concurrently (LRU eviction).
    pub max_active: usize,
    /// Idle duration after which a subproject LSP manager is shut down automatically.
    pub idle_timeout: Duration,
}

impl Default for LspPoolConfig {
    fn default() -> Self {
        Self {
            max_active: 4,
            idle_timeout: Duration::from_secs(15 * 60),
        }
    }
}

/// Result of opening a document in the lazy LSP pool.
#[derive(Debug, Clone)]
pub struct OpenedDoc {
    pub doc_id: DocId,
    pub language: LanguageId,
    pub subproject: SubprojectKey,
}

/// Summary of an active subproject LSP entry for status reporting and testing.
#[derive(Debug, Clone)]
pub struct ActiveLspEntry {
    pub subproject: SubprojectKey,
    pub idle_for: Duration,
    pub servers: Vec<ServerInfo>,
}

struct ManagedLsp {
    manager: Arc<LspManager>,
    last_used: Instant,
}

/// Lazily creates one `LspManager` per `(subproject_root, language)` and evicts
/// least-recently-used or long-idle managers so polyglot workspaces stay low-memory.
pub struct LspPool {
    languages: Arc<LanguageRegistry>,
    sink: SharedSink,
    config: LspPoolConfig,
    servers_hook: std::sync::RwLock<Option<Arc<ServersFn>>>,
    next_doc_id: AtomicU32,
    entries: AsyncMutex<HashMap<SubprojectKey, ManagedLsp>>,
}

impl LspPool {
    pub fn new(languages: Arc<LanguageRegistry>, sink: SharedSink, config: LspPoolConfig) -> Self {
        Self {
            languages,
            sink,
            config,
            servers_hook: std::sync::RwLock::new(None),
            next_doc_id: AtomicU32::new(1),
            entries: AsyncMutex::new(HashMap::new()),
        }
    }

    /// Registers a hook that customizes the LSP server list per language (e.g. selecting
    /// `java-support-lite` vs `jdtls` or injecting custom binary paths).
    pub fn set_servers_hook(&self, hook: Arc<ServersFn>) {
        *self.servers_hook.write().expect("servers_hook lock") = Some(hook);
    }

    pub fn next_doc_id(&self) -> DocId {
        DocId(self.next_doc_id.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns (or lazily creates) the `LspManager` for `key`, evicting the oldest manager
    /// if the active pool exceeds `max_active`.
    pub async fn get_or_create(&self, key: &SubprojectKey) -> Arc<LspManager> {
        let evicted = {
            let mut map = self.entries.lock().await;
            if let Some(entry) = map.get_mut(key) {
                entry.last_used = Instant::now();
                return Arc::clone(&entry.manager);
            }

            let mut evicted = None;
            if self.config.max_active > 0
                && map.len() >= self.config.max_active
                && let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(k, _)| k.clone())
            {
                evicted = map.remove(&oldest_key);
            }

            let manager =
                LspManager::new(key.root.clone(), Arc::clone(&self.languages), Arc::clone(&self.sink));
            if let Some(hook) = self.servers_hook.read().expect("servers_hook lock").clone() {
                manager.set_servers_hook(Box::new(move |lang, defaults| hook(lang, defaults)));
            }
            map.insert(
                key.clone(),
                ManagedLsp {
                    manager: Arc::clone(&manager),
                    last_used: Instant::now(),
                },
            );
            (manager, evicted)
        };

        if let Some(old) = evicted.1 {
            old.manager.shutdown_all().await;
        }
        evicted.0
    }

    /// Opens a file in its owning subproject's `LspManager` (lazily starting the language server).
    pub async fn open_file(
        &self,
        workspace_root: &Path,
        file_path: &Path,
        text: &str,
    ) -> OpenedDoc {
        let first_line = text.lines().next();
        let language = self.languages.detect(file_path, first_line);
        let code_lang = CodeLanguage::from_language_id(&language);
        let subproject_root = detect_subproject_root(workspace_root, file_path, code_lang);
        let subproject = SubprojectKey {
            root: subproject_root,
            language: code_lang,
        };
        let manager = self.get_or_create(&subproject).await;
        let doc_id = self.next_doc_id();
        manager.did_open(doc_id, file_path, &language, 1, text);
        OpenedDoc {
            doc_id,
            language,
            subproject,
        }
    }

    /// Opens a virtual read-only document (e.g. `jdt://` or `jar:` library class) on its
    /// owning subproject's `LspManager` so chained jumps inside dependencies also work.
    pub async fn open_virtual_file(
        &self,
        subproject: SubprojectKey,
        uri: &str,
        language: &LanguageId,
        text: &str,
    ) -> OpenedDoc {
        let manager = self.get_or_create(&subproject).await;
        let doc_id = self.next_doc_id();
        manager.did_open_virtual(doc_id, uri, language, 1, text);
        OpenedDoc {
            doc_id,
            language: language.clone(),
            subproject,
        }
    }

    pub async fn did_save(&self, doc: &OpenedDoc, text: &str) {
        let manager = {
            let map = self.entries.lock().await;
            map.get(&doc.subproject).map(|e| Arc::clone(&e.manager))
        };
        if let Some(manager) = manager {
            manager.did_save(doc.doc_id, text);
        }
    }

    pub async fn did_close(&self, doc: &OpenedDoc) {
        let manager = {
            let map = self.entries.lock().await;
            map.get(&doc.subproject).map(|e| Arc::clone(&e.manager))
        };
        if let Some(manager) = manager {
            manager.did_close(doc.doc_id);
        }
    }

    pub async fn virtual_document(
        &self,
        subproject: &SubprojectKey,
        uri: &str,
    ) -> Result<VirtualDocument> {
        let manager = self.get_or_create(subproject).await;
        manager
            .virtual_document(uri)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    pub async fn servers_for(&self, subproject: &SubprojectKey) -> Vec<ServerInfo> {
        let manager = {
            let map = self.entries.lock().await;
            map.get(subproject).map(|e| Arc::clone(&e.manager))
        };
        manager.map(|m| m.servers()).unwrap_or_default()
    }

    /// Reconfigures all active `LspManager`s after a managed language server finishes installing,
    /// restarting any server previously marked `Missing` so open files attach immediately.
    pub async fn reconfigure_all(&self) {
        let managers: Vec<Arc<LspManager>> = {
            let map = self.entries.lock().await;
            map.values().map(|e| Arc::clone(&e.manager)).collect()
        };
        for manager in managers {
            manager.reconfigure().await;
            for server in manager.servers() {
                if matches!(server.status, ide_core::event::ServerStatus::Missing) {
                    let _ = manager.restart(server.id).await;
                }
            }
        }
    }

    pub async fn has_ready_server(&self, subproject: &SubprojectKey) -> bool {
        self.servers_for(subproject)
            .await
            .iter()
            .any(|s| matches!(s.status, ide_core::event::ServerStatus::Ready))
    }

    pub async fn goto_definition(&self, doc: &OpenedDoc, pos: Pos) -> Result<Vec<Location>> {
        let manager = self.get_or_create(&doc.subproject).await;
        manager
            .goto(doc.doc_id, pos, GotoKind::Definition)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Interactive `goto_definition` bounded by `timeout`; returns immediately when no server
    /// for this subproject is `Ready` so jumps never stall behind a cold or missing LSP.
    pub async fn goto_definition_fast(
        &self,
        doc: &OpenedDoc,
        pos: Pos,
        timeout: Duration,
    ) -> Vec<Location> {
        if !self.has_ready_server(&doc.subproject).await {
            return Vec::new();
        }
        match tokio::time::timeout(timeout, self.goto_definition(doc, pos)).await {
            Ok(Ok(locs)) => locs,
            _ => Vec::new(),
        }
    }

    pub async fn goto_implementation(&self, doc: &OpenedDoc, pos: Pos) -> Result<Vec<Location>> {
        let manager = self.get_or_create(&doc.subproject).await;
        manager
            .goto(doc.doc_id, pos, GotoKind::Implementation)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Interactive `goto_implementation` bounded by `timeout`; skips immediately if no server
    /// is `Ready`.
    pub async fn goto_implementation_fast(
        &self,
        doc: &OpenedDoc,
        pos: Pos,
        timeout: Duration,
    ) -> Vec<Location> {
        if !self.has_ready_server(&doc.subproject).await {
            return Vec::new();
        }
        match tokio::time::timeout(timeout, self.goto_implementation(doc, pos)).await {
            Ok(Ok(locs)) => locs,
            _ => Vec::new(),
        }
    }

    /// Finds workspace-wide references/callers via OpenIDEA's `LspManager::references_streaming`
    /// (`textDocument/references` + JDT.LS `openidea.java.usages` extension), bounded by `timeout`.
    /// Returns immediately when no language server is `Ready`.
    pub async fn find_references_fast(
        &self,
        doc: &OpenedDoc,
        pos: Pos,
        timeout: Duration,
    ) -> Vec<Location> {
        if !self.has_ready_server(&doc.subproject).await {
            return Vec::new();
        }
        let manager = self.get_or_create(&doc.subproject).await;
        let cancel = CancellationToken::new();
        let cancel_on_timeout = cancel.clone();
        match tokio::time::timeout(
            timeout,
            manager.references_streaming(doc.doc_id, pos, false, true, false, cancel, None),
        )
        .await
        {
            Ok(Ok(refs)) => refs.locations,
            _ => {
                cancel_on_timeout.cancel();
                Vec::new()
            }
        }
    }

    pub async fn hover(&self, doc: &OpenedDoc, pos: Pos) -> Result<Option<Hover>> {
        if !self.has_ready_server(&doc.subproject).await {
            return Ok(None);
        }
        let manager = self.get_or_create(&doc.subproject).await;
        match tokio::time::timeout(
            Duration::from_millis(700),
            manager.hover(doc.doc_id, pos, CancellationToken::new()),
        )
        .await
        {
            Ok(res) => res.map_err(|e| anyhow::anyhow!("{e}")),
            Err(_) => Ok(None),
        }
    }

    pub async fn document_symbols(&self, doc: &OpenedDoc) -> Result<Option<Vec<OutlineItem>>> {
        let manager = self.get_or_create(&doc.subproject).await;
        manager
            .document_symbols(doc.doc_id)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Shuts down and removes all subproject managers idle longer than `idle_timeout`.
    pub async fn evict_idle(&self) -> usize {
        let cutoff = Instant::now()
            .checked_sub(self.config.idle_timeout)
            .unwrap_or_else(Instant::now);
        let stale: Vec<ManagedLsp> = {
            let mut map = self.entries.lock().await;
            let keys: Vec<SubprojectKey> = map
                .iter()
                .filter(|(_, entry)| entry.last_used <= cutoff)
                .map(|(k, _)| k.clone())
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        let count = stale.len();
        for entry in stale {
            entry.manager.shutdown_all().await;
        }
        count
    }

    pub async fn active_entries(&self) -> Vec<ActiveLspEntry> {
        let map = self.entries.lock().await;
        let now = Instant::now();
        map.iter()
            .map(|(k, entry)| ActiveLspEntry {
                subproject: k.clone(),
                idle_for: now.saturating_duration_since(entry.last_used),
                servers: entry.manager.servers(),
            })
            .collect()
    }

    pub async fn shutdown_all(&self) {
        let drained: Vec<ManagedLsp> = {
            let mut map = self.entries.lock().await;
            map.drain().map(|(_, v)| v).collect()
        };
        for entry in drained {
            entry.manager.shutdown_all().await;
        }
    }
}

/// Entrypoint owning shared OpenIDEA language/syntax services, cache directory, managed tools,
/// and the lazy subproject LSP pool.
pub struct CodeKernel {
    languages: Arc<LanguageRegistry>,
    syntax: Arc<Syntax>,
    syntax_cache: Arc<SyntaxCache>,
    highlighter: Arc<HighlightEngine>,
    sink: SharedSink,
    app_data_dir: PathBuf,
    cache_dir: PathBuf,
    lsp_pool: LspPool,
}

impl CodeKernel {
    /// Creates a `CodeKernel` storing all index/LSP caches under `cache_dir`
    /// (never inside the opened project workspace) and exposing managed LSP binaries
    /// from `<app_data_dir>/tools/` on `PATH`.
    pub fn new(cache_dir: PathBuf, lsp_config: LspPoolConfig) -> Result<Self> {
        let app_data_dir = cache_dir
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(Self::default_app_data_dir);
        std::fs::create_dir_all(&cache_dir)
            .with_context(|| format!("failed to create code cache dir '{}'", cache_dir.display()))?;
        ide_tools::extend_process_path(&app_data_dir);

        let languages = Arc::new(
            LanguageRegistry::load(None)
                .map_err(|e| anyhow::anyhow!("failed to load OpenIDEA language registry: {e}"))?,
        );
        let syntax = Arc::new(Syntax::with_languages(&languages.all()));
        let syntax_cache = Arc::new(SyntaxCache::new(Arc::clone(&syntax)));
        let highlighter = Arc::new(HighlightEngine::new(Arc::clone(&syntax)));
        let sink: SharedSink = Arc::new(NullSink);
        let lsp_pool = LspPool::new(Arc::clone(&languages), Arc::clone(&sink), lsp_config);
        Ok(Self {
            languages,
            syntax,
            syntax_cache,
            highlighter,
            sink,
            app_data_dir,
            cache_dir,
            lsp_pool,
        })
    }

    /// Default application data directory for AIO (`<data_local_dir>/all-in-one`).
    pub fn default_app_data_dir() -> PathBuf {
        dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("all-in-one")
    }

    /// Default cache directory inside AIO's local application data folder.
    pub fn default_cache_dir() -> PathBuf {
        Self::default_app_data_dir().join("code-index")
    }

    pub fn app_data_dir(&self) -> &Path {
        &self.app_data_dir
    }

    /// Returns managed/system tool status for the primary language servers serving `lang`.
    pub fn language_server_tools(&self, lang: &LanguageId) -> Vec<ToolInfo> {
        let Some(cfg) = self.languages.get(lang) else {
            return Vec::new();
        };
        let all_langs = self.languages.all();
        let tools = Tools::new(&self.app_data_dir);
        cfg.language_servers
            .iter()
            .filter_map(|srv| tools.info(&srv.name, &all_langs).ok())
            .filter(|info| info.kind == ToolKind::LanguageServer && !info.companion)
            .collect()
    }

    /// Picks the primary installable language server for `lang` when none of its servers
    /// are currently installed or on `PATH`.
    pub fn missing_installable_server(&self, lang: &LanguageId) -> Option<ToolInfo> {
        let list = self.language_server_tools(lang);
        let any_present = list.iter().any(|t| {
            matches!(
                t.status,
                ToolStatus::Installed | ToolStatus::OnPath | ToolStatus::Custom
            )
        });
        if any_present {
            return None;
        }
        list.into_iter().find(|t| t.can_install)
    }

    /// Installs a managed language server into `<app_data_dir>/tools/` (blocking I/O;
    /// call from `spawn_blocking`) and extends the process `PATH` upon completion.
    pub fn install_language_server(
        &self,
        server_name: &str,
        cancel: &CancellationToken,
        on_event: impl Fn(InstallEvent),
    ) -> Result<ToolInfo> {
        let all_langs = self.languages.all();
        let tools = Tools::new(&self.app_data_dir);
        let info = tools
            .install(server_name, &all_langs, cancel, &on_event)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ide_tools::extend_process_path(&self.app_data_dir);
        Ok(info)
    }

    /// Extracts the identifier under 0-based `(line, col_utf16)` and queries `ProjectIndex`
    /// for in-workspace symbol definitions (instant in-memory lookup used while LSP is warming
    /// up, missing, or unresponsive).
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

        let current_norm = crate::paths::normalize_comparable_path(current_path);
        let subproject_norm = subproject_root.map(crate::paths::normalize_comparable_path);

        // Exclude the exact token under the cursor.
        let mut hits: Vec<SymbolMatch> = raw_hits
            .into_iter()
            .filter(|m| {
                !(crate::paths::normalize_comparable_path(Path::new(m.path.as_os_str()))
                    == current_norm
                    && m.range.start.line == line
                    && col_utf16 >= m.range.start.col
                    && col_utf16 <= m.range.end.col)
            })
            .collect();
        if hits.is_empty() {
            return Vec::new();
        }

        // Prefer real definitions over prototypes/forward declarations when available.
        if hits.iter().any(|m| m.definition) {
            hits.retain(|m| m.definition);
        }

        // Parse explicit imports (`import com.foo.Bar;` -> `Bar` => `com/foo/Bar`) and package.
        let mut explicit_imports: HashMap<String, Vec<String>> = HashMap::new();
        let mut package_prefixes: Vec<String> = Vec::new();
        for raw in text.lines().take(200) {
            let trimmed = raw.trim();
            if let Some(pkg) = trimmed
                .strip_prefix("package ")
                .map(|s| s.trim_end_matches(';').trim())
                && !pkg.is_empty()
            {
                package_prefixes.push(format!("{}/", pkg.replace('.', "/")));
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("import ") {
                let rest = rest.trim_end_matches(';').trim();
                let rest = rest.strip_prefix("static ").unwrap_or(rest).trim();
                if let Some(prefix) = rest.strip_suffix(".*") {
                    package_prefixes.push(format!("{}/", prefix.replace('.', "/")));
                } else if let Some((_, short_name)) = rest.rsplit_once('.') {
                    explicit_imports
                        .entry(short_name.to_owned())
                        .or_default()
                        .push(rest.replace('.', "/"));
                }
            }
        }

        let matches_type_path = |m: &SymbolMatch, type_name: &str| -> bool {
            let container_ok = m.container.as_deref() == Some(type_name);
            let stem_ok = Path::new(m.path.as_os_str())
                .file_stem()
                .and_then(|s| s.to_str())
                == Some(type_name);
            container_ok || stem_ok
        };
        let matches_import_path = |m: &SymbolMatch, type_name: &str| -> bool {
            let Some(sfxs) = explicit_imports.get(type_name) else {
                return false;
            };
            let norm = crate::paths::normalize_comparable_path(Path::new(m.path.as_os_str()));
            let norm_lower = norm.to_ascii_lowercase();
            sfxs.iter()
                .any(|sfx| norm_lower.contains(&sfx.to_ascii_lowercase()))
        };
        let matches_subproject = |m: &SymbolMatch| -> bool {
            subproject_norm.as_ref().is_some_and(|root| {
                let norm = crate::paths::normalize_comparable_path(Path::new(m.path.as_os_str()));
                norm == *root
                    || norm
                        .strip_prefix(root.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        };
        let matches_same_file = |m: &SymbolMatch| -> bool {
            crate::paths::normalize_comparable_path(Path::new(m.path.as_os_str())) == current_norm
        };

        // Narrow step 1: If this is a member access (`receiver.method`, `Receiver::method`,
        // `receiver->method`), resolve the receiver's declared type in the current file and
        // narrow straight to that container so `service.foo()` jumps directly to `Service.foo()`
        // instead of showing a chooser with both `Service` and `ServiceImpl`.
        let receiver_token = extract_member_receiver(text, line, word_range.start.col);
        if let Some(ref recv) = receiver_token {
            if recv == "this" || recv == "self" {
                let same_file_hits: Vec<SymbolMatch> =
                    hits.iter().filter(|m| matches_same_file(m)).cloned().collect();
                if !same_file_hits.is_empty() {
                    hits = same_file_hits;
                }
            } else if let Some(recv_type) = resolve_receiver_type_in_file(text, recv) {
                let by_container: Vec<SymbolMatch> = hits
                    .iter()
                    .filter(|m| matches_type_path(m, &recv_type))
                    .cloned()
                    .collect();
                if !by_container.is_empty() {
                    let by_import: Vec<SymbolMatch> = by_container
                        .iter()
                        .filter(|m| matches_import_path(m, &recv_type))
                        .cloned()
                        .collect();
                    hits = if !by_import.is_empty() {
                        by_import
                    } else {
                        by_container
                    };
                }
            }
        } else {
            // Bare call / type reference:
            // 1) Exact import match for `ident` (e.g. Ctrl+Clicking an imported class name)
            let by_import: Vec<SymbolMatch> = hits
                .iter()
                .filter(|m| matches_import_path(m, &ident))
                .cloned()
                .collect();
            if !by_import.is_empty() {
                hits = by_import;
            } else {
                // 2) Same-file definition (e.g. bare call to a private/helper method in this class)
                let same_file_hits: Vec<SymbolMatch> =
                    hits.iter().filter(|m| matches_same_file(m)).cloned().collect();
                if !same_file_hits.is_empty() {
                    hits = same_file_hits;
                }
            }
        }

        // Narrow step 2: Prefer hits inside the active subproject when multi-repo siblings exist.
        if hits.len() > 1 {
            let in_sub: Vec<SymbolMatch> =
                hits.iter().filter(|m| matches_subproject(m)).cloned().collect();
            if !in_sub.is_empty() {
                hits = in_sub;
            }
        }

        // Narrow step 3: If still multiple hits (e.g. same-package type or imported container),
        // prefer those whose container is explicitly imported or in the current package.
        if hits.len() > 1 && !explicit_imports.is_empty() {
            let imported_container: Vec<SymbolMatch> = hits
                .iter()
                .filter(|m| {
                    m.container
                        .as_deref()
                        .is_some_and(|c| matches_import_path(m, c))
                })
                .cloned()
                .collect();
            if !imported_container.is_empty() {
                hits = imported_container;
            }
        }
        if hits.len() > 1 && !package_prefixes.is_empty() {
            let same_pkg: Vec<SymbolMatch> = hits
                .iter()
                .filter(|m| {
                    let norm_lower = crate::paths::normalize_comparable_path(Path::new(
                        m.path.as_os_str(),
                    ))
                    .to_ascii_lowercase();
                    package_prefixes
                        .iter()
                        .any(|pfx| norm_lower.contains(&pfx.to_ascii_lowercase()))
                })
                .cloned()
                .collect();
            if !same_pkg.is_empty() {
                hits = same_pkg;
            }
        }

        // Verify candidate hits against live disk text so externally modified files (e.g.
        // edited by an Agent or across WSL 9P) never surface stale/shifted line numbers.
        // Whenever a stale hit is detected, re-parse that file via tree-sitter `self.syntax.tags`
        // and queue `index.update(...)` so the index heals itself immediately.
        let (mut hits, file_texts) = self.verify_and_refresh_index_hits(
            index,
            &ident,
            &current_norm,
            line,
            col_utf16,
            hits,
        );
        if hits.is_empty() {
            return Vec::new();
        }

        // Narrow step 4: When overloaded methods exist (e.g. `pagePackages(id)` vs
        // `pagePackages(id, query)`), match the call-site argument count when unambiguous.
        if hits.len() > 1 {
            hits = narrow_hits_by_call_arity(text, line, word_range.end.col, hits, &file_texts);
        }

        hits.sort_by_key(|m| (!matches_same_file(m), !matches_subproject(m), m.range.start.line));
        hits.into_iter()
            .take(24)
            .map(|m| Location::file(m.path.into_path_buf(), m.range))
            .collect()
    }

    pub fn languages(&self) -> &Arc<LanguageRegistry> {
        &self.languages
    }

    pub fn syntax(&self) -> &Arc<Syntax> {
        &self.syntax
    }

    pub fn syntax_cache(&self) -> &Arc<SyntaxCache> {
        &self.syntax_cache
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn lsp_pool(&self) -> &LspPool {
        &self.lsp_pool
    }

    pub fn detect_language(&self, path: &Path, first_line: Option<&str>) -> LanguageId {
        self.languages.detect(path, first_line)
    }

    /// Opens a background `ProjectIndex` whose `redb` store lives inside `self.cache_dir`.
    pub fn open_index(&self, workspace_root: &Path) -> Result<Arc<ProjectIndex>> {
        let excludes: Vec<String> = DEFAULT_INDEX_EXCLUDES.iter().map(|s| (*s).to_owned()).collect();
        ProjectIndex::open(
            workspace_root,
            &self.cache_dir,
            IndexRoots {
                include_root: true,
                ..Default::default()
            },
            excludes,
            Arc::clone(&self.languages),
            Arc::clone(&self.syntax),
            Arc::clone(&self.sink),
        )
        .map_err(|e| anyhow::anyhow!("failed to open ProjectIndex: {e}"))
    }

    pub fn index_status(index: &ProjectIndex) -> IndexStatus {
        index.status()
    }

    pub fn find_files(index: &ProjectIndex, query: &str, limit: usize) -> Vec<FileMatch> {
        index.find_files(query, limit)
    }

    pub fn find_symbols(
        index: &ProjectIndex,
        query: &str,
        types_only: bool,
        limit: usize,
    ) -> Vec<SymbolMatch> {
        let filter = if types_only {
            SymbolFilter::Types
        } else {
            SymbolFilter::All
        };
        index.find_symbols(query, filter, limit)
    }

    /// Runs parallel ripgrep Find-in-Files across `workspace_root` with optional file masks.
    pub fn search_in_files(
        &self,
        workspace_root: &Path,
        pattern: &str,
        include_masks: Vec<String>,
        max_matches: u32,
    ) -> Result<(Vec<FileMatches>, SearchSummary)> {
        let query = SearchQuery {
            pattern: pattern.to_owned(),
            is_regex: false,
            case_sensitive: false,
            whole_word: false,
            include: include_masks,
            exclude: DEFAULT_INDEX_EXCLUDES.iter().map(|s| (*s).to_owned()).collect(),
            scope: SearchScope::Project,
            max_matches,
            context: SearchContext::Any,
            include_excluded: false,
            skip_large_files: true,
        };
        let cancel = CancellationToken::new();
        let results = std::sync::Mutex::new(Vec::new());
        let summary = ide_search::search(
            workspace_root,
            &query,
            &|_| None,
            &cancel,
            &|file_matches| {
                results.lock().expect("results lock").push(file_matches);
            },
        )
        .map_err(|e| anyhow::anyhow!("search_in_files failed: {e}"))?;
        Ok((results.into_inner().expect("results lock"), summary))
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
        let results = std::sync::Mutex::new(Vec::new());
        if ide_search::search(
            search_root,
            &query,
            &|_| None,
            &cancel,
            &|file_matches| {
                results.lock().expect("results lock").push(file_matches);
            },
        )
        .is_err()
        {
            return Vec::new();
        }

        let current_norm = crate::paths::normalize_comparable_path(current_file);
        let mut import_suffixes: Vec<String> = Vec::new();
        for raw in text.lines().take(200) {
            let trimmed = raw.trim();
            if let Some(rest) = trimmed.strip_prefix("import ") {
                let rest = rest.trim_end_matches(';').trim();
                let rest = rest.strip_prefix("static ").unwrap_or(rest).trim();
                if rest.ends_with(&format!(".{ident}")) {
                    import_suffixes.push(rest.replace('.', "/").to_ascii_lowercase());
                }
            }
        }

        let mut decls: Vec<(bool, Location)> = Vec::new();
        for fm in results.into_inner().expect("results lock") {
            let file_path = PathBuf::from(fm.path.as_os_str());
            let file_norm = crate::paths::normalize_comparable_path(&file_path);
            let file_norm_lower = file_norm.to_ascii_lowercase();
            let same_file = file_norm == current_norm;
            let matches_import = !import_suffixes.is_empty()
                && import_suffixes
                    .iter()
                    .any(|sfx| file_norm_lower.contains(sfx.as_str()));
            let uri = ide_lsp::path_to_uri_string(&file_path);

            for lm in fm.matches {
                if same_file && lm.line == line {
                    continue;
                }
                let trimmed = lm.text.trim();
                if trimmed.starts_with("//")
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with('*')
                    || trimmed.starts_with('#')
                {
                    continue;
                }
                if !line_declares_symbol(trimmed, &ident, language) {
                    continue;
                }
                let (start_col, end_col) = lm
                    .ranges
                    .iter()
                    .copied()
                    .find(|&(s, _)| !utf16_col_in_comment_or_string(&lm.text, s as usize))
                    .map(|(s, e)| (s + lm.text_offset, e + lm.text_offset))
                    .unwrap_or((0, ident.len() as u32));
                decls.push((
                    matches_import,
                    Location {
                        path: fm.path.clone(),
                        uri: Some(uri.clone()),
                        range: Range::new(Pos::new(lm.line, start_col), Pos::new(lm.line, end_col)),
                    },
                ));
            }
        }

        if decls.iter().any(|(imp, _)| *imp) {
            decls.retain(|(imp, _)| *imp);
        }
        decls.into_iter().take(24).map(|(_, loc)| loc).collect()
    }

    /// Parallel ripgrep-backed Find Usages / Callers fallback via OpenIDEA `ide-search`.
    /// Skips comments and string literals (`SearchContext::ExceptCommentsAndStringLiterals`),
    /// restricts to matching language files, excludes the declaration line itself, and ranks
    /// likely call sites (`name(`, `.name`, `::name`, `->name`) ahead of general references.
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
        let results = std::sync::Mutex::new(Vec::new());
        if ide_search::search(
            search_root,
            &query,
            &|_| None,
            &cancel,
            &|file_matches| {
                results.lock().expect("results lock").push(file_matches);
            },
        )
        .is_err()
        {
            return Vec::new();
        }

        let current_norm = crate::paths::normalize_comparable_path(current_file);
        let mut ranked: Vec<(u8, UsageMatch)> = Vec::new();
        let mut seen: std::collections::HashSet<(String, u32)> = std::collections::HashSet::new();

        // Scan the live in-memory buffer for `current_file` so unsaved callers (e.g. a newly
        // added `private` method call in the same file) are found with exact current line numbers.
        let current_uri = ide_lsp::path_to_uri_string(current_file);
        for (idx, raw_line) in text.split('\n').enumerate() {
            let ln = idx as u32;
            if ln == line {
                continue;
            }
            let trimmed = raw_line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("import ")
                || trimmed.starts_with("package ")
                || trimmed.starts_with("//")
                || trimmed.starts_with("/*")
                || trimmed.starts_with('*')
                || trimmed.starts_with('#')
            {
                continue;
            }
            if let Some(byte_pos) = find_whole_word(raw_line, &ident) {
                let start_col = raw_line[..byte_pos].encode_utf16().count() as u32;
                if utf16_col_in_comment_or_string(raw_line, start_col as usize) {
                    continue;
                }
                if !seen.insert((current_norm.clone(), ln)) {
                    continue;
                }
                let end_col = start_col + ident.encode_utf16().count() as u32;
                let rank = usage_line_rank(trimmed, &ident);
                let loc = Location {
                    path: ide_core::IpcPath::from(current_file.to_path_buf()),
                    uri: Some(current_uri.clone()),
                    range: Range::new(Pos::new(ln, start_col), Pos::new(ln, end_col)),
                };
                ranked.push((
                    rank,
                    UsageMatch {
                        location: loc,
                        preview: Some(trimmed.to_owned()),
                    },
                ));
            }
        }

        for fm in results.into_inner().expect("results lock") {
            let file_path = PathBuf::from(fm.path.as_os_str());
            let file_norm = crate::paths::normalize_comparable_path(&file_path);
            if file_norm == current_norm {
                // Already scanned from live in-memory `text` above.
                continue;
            }
            let uri = ide_lsp::path_to_uri_string(&file_path);
            for lm in fm.matches {
                if !seen.insert((file_norm.clone(), lm.line)) {
                    continue;
                }
                let trimmed = lm.text.trim();
                // Skip pure `import` / `package` statements and comment lines.
                if trimmed.starts_with("import ")
                    || trimmed.starts_with("package ")
                    || trimmed.starts_with("//")
                    || trimmed.starts_with("/*")
                    || trimmed.starts_with('*')
                    || trimmed.starts_with('#')
                {
                    continue;
                }
                let code_range = lm
                    .ranges
                    .iter()
                    .copied()
                    .find(|&(s, _)| !utf16_col_in_comment_or_string(&lm.text, s as usize));
                let Some((rel_start, rel_end)) = code_range else {
                    continue;
                };
                let (start_col, end_col) = (rel_start + lm.text_offset, rel_end + lm.text_offset);
                let rank = usage_line_rank(trimmed, &ident);
                let loc = Location {
                    path: fm.path.clone(),
                    uri: Some(uri.clone()),
                    range: Range::new(Pos::new(lm.line, start_col), Pos::new(lm.line, end_col)),
                };
                ranked.push((
                    rank,
                    UsageMatch {
                        location: loc,
                        preview: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                    },
                ));
            }
        }

        ranked.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.location.path.as_os_str().cmp(b.1.location.path.as_os_str()))
                .then_with(|| a.1.location.range.start.line.cmp(&b.1.location.range.start.line))
        });
        ranked.into_iter().take(limit).map(|(_, u)| u).collect()
    }

    pub fn highlighter(&self) -> &Arc<HighlightEngine> {
        &self.highlighter
    }

    pub fn highlight_document(&self, language: &LanguageId, text: &str) -> Vec<HighlightSpan> {
        self.highlighter.highlight(language, text)
    }

    pub fn folding_ranges(&self, language: &LanguageId, text: &str) -> Vec<FoldRange> {
        self.syntax.folding(language, text)
    }

    pub fn outline(&self, language: &LanguageId, text: &str) -> Vec<OutlineItem> {
        self.syntax.outline(language, text)
    }

    pub fn selection_ranges(&self, language: &LanguageId, text: &str, byte_offset: usize) -> Vec<Range> {
        let clamped = text.floor_char_boundary(byte_offset.min(text.len()));
        let utf16_offset: u32 = text[..clamped].encode_utf16().count() as u32;
        self.syntax.selection_ranges(language, text, utf16_offset)
    }
}

/// Extracts the `(start_char_col, end_char_col)` span (0-based Unicode scalar indices,
/// matching `gpui-base` `RopeExt`) of a navigable identifier at `char_col` on a single source
/// line, returning `None` for comments, string literals, numeric literals, or language keywords.
/// Used for instant `0ms` `Ctrl+Hover` underline highlighting without blocking on LSP.
pub fn navigable_identifier_on_line(
    line_text: &str,
    char_col: u32,
    language: &LanguageId,
) -> Option<(u32, u32)> {
    let trimmed = line_text.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with('#')
    {
        return None;
    }

    let chars: Vec<(usize, char)> = line_text.char_indices().collect();
    if chars.is_empty() {
        return None;
    }
    let idx = (char_col as usize).min(chars.len().saturating_sub(1));
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';

    let probe = if is_ident(chars[idx].1) {
        idx
    } else if idx > 0 && is_ident(chars[idx - 1].1) {
        idx - 1
    } else {
        return None;
    };

    let mut start = probe;
    while start > 0 && is_ident(chars[start - 1].1) {
        start -= 1;
    }
    let mut end = probe + 1;
    while end < chars.len() && is_ident(chars[end].1) {
        end += 1;
    }

    let start_byte = chars[start].0;
    let end_byte = if end < chars.len() {
        chars[end].0
    } else {
        line_text.len()
    };
    let ident = &line_text[start_byte..end_byte];
    if ident.is_empty() || ident.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }

    let start_utf16 = line_text[..start_byte].encode_utf16().count();
    if utf16_col_in_comment_or_string(line_text, start_utf16) {
        return None;
    }

    if is_language_keyword(language, ident) {
        return None;
    }

    Some((start as u32, end as u32))
}

fn is_language_keyword(language: &LanguageId, ident: &str) -> bool {
    let common = matches!(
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
    if common {
        return true;
    }
    match language.as_str() {
        "java" | "kotlin" => matches!(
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

/// Returns true when the identifier under `(line, col_utf16)` is itself on a type/method/function
/// declaration line (e.g. `public class Foo`, `public void bar(`, `fn bar(`, `def bar(`), so
/// `Ctrl+Click` / `Ctrl+B` knows whether to pivot to Find Usages like JetBrains IDEA.
pub fn is_declaration_at_pos(
    text: &str,
    line: u32,
    col_utf16: u32,
    language: &LanguageId,
) -> bool {
    let Some((ident, _)) = identifier_at_pos(text, line, col_utf16) else {
        return false;
    };
    let Some(line_str) = text.split('\n').nth(line as usize) else {
        return false;
    };
    line_declares_symbol(line_str.trim(), &ident, language)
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
    let type_keywords: &[&str] = &[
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
    for kw in type_keywords {
        if let Some(idx) = trimmed.find(kw) {
            let boundary_ok = idx == 0
                || !trimmed[..idx]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
            if !boundary_ok {
                continue;
            }
            let after = trimmed[idx + kw.len()..].trim_start();
            let name_end = after
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(after.len());
            if &after[..name_end] == ident {
                return true;
            }
        }
    }

    // Explicit function keywords (Rust/Go/TS/JS/Python/Kotlin)
    let fn_keywords: &[&str] = &["fn ", "func ", "function ", "def ", "fun "];
    for kw in fn_keywords {
        if let Some(idx) = trimmed.find(kw) {
            let after = trimmed[idx + kw.len()..].trim_start();
            // Handle Go receiver `func (s *Svc) MethodName(`
            let after_recv = if kw == &"func " && after.starts_with('(') {
                after
                    .find(')')
                    .map(|p| after[p + 1..].trim_start())
                    .unwrap_or(after)
            } else {
                after
            };
            let name_end = after_recv
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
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
                && !before.ends_with(['.', ':', '=', '(', ',', '?', '!', '+', '-', '*', '/', '&', '|'])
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

impl CodeKernel {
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
        let mut group_idx: HashMap<String, usize> = HashMap::new();
        for hit in hits {
            let path = PathBuf::from(hit.path.as_os_str());
            let norm = crate::paths::normalize_comparable_path(&path);
            if let Some(&idx) = group_idx.get(&norm) {
                grouped[idx].2.push(hit);
            } else if grouped.len() < 16 {
                group_idx.insert(norm.clone(), grouped.len());
                grouped.push((norm, path, vec![hit]));
            }
        }

        let mut verified: Vec<SymbolMatch> = Vec::new();
        let mut file_texts: HashMap<String, String> = HashMap::new();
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
                    let any_stale = file_hits.iter().any(|h| {
                        disk_text
                            .split('\n')
                            .nth(h.range.start.line as usize)
                            .is_none_or(|line_str| find_whole_word(line_str, ident).is_none())
                    });

                    let mut resolved_hits = if any_stale || file_hits.len() > 1 {
                        let lang = self.detect_language(&path, disk_text.lines().next());
                        if self.syntax.has_symbols(&lang) {
                            let live_tags = self.syntax.tags(&lang, &disk_text);
                            let mut matching: Vec<_> = live_tags
                                .into_iter()
                                .filter(|t| t.name == ident)
                                .filter(|t| {
                                    !(norm == current_norm
                                        && t.range.start.line == cursor_line
                                        && cursor_col_utf16 >= t.range.start.col
                                        && cursor_col_utf16 <= t.range.end.col)
                                })
                                .collect();
                            if matching.iter().any(|t| t.definition) {
                                matching.retain(|t| t.definition);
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
                                    .filter(|t| {
                                        t.container.as_deref() == Some(wanted_container.as_str())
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
                                .map(|t| SymbolMatch {
                                    name: t.name,
                                    kind: t.kind,
                                    container: t.container,
                                    path: template.path.clone(),
                                    rel_path: template.rel_path.clone(),
                                    range: t.range,
                                    definition: t.definition,
                                    flavor: t.flavor,
                                    score: template.score,
                                    indices: template.indices.clone(),
                                })
                                .collect();

                            let ranges_differ = any_stale
                                || live_matches.len() != file_hits.len()
                                || live_matches
                                    .iter()
                                    .zip(file_hits.iter())
                                    .any(|(a, b)| a.range.start.line != b.range.start.line);
                            if ranges_differ {
                                stale_changed.push(path.clone());
                            }
                            live_matches
                        } else if any_stale {
                            // Parser unavailable and cached lines no longer contain the symbol.
                            stale_changed.push(path.clone());
                            Vec::new()
                        } else {
                            file_hits
                        }
                    } else {
                        file_hits
                    };

                    // Deduplicate identical `(file, line)` entries.
                    let mut seen_lines: HashSet<u32> = HashSet::new();
                    resolved_hits.retain(|h| seen_lines.insert(h.range.start.line));

                    if !resolved_hits.is_empty() {
                        file_texts.insert(norm, disk_text);
                        verified.extend(resolved_hits);
                    }
                }
            }
        }

        if !stale_changed.is_empty() || !stale_removed.is_empty() {
            index.update(&stale_changed, &stale_removed);
        }

        (verified, file_texts)
    }
}

/// Narrows overloaded method/function candidates by matching call-site argument count against each
/// declaration's formal parameter count. Conservative: returns `hits` unchanged if the call site
/// or any candidate has varargs (`...`), complex generic tokens in arguments, or unparseable syntax.
fn narrow_hits_by_call_arity(
    caller_text: &str,
    caller_line: u32,
    caller_word_end_col_utf16: u32,
    hits: Vec<SymbolMatch>,
    file_texts: &HashMap<String, String>,
) -> Vec<SymbolMatch> {
    let Some(call_arity) =
        extract_paren_arity(caller_text, caller_line, caller_word_end_col_utf16, false)
    else {
        return hits;
    };

    let mut matched = Vec::new();
    for hit in &hits {
        let norm = crate::paths::normalize_comparable_path(Path::new(hit.path.as_os_str()));
        let Some(disk_text) = file_texts.get(&norm) else {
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
/// `(line, col_utf16)` in `text`.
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
    let tail = text.get(byte_offset..)?;
    let trimmed = tail.trim_start();
    let after_open = trimmed.strip_prefix('(')?;

    let mut depth_paren = 1usize;
    let mut depth_bracket = 0usize;
    let mut depth_brace = 0usize;
    let mut depth_angle = 0usize;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    let mut has_non_ws = false;
    let mut commas = 0usize;
    let mut saw_angle_in_call = false;

    let chars: Vec<char> = after_open.chars().take(1024).collect();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_string = None;
            }
            i += 1;
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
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
                && depth_angle == 0
                && chars.get(i + 1) == Some(&'.')
                && chars.get(i + 2) == Some(&'.') =>
            {
                // Varargs parameter (`String... args`): skip arity narrowing.
                return None;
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
        i += 1;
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
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .map_or(0, |i| i + 1);
    let recv = &before_op[start..];
    if recv.is_empty() || recv.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(recv.to_owned())
}

/// Resolves the declared type name of `receiver` inside `text` (supporting Java/Kotlin/Go/TS/Rust
/// field, parameter, and local variable declarations, plus UpperCamelCase static receivers).
fn resolve_receiver_type_in_file(text: &str, receiver: &str) -> Option<String> {
    if receiver.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        return Some(receiver.to_owned());
    }

    for raw in text.lines() {
        let line = raw.trim();
        if !line.contains(receiver) || line.starts_with("//") || line.starts_with('*') {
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
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        let after_ok = haystack[end..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '$'));
        if before_ok && after_ok {
            return Some(start);
        }
        offset = start + 1;
    }
    None
}

fn take_leading_type_ident(s: &str) -> Option<String> {
    let end = s
        .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(s.len());
    let cand = &s[..end];
    if is_plausible_type_name(cand) {
        Some(cand.to_owned())
    } else {
        None
    }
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
    let start = s
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .map_or(0, |i| i + 1);
    let cand = &s[start..];
    if is_plausible_type_name(cand) {
        Some(cand.to_owned())
    } else {
        None
    }
}

fn is_plausible_type_name(cand: &str) -> bool {
    let Some(first) = cand.chars().next() else {
        return false;
    };
    if !first.is_ascii_uppercase() {
        return false;
    }
    !matches!(
        cand,
        "Override" | "Autowired" | "Resource" | "Nullable" | "NonNull" | "NotNull" | "SuppressWarnings"
    )
}

/// Extracts the identifier token around 0-based `(line, col_utf16)` along with its UTF-16 range.
pub fn identifier_at_pos(text: &str, line: u32, col_utf16: u32) -> Option<(String, Range)> {
    let line_str = text.split('\n').nth(line as usize)?;
    let mut byte_at_col = line_str.len();
    let mut acc_u16 = 0u32;
    for (b, ch) in line_str.char_indices() {
        if acc_u16 >= col_utf16 {
            byte_at_col = b;
            break;
        }
        acc_u16 += ch.len_utf16() as u32;
    }

    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let bytes = line_str.as_bytes();
    let probe = if byte_at_col < bytes.len()
        && line_str[byte_at_col..].chars().next().is_some_and(is_ident)
    {
        byte_at_col
    } else if byte_at_col > 0 {
        let prev = line_str[..byte_at_col]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)?;
        if line_str[prev..].chars().next().is_some_and(is_ident) {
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
        .take_while(|&(_, c)| is_ident(c))
        .last()
        .map(|(i, _)| i)
        .unwrap_or(probe);
    let end_b = line_str[probe..]
        .char_indices()
        .take_while(|&(_, c)| is_ident(c))
        .last()
        .map(|(i, c)| probe + i + c.len_utf8())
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

/// A symbol usage / caller location paired with an optional trimmed single-line code preview.
#[derive(Debug, Clone)]
pub struct UsageMatch {
    pub location: Location,
    pub preview: Option<String>,
}

/// Reads a single 0-based line from a local file for display in the Usages/Locations picker.
pub fn read_location_line_preview(path: &Path, line: u32) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 2 * 1024 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let trimmed = text.lines().nth(line as usize)?.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(140).collect())
    }
}

fn language_usage_file_masks(language: &LanguageId) -> Vec<String> {
    let masks: &[&str] = match language.as_str() {
        "java" | "kotlin" => &["*.java", "*.kt"],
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
/// falls inside a double/single-quoted string literal or trailing line comment (`//`).
fn utf16_col_in_comment_or_string(line: &str, target_col: usize) -> bool {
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
                '\'' => in_single = true,
                '/' if matches!(chars.peek(), Some('/' | '*')) => return true,
                _ => {}
            }
        }
        col += ch.len_utf16();
    }
    false
}

/// Ranks usage lines so direct call sites (`obj.foo(`, `foo(`, `Type::foo`) surface first.
fn usage_line_rank(trimmed_line: &str, ident: &str) -> u8 {
    let call_dot = format!(".{ident}(");
    let call_scope = format!("::{ident}(");
    let call_arrow = format!("->{ident}(");
    let call_bare = format!("{ident}(");
    let method_ref = format!("::{ident}");
    if trimmed_line.contains(&call_dot)
        || trimmed_line.contains(&call_scope)
        || trimmed_line.contains(&call_arrow)
        || trimmed_line.contains(&method_ref)
    {
        0
    } else if trimmed_line.contains(&call_bare) {
        1
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn lsp_pool_enforces_lru_limit_and_idle_eviction() {
        let cache = tempdir().unwrap();
        let kernel = CodeKernel::new(
            cache.path().to_path_buf(),
            LspPoolConfig {
                max_active: 2,
                idle_timeout: Duration::from_millis(20),
            },
        )
        .unwrap();

        let k1 = SubprojectKey {
            root: cache.path().join("svc-a"),
            language: CodeLanguage::Java,
        };
        let k2 = SubprojectKey {
            root: cache.path().join("svc-b"),
            language: CodeLanguage::Go,
        };
        let k3 = SubprojectKey {
            root: cache.path().join("svc-c"),
            language: CodeLanguage::TypeScript,
        };

        let _ = kernel.lsp_pool().get_or_create(&k1).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        let _ = kernel.lsp_pool().get_or_create(&k2).await;
        tokio::time::sleep(Duration::from_millis(5)).await;
        // Touch k1 so k2 becomes the least-recently-used entry.
        let _ = kernel.lsp_pool().get_or_create(&k1).await;
        let _ = kernel.lsp_pool().get_or_create(&k3).await;

        let active = kernel.lsp_pool().active_entries().await;
        assert_eq!(active.len(), 2);
        assert!(active.iter().any(|e| e.subproject == k1));
        assert!(active.iter().any(|e| e.subproject == k3));
        assert!(!active.iter().any(|e| e.subproject == k2));

        tokio::time::sleep(Duration::from_millis(30)).await;
        let evicted = kernel.lsp_pool().evict_idle().await;
        assert_eq!(evicted, 2);
        assert!(kernel.lsp_pool().active_entries().await.is_empty());
    }

    #[test]
    fn extracts_identifier_and_lists_installable_java_servers() {
        let src = "package com.workhub;\nSpringApplication.run(WorkhubApplication.class);\n";
        let (ident, range) = identifier_at_pos(src, 1, 5).expect("ident");
        assert_eq!(ident, "SpringApplication");
        assert_eq!(range.start, Pos::new(1, 0));
        assert_eq!(range.end, Pos::new(1, 17));

        let cache = tempdir().unwrap();
        let kernel = CodeKernel::new(cache.path().to_path_buf(), LspPoolConfig::default()).unwrap();
        let java_tools = kernel.language_server_tools(&LanguageId::new("java"));
        assert!(!java_tools.is_empty(), "expected Java language server entries");
        assert!(
            java_tools.iter().any(|t| t.can_install),
            "expected at least one auto-installable Java server, got: {java_tools:?}"
        );
    }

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
        // Parameter type reference `AppPackageQueryDTO` on an interface method line is NOT a declaration.
        assert!(!is_declaration_at_pos(svc_src, 3, 58, &java));
        // Generic return type `AppPackageVO` is NOT a declaration.
        assert!(!is_declaration_at_pos(svc_src, 3, 18, &java));
        // Interface method name `pagePackages` after generic return type IS a declaration.
        assert!(is_declaration_at_pos(svc_src, 3, 32, &java));
        // Class name `AppPackageQueryDTO` in `public class AppPackageQueryDTO` IS a declaration.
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
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while index.symbols_named("pagePackages", None, 16).len() < 2
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(25));
        }

        // Modify `AppPackageService.java` on disk WITHOUT calling `index.update(...)` so the
        // cached line numbers (lines 2 & 5) become stale (shifting onto a blank line and `.eq(...)`).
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

        // Ctrl+Click `pagePackages` on `return appPackageService.pagePackages(id, query);`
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
        // `private` keyword -> not navigable
        assert_eq!(navigable_identifier_on_line(line, 6, &java), None);
        // `String` return type -> navigable
        assert_eq!(navigable_identifier_on_line(line, 14, &java), Some((12, 18)));
        // `buildDefaultInstallSnippet` private method -> navigable
        assert_eq!(navigable_identifier_on_line(line, 25, &java), Some((19, 45)));
        // `DevopsAppPackageVersion` parameter type -> navigable
        assert_eq!(navigable_identifier_on_line(line, 52, &java), Some((46, 69)));
        // `entity` parameter -> navigable
        assert_eq!(navigable_identifier_on_line(line, 72, &java), Some((70, 76)));
        // Comment & string literal -> not navigable
        assert_eq!(
            navigable_identifier_on_line("    // buildDefaultInstallSnippet", 10, &java),
            None
        );
        assert_eq!(
            navigable_identifier_on_line("    String s = \"buildDefaultInstallSnippet\";", 20, &java),
            None
        );
    }
}
