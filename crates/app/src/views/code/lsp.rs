//! Bridges `aio-code` (`ide-lsp`, `ide-index`, `ide-tools`) into `gpui-component::input::Editor`
//! for `Ctrl+Click` / `Ctrl+B` Go to Definition, `Ctrl+Alt+B` Go to Implementation,
//! Hover popovers, virtual library documents (`jdt://` / `jar:`), and managed LSP auto-install.

use std::ops::Range as StdRange;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use aio_code::ide_core::{CancellationToken, LanguageId, Location, Pos, is_virtual_uri};
use aio_code::ide_index::ProjectIndex;
use aio_code::ide_lsp::{path_to_uri_string, uri_to_path};
use aio_code::ide_tools::InstallEvent;
use aio_code::{
    CodeKernel, GutterNavDirection, GutterNavMarker, OpenedDoc, SubprojectKey, UsageMatch,
    find_implementations_indexed, find_in_file_value_declaration, find_super_declarations_indexed,
    identifier_at_pos, is_declaration_at_pos, navigable_identifier_on_line,
    read_location_line_preview_cached, scan_gutter_nav_markers,
};
use anyhow::Result;
use gpui::{App, Context, Task, Window};
use gpui_base::input::{
    DefinitionProvider, HoverProvider, LineDecoration, LineDecorationProvider, RopeExt as _,
    ShowDocumentHandler,
};
use ropey::Rope;

use super::{CodeOverlay, CodeWorkbenchView, NavCandidate};
use crate::theme::c;

const IDEA_GUTTER_IMPL_GREEN: u32 = 0x57965C;

/// Navigation mode for `CodeWorkbenchView::trigger_code_navigation_at`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CodeNavMode {
    /// IDEA `Ctrl+B` / `Ctrl+Click`: Go to Declaration, or pivot to Implementations / Usages
    /// when invoked directly on a declaration.
    DeclarationOrUsages,
    /// IDEA `Ctrl+Alt+B` / `I↓` gutter icon: Go to concrete Implementation(s).
    Implementations,
    /// IDEA `Ctrl+U` / `I↑` gutter icon: Go to Super-Method / Interface declaration.
    Super,
    /// IDEA `Alt+F7` / Context Menu: Find all callers & usages across the workspace.
    Usages,
}

/// Per-buffer shared handle populated once the async `LspPool::open_file` completes.
pub(super) type SharedOpenedDoc = Arc<Mutex<Option<OpenedDoc>>>;
/// Workspace-scoped shared `ProjectIndex` handle for instant in-workspace symbol fallback.
pub(super) type SharedProjectIndex = Arc<RwLock<Option<Arc<ProjectIndex>>>>;
/// Per-buffer shared gutter navigation markers (`I↓` / `I↑`).
pub(super) type SharedGutterNavMarkers = Arc<RwLock<Vec<GutterNavMarker>>>;

/// Paints IDEA-style green downward/upward implementation icons in the editor gutter.
pub(super) struct GutterNavDecorationProvider {
    pub markers: SharedGutterNavMarkers,
}

impl LineDecorationProvider for GutterNavDecorationProvider {
    fn has_gutter_icons(&self) -> bool {
        self.markers
            .read()
            .map(|m| !m.is_empty())
            .unwrap_or(false)
    }

    fn line_decorations(&self, rows: StdRange<usize>, _cx: &App) -> Vec<LineDecoration> {
        let Ok(guard) = self.markers.read() else {
            return Vec::new();
        };
        guard
            .iter()
            .filter(|m| rows.contains(&(m.line as usize)))
            .map(|m| {
                let icon_path = match m.direction {
                    GutterNavDirection::ToImplementations => "icons/circle-arrow-down.svg",
                    GutterNavDirection::ToSuper => "icons/circle-arrow-up.svg",
                };
                LineDecoration::new(m.line as usize)
                    .with_gutter_icon(icon_path, c(IDEA_GUTTER_IMPL_GREEN))
            })
            .collect()
    }
}

/// `gpui-base` `DefinitionProvider` powering instant `0ms` `Ctrl+Hover` blue underline and
/// pointer cursor. Actual `Ctrl+Click` navigation is intercepted in capture phase by
/// `CodeWorkbenchView::trigger_code_navigation_at`, so hover never blocks on LSP timeouts or gets
/// cancelled by mouse movement jitter.
pub(super) struct CodeDefinitionProvider {
    pub file_path: PathBuf,
    pub language: LanguageId,
}

impl DefinitionProvider for CodeDefinitionProvider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<Vec<lsp_types::LocationLink>>> {
        let pos = text.offset_to_position(offset);
        let line_text = text.slice_line(pos.line as usize).to_string();
        let Some((start_col, end_col)) =
            navigable_identifier_on_line(&line_text, pos.character, &self.language)
        else {
            return Task::ready(Ok(Vec::new()));
        };

        let origin_range = lsp_types::Range {
            start: lsp_types::Position {
                line: pos.line,
                character: start_col,
            },
            end: lsp_types::Position {
                line: pos.line,
                character: end_col,
            },
        };
        let uri_str = path_to_uri_string(&self.file_path);
        let Ok(target_uri) = uri_str
            .parse::<lsp_types::Uri>()
            .or_else(|_| "file:///hover".parse::<lsp_types::Uri>())
        else {
            return Task::ready(Ok(Vec::new()));
        };

        Task::ready(Ok(vec![lsp_types::LocationLink {
            origin_selection_range: Some(origin_range),
            target_uri,
            target_range: origin_range,
            target_selection_range: origin_range,
        }]))
    }
}

/// `gpui-base` `HoverProvider` powering mouse-hover signature & documentation popovers.
pub(super) struct CodeHoverProvider {
    pub kernel: Arc<CodeKernel>,
    pub runtime: tokio::runtime::Handle,
    pub doc: SharedOpenedDoc,
}

impl HoverProvider for CodeHoverProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<lsp_types::Hover>>> {
        let pos = text.offset_to_position(offset);
        let Some(doc) = self.doc.lock().expect("doc lock").clone() else {
            return Task::ready(Ok(None));
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.background_executor().spawn(async move {
            let res = runtime
                .spawn(async move {
                    kernel
                        .lsp_pool()
                        .hover(&doc, Pos::new(pos.line, pos.character))
                        .await
                })
                .await
                .ok()
                .and_then(|r| r.ok())
                .flatten();

            Ok(res.map(|h| {
                let kind = if h.contents.kind == "plaintext" {
                    lsp_types::MarkupKind::PlainText
                } else {
                    lsp_types::MarkupKind::Markdown
                };
                lsp_types::Hover {
                    contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                        kind,
                        value: h.contents.value,
                    }),
                    range: h.range.map(to_lsp_range),
                }
            }))
        })
    }
}

/// Builds a `ShowDocumentHandler` so `Ctrl+Click` cross-file and virtual (`jdt://` / `jar:`)
/// jumps open inside `CodeWorkbenchView` and record navigation history.
pub(super) fn build_show_document_handler(
    weak_view: gpui::WeakEntity<CodeWorkbenchView>,
    doc: SharedOpenedDoc,
) -> ShowDocumentHandler {
    std::rc::Rc::new(move |params: &lsp_types::ShowDocumentParams, window, cx| {
        if params.external == Some(true) {
            return false;
        }
        let Some(view) = weak_view.upgrade() else {
            return false;
        };
        let uri_str = params.uri.to_string();
        let target_pos = params
            .selection
            .map(|sel| (sel.start.line, sel.start.character));
        let subproject = doc
            .lock()
            .expect("doc lock")
            .as_ref()
            .map(|d| d.subproject.clone());

        // Defer view updates until after `EditorState::go_to_definition` finishes releasing
        // its mutable borrow, avoiding GPUI re-entrant entity read/update panics.
        window.defer(cx, move |window, cx| {
            view.update(cx, |this, cx| {
                this.open_uri_target(uri_str, target_pos, subproject, window, cx);
            });
        });
        true
    })
}

fn is_impl_declaration_at_pos(
    language: &aio_code::ide_core::LanguageId,
    text: &str,
    line: u32,
    character: u32,
) -> bool {
    identifier_at_pos(text, line, character).is_some_and(|(ident, _)| {
        scan_gutter_nav_markers(language, text).iter().any(|m| {
            m.line == line
                && m.direction == GutterNavDirection::ToImplementations
                && m.symbol_name == ident
                && character >= m.col
                && character
                    <= m.col
                        .saturating_add(m.symbol_name.encode_utf16().count() as u32)
        })
    })
}

fn is_same_location_line(loc: &Location, file_path: &std::path::Path, line: u32) -> bool {
    if loc.range.start.line != line {
        return false;
    }
    let loc_path = std::path::Path::new(loc.path.as_os_str());
    loc_path == file_path
        || aio_code::normalize_comparable_path(loc_path)
            == aio_code::normalize_comparable_path(file_path)
}

/// Shared immutable context for a single asynchronous code navigation lookup.
struct NavQueryContext {
    kernel: Arc<CodeKernel>,
    runtime: tokio::runtime::Handle,
    opened: Option<OpenedDoc>,
    index: Option<Arc<ProjectIndex>>,
    scope_root: PathBuf,
    active_path: PathBuf,
    language: LanguageId,
    text: String,
    line: u32,
    character: u32,
}

impl NavQueryContext {
    fn lsp_pos(&self) -> Pos {
        Pos::new(self.line, self.character)
    }
}

async fn resolve_usages(ctx: &NavQueryContext) -> Vec<UsageMatch> {
    let mut lsp_refs = Vec::new();
    if let Some(opened_doc) = ctx.opened.clone() {
        let kernel = Arc::clone(&ctx.kernel);
        let lsp_pos = ctx.lsp_pos();
        if let Ok(locs) = ctx
            .runtime
            .spawn(async move {
                kernel
                    .lsp_pool()
                    .find_references_fast(&opened_doc, lsp_pos, Duration::from_millis(1800))
                    .await
            })
            .await
        {
            lsp_refs = locs
                .into_iter()
                .filter(|loc| !is_same_location_line(loc, &ctx.active_path, ctx.line))
                .collect();
        }
    }
    if !lsp_refs.is_empty() {
        return enrich_locations_with_previews(lsp_refs, &ctx.runtime).await;
    }

    // Parallel ripgrep fallback via OpenIDEA `ide-search`
    // (`ExceptCommentsAndStringLiterals`, language masks, call sites ranked first).
    let kernel = Arc::clone(&ctx.kernel);
    let scope_root = ctx.scope_root.clone();
    let active_path = ctx.active_path.clone();
    let language = ctx.language.clone();
    let text = ctx.text.clone();
    let line = ctx.line;
    let character = ctx.character;
    ctx.runtime
        .spawn_blocking(move || {
            kernel.find_usages_fallback(
                &scope_root,
                &active_path,
                &language,
                &text,
                line,
                character,
                120,
            )
        })
        .await
        .unwrap_or_default()
}

async fn resolve_implementations(ctx: &NavQueryContext) -> Vec<Location> {
    let mut impl_locs = Vec::new();
    if let Some(opened_doc) = ctx.opened.clone() {
        let kernel = Arc::clone(&ctx.kernel);
        let lsp_pos = ctx.lsp_pos();
        if let Ok(locs) = ctx
            .runtime
            .spawn(async move {
                kernel
                    .lsp_pool()
                    .goto_implementation_fast(&opened_doc, lsp_pos, Duration::from_millis(1500))
                    .await
            })
            .await
        {
            impl_locs = locs;
        }
    }
    if impl_locs.is_empty() {
        let scope_root = ctx.scope_root.clone();
        let active_path = ctx.active_path.clone();
        let language = ctx.language.clone();
        let text = ctx.text.clone();
        let project_index = ctx.index.clone();
        let line = ctx.line;
        let character = ctx.character;
        if let Ok(found) = ctx
            .runtime
            .spawn_blocking(move || {
                find_implementations_indexed(
                    project_index.as_deref(),
                    &scope_root,
                    &active_path,
                    &language,
                    &text,
                    line,
                    character,
                )
            })
            .await
        {
            impl_locs = found;
        }
    }
    impl_locs
}

async fn enrich_locations_with_previews(
    locations: Vec<Location>,
    runtime: &tokio::runtime::Handle,
) -> Vec<UsageMatch> {
    if locations.len() <= 1 {
        return locations
            .into_iter()
            .map(|location| UsageMatch {
                location,
                preview: None,
            })
            .collect();
    }
    runtime
        .spawn_blocking(move || {
            let mut file_text_cache = std::collections::HashMap::new();
            locations
                .into_iter()
                .take(120)
                .map(|location| {
                    let preview = if location.uri.as_deref().is_some_and(is_virtual_uri) {
                        None
                    } else {
                        read_location_line_preview_cached(
                            std::path::Path::new(location.path.as_os_str()),
                            location.range.start.line,
                            &mut file_text_cache,
                        )
                    };
                    UsageMatch { location, preview }
                })
                .collect()
        })
        .await
        .unwrap_or_default()
}

fn to_lsp_range(r: aio_code::ide_core::Range) -> lsp_types::Range {
    lsp_types::Range {
        start: lsp_types::Position {
            line: r.start.line,
            character: r.start.col,
        },
        end: lsp_types::Position {
            line: r.end.line,
            character: r.end.col,
        },
    }
}

impl CodeWorkbenchView {
    /// Opens a target URI returned by LSP (`file://...`, `jdt://...`, `jar:...`, etc.).
    pub fn open_uri_target(
        &mut self,
        uri: String,
        target_pos: Option<(u32, u32)>,
        subproject: Option<SubprojectKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_virtual_uri(&uri) {
            let Some(subproject) = subproject.or_else(|| self.active_subproject_key()) else {
                self.set_notice("无法解析外部依赖文档归属的子项目", true);
                cx.notify();
                return;
            };
            self.open_virtual_document_async(subproject, uri, target_pos, window, cx);
            return;
        }

        if let Some(path) = uri_to_path(&uri) {
            self.open_file(path, self.active_pane, target_pos, true, window, cx);
        } else {
            let p = PathBuf::from(&uri);
            if p.is_file() {
                self.open_file(p, self.active_pane, target_pos, true, window, cx);
            } else {
                self.set_notice(format!("无法打开目标路径: {uri}"), true);
                cx.notify();
            }
        }
    }

    pub fn open_location(
        &mut self,
        loc: &Location,
        subproject: Option<SubprojectKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = Some((loc.range.start.line, loc.range.start.col));
        if let Some(uri) = &loc.uri {
            self.open_uri_target(uri.clone(), pos, subproject, window, cx);
        } else {
            let path = PathBuf::from(loc.path.as_os_str());
            self.open_file(path, self.active_pane, pos, true, window, cx);
        }
    }

    fn open_virtual_document_async(
        &mut self,
        subproject: SubprojectKey,
        uri: String,
        target_pos: Option<(u32, u32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let virtual_key = PathBuf::from(&uri);
        if self.buffers.contains_key(&virtual_key) {
            self.open_file(virtual_key, self.active_pane, target_pos, true, window, cx);
            return;
        }

        self.set_notice("正在加载依赖源码...", false);
        cx.notify();

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            let sub = subproject.clone();
            let u = uri.clone();
            let res = runtime
                .spawn(async move { kernel.lsp_pool().virtual_document(&sub, &u).await })
                .await;

            let _ = this.update_in(cx, |view, window, cx| match res {
                Ok(Ok(vdoc)) => {
                    view.clear_notice();
                    view.open_loaded_virtual_buffer(
                        subproject,
                        vdoc,
                        target_pos,
                        window,
                        cx,
                    );
                }
                Ok(Err(err)) => {
                    view.set_notice(format!("读取依赖源码失败: {err}"), true);
                    cx.notify();
                }
                Err(err) => {
                    view.set_notice(format!("读取依赖源码异常: {err}"), true);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Triggers Go to Definition / Usages (`Ctrl+B` / `Ctrl+Click`) or Go to Implementation (`Ctrl+Alt+B`).
    pub fn trigger_code_navigation(
        &mut self,
        implementations: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(active_path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get(&active_path) else {
            return;
        };
        let pos = buf.editor.read(cx).cursor_position();
        self.trigger_code_navigation_at(
            active_path,
            pos.line,
            pos.character,
            if implementations {
                CodeNavMode::Implementations
            } else {
                CodeNavMode::DeclarationOrUsages
            },
            window,
            cx,
        );
    }

    /// Triggers Find Usages / Callers (`Alt+F7` or Context Menu).
    pub fn trigger_find_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get(&active_path) else {
            return;
        };
        let pos = buf.editor.read(cx).cursor_position();
        self.trigger_code_navigation_at(
            active_path,
            pos.line,
            pos.character,
            CodeNavMode::Usages,
            window,
            cx,
        );
    }

    /// Triggers navigation from an IDEA-style gutter icon (`I↓` or `I↑`) or `Ctrl+U` (Go to Super).
    pub fn trigger_gutter_navigation(
        &mut self,
        path: PathBuf,
        marker: GutterNavMarker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = match marker.direction {
            GutterNavDirection::ToImplementations => CodeNavMode::Implementations,
            GutterNavDirection::ToSuper => CodeNavMode::Super,
        };
        self.trigger_code_navigation_at(path, marker.line, marker.col, mode, window, cx);
    }

    /// Triggers Go to Super-Method / Interface declaration (`Ctrl+U`).
    pub fn trigger_goto_super(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(active_path) = self.active_file().cloned() else {
            return;
        };
        let Some(buf) = self.buffers.get(&active_path) else {
            return;
        };
        let pos = buf.editor.read(cx).cursor_position();
        self.trigger_code_navigation_at(
            active_path,
            pos.line,
            pos.character,
            CodeNavMode::Super,
            window,
            cx,
        );
    }

    pub(super) fn trigger_code_navigation_from_diff(
        &mut self,
        target: super::git::diff_interact::DiffNavTarget,
        mode: CodeNavMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active_path = self.normalize_workspace_file_path(target.host_path);
        let (opened, allow_transient_lsp_open) = if target.matches_working_tree {
            if let Some(buf) = self.buffers.get(&active_path) {
                let doc = if !buf.dirty {
                    buf.lsp_doc.lock().expect("doc lock").clone()
                } else {
                    None
                };
                (doc, !buf.dirty)
            } else {
                (None, true)
            }
        } else {
            (None, false)
        };
        self.trigger_code_navigation_with_source(
            active_path,
            (*target.doc_text).clone(),
            target.language,
            opened,
            allow_transient_lsp_open,
            target.line_0based,
            target.utf16_col,
            mode,
            window,
            cx,
        );
    }

    pub(super) fn trigger_code_navigation_at(
        &mut self,
        active_path: PathBuf,
        line: u32,
        character: u32,
        mode: CodeNavMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(buf) = self.buffers.get(&active_path) else {
            return;
        };
        let text = buf.editor.read(cx).value().to_string();
        let lang = buf.language.clone();
        let opened = buf.lsp_doc.lock().expect("doc lock").clone();
        self.trigger_code_navigation_with_source(
            active_path,
            text,
            lang,
            opened,
            false,
            line,
            character,
            mode,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger_code_navigation_with_source(
        &mut self,
        active_path: PathBuf,
        text: String,
        lang: LanguageId,
        opened: Option<OpenedDoc>,
        allow_transient_lsp_open: bool,
        line: u32,
        character: u32,
        mode: CodeNavMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let index = self.workspace_index.read().expect("index lock").clone();
        let ws_root = self
            .active_workspace()
            .map(|w| w.root())
            .unwrap_or_else(|| {
                active_path
                    .parent()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from("/"))
            });
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let symbol_name = identifier_at_pos(&text, line, character).map(|(w, _)| w);

        cx.spawn_in(window, async move |this, cx| {
            let mut opened = opened;
            let mut transient_doc: Option<OpenedDoc> = None;
            if opened.is_none() && allow_transient_lsp_open {
                let code_lang = aio_code::CodeLanguage::from_language_id(&lang);
                let sub = SubprojectKey {
                    root: aio_code::detect_subproject_root(&ws_root, &active_path, code_lang),
                    language: code_lang,
                };
                let kernel_open = Arc::clone(&kernel);
                let ws_open = ws_root.clone();
                let path_open = active_path.clone();
                let text_open = text.clone();
                if let Ok(Some(doc)) = runtime
                    .spawn(async move {
                        if kernel_open.lsp_pool().has_ready_server(&sub).await {
                            Some(
                                kernel_open
                                    .lsp_pool()
                                    .open_file(&ws_open, &path_open, &text_open)
                                    .await,
                            )
                        } else {
                            None
                        }
                    })
                    .await
                {
                    opened = Some(doc.clone());
                    transient_doc = Some(doc);
                }
            }

            let lsp_pos = Pos::new(line, character);
            let scope_root = opened
                .as_ref()
                .map(|d| d.subproject.root.clone())
                .unwrap_or_else(|| ws_root.clone());
            let mut subproject = opened.as_ref().map(|doc| doc.subproject.clone());
            let mut effective_mode = mode;
            let mut results: Vec<UsageMatch> = Vec::new();
            let nav_ctx = NavQueryContext {
                kernel: Arc::clone(&kernel),
                runtime: runtime.clone(),
                opened: opened.clone(),
                index: index.clone(),
                scope_root: scope_root.clone(),
                active_path: active_path.clone(),
                language: lang.clone(),
                text: text.clone(),
                line,
                character,
            };

            match mode {
                CodeNavMode::Usages => {
                    results = resolve_usages(&nav_ctx).await;
                }
                CodeNavMode::Super => {
                    let scope = nav_ctx.scope_root.clone();
                    let file_path = nav_ctx.active_path.clone();
                    let language = nav_ctx.language.clone();
                    let buffer_text = nav_ctx.text.clone();
                    let project_index = nav_ctx.index.clone();
                    if let Ok(found) = runtime
                        .spawn_blocking(move || {
                            find_super_declarations_indexed(
                                project_index.as_deref(),
                                &scope,
                                &file_path,
                                &language,
                                &buffer_text,
                                line,
                                character,
                            )
                        })
                        .await
                    {
                        results = enrich_locations_with_previews(found, &runtime).await;
                    }
                }
                CodeNavMode::Implementations => {
                    let impl_locs = resolve_implementations(&nav_ctx).await;
                    results = enrich_locations_with_previews(impl_locs, &runtime).await;
                }
                CodeNavMode::DeclarationOrUsages => {
                    let is_impl_decl = is_impl_declaration_at_pos(&lang, &text, line, character);
                    let is_decl_pos =
                        is_impl_decl || is_declaration_at_pos(&text, line, character, &lang);

                    let mut locations = Vec::new();
                    if !is_decl_pos {
                        if let Some(opened_doc) = nav_ctx.opened.clone() {
                            let kernel_ref = Arc::clone(&kernel);
                            if let Ok(locs) = runtime
                                .spawn(async move {
                                    kernel_ref
                                        .lsp_pool()
                                        .goto_definition_fast(
                                            &opened_doc,
                                            lsp_pos,
                                            Duration::from_millis(1500),
                                        )
                                        .await
                                })
                                .await
                            {
                                locations = locs;
                            }
                        }

                        // Instant in-file lexical resolution for local variables, parameters, and
                        // class fields before querying cross-workspace `ProjectIndex` (so locals
                        // like `builder` or `reqContext` never jump to an unrelated file).
                        if locations.is_empty()
                            && let Some(local_decl) = find_in_file_value_declaration(
                                &nav_ctx.active_path,
                                &nav_ctx.language,
                                &nav_ctx.text,
                                line,
                                character,
                            )
                        {
                            locations.push(local_decl);
                        }

                        // Instant in-memory ProjectIndex lookup (with live disk verification on
                        // blocking pool) before any declaration search.
                        if locations.is_empty()
                            && let Some(project_index) = nav_ctx.index.clone()
                        {
                            let kernel_ref = Arc::clone(&kernel);
                            let buffer_text = nav_ctx.text.clone();
                            let file_path = nav_ctx.active_path.clone();
                            let scope = nav_ctx.scope_root.clone();
                            if let Ok(found) = runtime
                                .spawn_blocking(move || {
                                    kernel_ref.index_fallback_definitions(
                                        &project_index,
                                        &buffer_text,
                                        line,
                                        character,
                                        &file_path,
                                        Some(&scope),
                                    )
                                })
                                .await
                            {
                                locations = found;
                            }
                        }
                    }

                    // IDEA "Go to Declaration or Usages":
                    // Only pivot to Implementations / Callers when the cursor is actually on a
                    // declaration (`only_self_line` or syntactic declaration on this line).
                    // Never show Usages when Ctrl+Clicking a type/method reference!
                    let only_self_line = !locations.is_empty()
                        && locations
                            .iter()
                            .all(|loc| is_same_location_line(loc, &active_path, line));
                    let on_decl_line = only_self_line || is_decl_pos;

                    if !on_decl_line && locations.is_empty() {
                        // Fast declaration-only search fallback (catches newly created files not yet
                        // hydrated into `ProjectIndex`, e.g. `AppPackageQueryDTO.java`).
                        let kernel_ref = Arc::clone(&kernel);
                        let scope = nav_ctx.scope_root.clone();
                        let file_path = nav_ctx.active_path.clone();
                        let language = nav_ctx.language.clone();
                        let buffer_text = nav_ctx.text.clone();
                        if let Ok(found) = runtime
                            .spawn_blocking(move || {
                                kernel_ref.find_definition_by_search(
                                    &scope,
                                    &file_path,
                                    &language,
                                    &buffer_text,
                                    line,
                                    character,
                                )
                            })
                            .await
                        {
                            locations = found;
                        }
                    }

                    if on_decl_line {
                        if is_impl_decl {
                            let impl_locs = resolve_implementations(&nav_ctx).await;
                            if !impl_locs.is_empty() {
                                results = enrich_locations_with_previews(impl_locs, &runtime).await;
                                effective_mode = CodeNavMode::Implementations;
                            }
                        }

                        if results.is_empty() {
                            let usages = resolve_usages(&nav_ctx).await;
                            if !usages.is_empty() {
                                results = usages;
                                effective_mode = CodeNavMode::Usages;
                            }
                        }
                    } else if !locations.is_empty() {
                        results = enrich_locations_with_previews(locations, &runtime).await;
                    }
                }
            }

            if let Some(doc) = transient_doc {
                let kernel_close = Arc::clone(&kernel);
                let _ = runtime
                    .spawn(async move {
                        kernel_close.lsp_pool().did_close(&doc).await;
                    })
                    .await;
            }

            let missing_tool = if results.is_empty() {
                let kernel_ref = Arc::clone(&kernel);
                let language = lang.clone();
                runtime
                    .spawn_blocking(move || kernel_ref.missing_installable_server(&language))
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };

            let _ = this.update_in(cx, |view, window, cx| {
                if subproject.is_none() {
                    subproject = view.active_subproject_key();
                }
                match results.len() {
                    0 => {
                        if let Some(tool) = missing_tool {
                            view.ensure_managed_server_install(
                                tool.name,
                                tool.display_name,
                                true,
                                window,
                                cx,
                            );
                        } else if view.lsp_installing.is_some() {
                            view.set_transient_notice(
                                "语言服务正在下载安装中，完成后即可跳转",
                                4,
                                cx,
                            );
                            cx.notify();
                        } else {
                            let label = match effective_mode {
                                CodeNavMode::Implementations => {
                                    "未找到具体实现（请确认工作空间包含实现类或等待语言服务就绪）"
                                }
                                CodeNavMode::Super => "未找到对应的接口或父类声明",
                                CodeNavMode::Usages => "未找到该符号的调用处或引用",
                                CodeNavMode::DeclarationOrUsages => {
                                    "未找到定义或调用处（若语言服务刚启动，请稍候片刻再试）"
                                }
                            };
                            view.set_transient_notice(label, 4, cx);
                            cx.notify();
                        }
                    }
                    1 => {
                        view.open_location(&results[0].location, subproject, window, cx);
                    }
                    _ => {
                        let sym_suffix = symbol_name
                            .as_deref()
                            .map(|s| format!(" · {s}"))
                            .unwrap_or_default();
                        let title = match effective_mode {
                            CodeNavMode::Implementations => {
                                format!("选择实现{sym_suffix} ({})", results.len())
                            }
                            CodeNavMode::Super => {
                                format!("选择接口 / 父类声明{sym_suffix} ({})", results.len())
                            }
                            CodeNavMode::Usages => {
                                format!("调用处 / 用法{sym_suffix} ({})", results.len())
                            }
                            CodeNavMode::DeclarationOrUsages => {
                                format!("选择定义{sym_suffix} ({})", results.len())
                            }
                        };
                        let items = results
                            .into_iter()
                            .map(|u| NavCandidate {
                                location: u.location,
                                subproject: subproject.clone(),
                                preview: u.preview,
                            })
                            .collect();
                        view.nav_selection.reset();
                        view.overlay = Some(CodeOverlay::Locations { title, items });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Registers an opened buffer with `LspPool` asynchronously and auto-installs its managed
    /// language server on first encounter when missing (so users never install LSPs manually).
    pub(super) fn attach_buffer_to_lsp(
        &mut self,
        path: PathBuf,
        text: String,
        lang: LanguageId,
        lsp_doc: SharedOpenedDoc,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ws_root) = self.active_workspace().map(|w| w.root()) else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();

        cx.spawn_in(window, async move |this, cx| {
            let k1 = Arc::clone(&kernel);
            let p1 = path.clone();
            let opened = runtime
                .spawn(async move { k1.lsp_pool().open_file(&ws_root, &p1, &text).await })
                .await
                .ok();

            let Some(opened) = opened else {
                return;
            };
            *lsp_doc.lock().expect("doc lock") = Some(opened.clone());

            // Give the server launcher a brief moment (on Tokio's reactor) to probe binaries
            // before inspecting server status.
            let k2 = Arc::clone(&kernel);
            let sub = opened.subproject.clone();
            let servers = runtime
                .spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    k2.lsp_pool().servers_for(&sub).await
                })
                .await
                .unwrap_or_default();

            let missing_tool = if servers
                .iter()
                .all(|s| matches!(s.status, aio_code::ide_core::event::ServerStatus::Missing))
            {
                let k3 = Arc::clone(&kernel);
                let l3 = lang.clone();
                runtime
                    .spawn_blocking(move || k3.missing_installable_server(&l3))
                    .await
                    .ok()
                    .flatten()
            } else {
                None
            };

            let still_starting = servers.iter().any(|s| {
                matches!(s.status, aio_code::ide_core::event::ServerStatus::Starting)
            });

            let _ = this.update_in(cx, |view, window, cx| {
                view.subproject_servers.insert(opened.subproject.clone(), servers);
                if let Some(tool) = missing_tool {
                    view.ensure_managed_server_install(
                        tool.name,
                        tool.display_name,
                        false,
                        window,
                        cx,
                    );
                } else if still_starting {
                    view.refresh_active_lsp_status(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Downloads & installs a managed language server into AIO's `tools/` directory via
    /// `ide-tools`, streaming progress into the status bar and automatically attaching LSPs
    /// to open files once ready.
    pub fn ensure_managed_server_install(
        &mut self,
        tool_name: String,
        display_name: String,
        force_retry: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lsp_installing.is_some() {
            return;
        }
        if !force_retry && self.auto_install_attempted.contains(&tool_name) {
            return;
        }
        self.auto_install_attempted.insert(tool_name.clone());
        self.lsp_installing = Some((tool_name.clone(), format!("正在下载 {display_name}...")));
        cx.notify();

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        let k_install = Arc::clone(&kernel);
        let name_install = tool_name.clone();
        let disp_install = display_name.clone();
        let install_handle = runtime.spawn_blocking(move || {
            let cancel = CancellationToken::new();
            k_install.install_language_server(&name_install, &cancel, move |ev| match ev {
                InstallEvent::Progress { fraction, message } => {
                    let msg = match fraction {
                        Some(f) => format!("安装 {disp_install} {}% · {message}", (f * 100.0).round() as u32),
                        None => format!("安装 {disp_install} · {message}"),
                    };
                    let _ = tx.send(msg);
                }
                InstallEvent::Line { text } if !text.trim().is_empty() => {
                    let trimmed = text.trim();
                    let short = if trimmed.len() > 64 {
                        &trimmed[..trimmed.floor_char_boundary(64)]
                    } else {
                        trimmed
                    };
                    let _ = tx.send(format!("安装 {disp_install}: {short}"));
                }
                _ => {}
            })
        });

        // Forward streamed download progress into GPUI status bar until install finishes.
        let tool_name_ui = tool_name.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Some(progress_msg) = rx.recv().await {
                let updated = this.update(cx, |view, cx| {
                    if let Some((name, msg)) = &mut view.lsp_installing
                        && name == &tool_name_ui
                    {
                        *msg = progress_msg;
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.spawn_in(window, async move |this, cx| {
            let result = install_handle.await;
            let succeeded = matches!(result, Ok(Ok(_)));
            if succeeded {
                let k_rec = Arc::clone(&kernel);
                let _ = runtime
                    .spawn(async move {
                        k_rec.lsp_pool().reconfigure_all().await;
                    })
                    .await;
            }
            let _ = this.update_in(cx, |view, window, cx| {
                view.lsp_installing = None;
                match result {
                    Ok(Ok(_info)) => {
                        view.failed_install_tool = None;
                        view.set_transient_notice(
                            format!("{display_name} 安装完成"),
                            4,
                            cx,
                        );
                        view.refresh_active_lsp_status(window, cx);
                    }
                    Ok(Err(err)) => {
                        view.failed_install_tool = Some((tool_name.clone(), display_name.clone()));
                        view.set_notice(format!("{display_name} 自动安装失败: {err}"), true);
                    }
                    Err(err) => {
                        view.failed_install_tool = Some((tool_name.clone(), display_name.clone()));
                        view.set_notice(format!("{display_name} 安装任务异常: {err}"), true);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_active_lsp_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(subproject) = self.active_subproject_key() else {
            return;
        };
        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        cx.spawn_in(window, async move |this, cx| {
            // Poll briefly while servers transition from Starting -> Ready so the status bar
            // badge updates automatically without requiring another click.
            for attempt in 0..15u8 {
                let k = Arc::clone(&kernel);
                let sub = subproject.clone();
                let servers = runtime
                    .spawn(async move {
                        if attempt > 0 {
                            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                        }
                        k.lsp_pool().servers_for(&sub).await
                    })
                    .await
                    .unwrap_or_default();

                let still_starting = servers.iter().any(|s| {
                    matches!(s.status, aio_code::ide_core::event::ServerStatus::Starting)
                });
                let updated = this.update(cx, |view, cx| {
                    view.subproject_servers.insert(subproject.clone(), servers);
                    cx.notify();
                });
                if updated.is_err() || !still_starting {
                    break;
                }
            }
        })
        .detach();
    }
}
