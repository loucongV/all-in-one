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
    find_implementations_indexed, find_super_declarations_indexed, identifier_at_pos,
    is_declaration_at_pos, read_location_line_preview, scan_gutter_nav_markers,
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

/// `gpui-base` `DefinitionProvider` powering `Ctrl+Hover` underline and `Ctrl+Click` navigation.
pub(super) struct CodeDefinitionProvider {
    pub kernel: Arc<CodeKernel>,
    pub runtime: tokio::runtime::Handle,
    pub doc: SharedOpenedDoc,
    pub index: SharedProjectIndex,
    pub workspace_root: PathBuf,
    pub file_path: PathBuf,
    pub language: LanguageId,
}

impl DefinitionProvider for CodeDefinitionProvider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<lsp_types::LocationLink>>> {
        let pos = text.offset_to_position(offset);
        let full_text = text.to_string();
        let origin_range = identifier_at_pos(&full_text, pos.line, pos.character)
            .map(|(_, r)| to_lsp_range(r));

        let kernel = Arc::clone(&self.kernel);
        let runtime = self.runtime.clone();
        let opened = self.doc.lock().expect("doc lock").clone();
        let index = self.index.read().expect("index lock").clone();
        let workspace_root = self.workspace_root.clone();
        let file_path = self.file_path.clone();
        let language = self.language.clone();

        cx.background_executor().spawn(async move {
            let lsp_pos = Pos::new(pos.line, pos.character);
            let scope_root = opened
                .as_ref()
                .map(|d| d.subproject.root.clone())
                .unwrap_or_else(|| workspace_root.clone());
            let is_impl_decl = is_impl_declaration_at_pos(&language, &full_text, pos.line, pos.character);

            let mut locations = Vec::new();
            if let Some(ref doc) = opened {
                let k = Arc::clone(&kernel);
                let doc_def = doc.clone();
                if let Ok(lsp_locs) = runtime
                    .spawn(async move {
                        k.lsp_pool()
                            .goto_definition_fast(&doc_def, lsp_pos, Duration::from_millis(800))
                            .await
                    })
                    .await
                {
                    locations = lsp_locs;
                }
            }

            // Instant in-memory ProjectIndex lookup (with live disk verification on blocking pool)
            // BEFORE any implementation search when cursor is not directly on an interface decl.
            if locations.is_empty()
                && !is_impl_decl
                && let Some(ref idx) = index
            {
                let k_c = Arc::clone(&kernel);
                let idx_c = Arc::clone(idx);
                let text_c = full_text.clone();
                let fp_c = file_path.clone();
                let scope_c = scope_root.clone();
                if let Ok(found) = runtime
                    .spawn_blocking(move || {
                        k_c.index_fallback_definitions(
                            &idx_c,
                            &text_c,
                            pos.line,
                            pos.character,
                            &fp_c,
                            Some(&scope_c),
                        )
                    })
                    .await
                {
                    locations = found;
                }
            }

            // If definition lands on the exact same line (e.g. Ctrl+Clicking an interface method
            // declaration or a concrete method declaration), pivot to implementations or usages
            // so `Ctrl+Hover` always displays the clickable blue underline link.
            let only_self_line = !locations.is_empty()
                && locations.iter().all(|loc| {
                    is_same_location_line(loc, &file_path, pos.line)
                });

            if only_self_line || (locations.is_empty() && is_impl_decl) {
                let mut impl_locs = Vec::new();
                if let Some(ref doc) = opened {
                    let k = Arc::clone(&kernel);
                    let d = doc.clone();
                    if let Ok(lsp_impls) = runtime
                        .spawn(async move {
                            k.lsp_pool()
                                .goto_implementation_fast(&d, lsp_pos, Duration::from_millis(800))
                                .await
                        })
                        .await
                    {
                        impl_locs = lsp_impls;
                    }
                }
                if impl_locs.is_empty() {
                    impl_locs = find_implementations_indexed(
                        index.as_deref(),
                        &scope_root,
                        &file_path,
                        &language,
                        &full_text,
                        pos.line,
                        pos.character,
                    );
                }
                if !impl_locs.is_empty() {
                    locations = impl_locs;
                } else if only_self_line {
                    // Keep the self link on `Ctrl+Hover` so `Ctrl+Click` shows a blue underline
                    // and invokes `trigger_code_navigation_at` to open the full Usages/Callers list.
                }
            }

            if locations.is_empty()
                && let Some(ref idx) = index
            {
                let k_c = Arc::clone(&kernel);
                let idx_c = Arc::clone(idx);
                let text_c = full_text.clone();
                let fp_c = file_path.clone();
                let scope_c = scope_root.clone();
                if let Ok(found) = runtime
                    .spawn_blocking(move || {
                        k_c.index_fallback_definitions(
                            &idx_c,
                            &text_c,
                            pos.line,
                            pos.character,
                            &fp_c,
                            Some(&scope_c),
                        )
                    })
                    .await
                {
                    locations = found;
                }
            }

            // If still empty on a valid identifier (e.g. cold LSP on a concrete method decl),
            // expose a synthetic hover link so `Ctrl+Hover` shows underline and `Ctrl+Click`
            // triggers Find Usages cleanly.
            if locations.is_empty()
                && let Some((_, r)) = identifier_at_pos(&full_text, pos.line, pos.character)
            {
                locations.push(Location {
                    path: aio_code::ide_core::IpcPath::from(file_path.clone()),
                    uri: Some(path_to_uri_string(&file_path)),
                    range: r,
                });
            }

            let links = locations
                .into_iter()
                .filter_map(|loc| location_to_link(&loc, origin_range))
                .collect();
            Ok(links)
        })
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
            locations
                .into_iter()
                .take(120)
                .map(|location| {
                    let preview = if location.uri.as_deref().is_some_and(is_virtual_uri) {
                        None
                    } else {
                        read_location_line_preview(
                            std::path::Path::new(location.path.as_os_str()),
                            location.range.start.line,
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

fn location_to_link(
    loc: &Location,
    origin_selection_range: Option<lsp_types::Range>,
) -> Option<lsp_types::LocationLink> {
    let uri_str = match &loc.uri {
        Some(u) => u.clone(),
        None => path_to_uri_string(std::path::Path::new(loc.path.as_os_str())),
    };
    let target_uri: lsp_types::Uri = uri_str.parse().ok()?;
    let target_range = to_lsp_range(loc.range);
    Some(lsp_types::LocationLink {
        origin_selection_range,
        target_uri,
        target_range,
        target_selection_range: target_range,
    })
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
            let lsp_pos = Pos::new(line, character);
            let scope_root = opened
                .as_ref()
                .map(|d| d.subproject.root.clone())
                .unwrap_or_else(|| ws_root.clone());
            let mut subproject = opened.as_ref().map(|d| d.subproject.clone());
            let mut effective_mode = mode;
            let mut results: Vec<UsageMatch> = Vec::new();

            let resolve_usages = |opened_opt: Option<OpenedDoc>,
                                  kernel: Arc<CodeKernel>,
                                  runtime: tokio::runtime::Handle,
                                  scope_root: PathBuf,
                                  active_path: PathBuf,
                                  lang: LanguageId,
                                  text: String| async move {
                let mut lsp_refs = Vec::new();
                if let Some(doc) = opened_opt {
                    let k = Arc::clone(&kernel);
                    if let Ok(locs) = runtime
                        .spawn(async move {
                            k.lsp_pool()
                                .find_references_fast(&doc, lsp_pos, Duration::from_millis(1800))
                                .await
                        })
                        .await
                    {
                        lsp_refs = locs
                            .into_iter()
                            .filter(|loc| !is_same_location_line(loc, &active_path, line))
                            .collect();
                    }
                }
                if !lsp_refs.is_empty() {
                    let enriched = runtime
                        .spawn_blocking(move || {
                            lsp_refs
                                .into_iter()
                                .take(120)
                                .map(|loc| {
                                    let preview = if loc
                                        .uri
                                        .as_deref()
                                        .is_some_and(is_virtual_uri)
                                    {
                                        None
                                    } else {
                                        read_location_line_preview(
                                            std::path::Path::new(loc.path.as_os_str()),
                                            loc.range.start.line,
                                        )
                                    };
                                    UsageMatch {
                                        location: loc,
                                        preview,
                                    }
                                })
                                .collect::<Vec<_>>()
                        })
                        .await
                        .unwrap_or_default();
                    return enriched;
                }
                // Instant parallel ripgrep fallback via OpenIDEA `ide-search`
                // (`ExceptCommentsAndStringLiterals`, language masks, call sites ranked first).
                runtime
                    .spawn_blocking(move || {
                        kernel.find_usages_fallback(
                            &scope_root,
                            &active_path,
                            &lang,
                            &text,
                            line,
                            character,
                            120,
                        )
                    })
                    .await
                    .unwrap_or_default()
            };

            match mode {
                CodeNavMode::Usages => {
                    results = resolve_usages(
                        opened.clone(),
                        Arc::clone(&kernel),
                        runtime.clone(),
                        scope_root.clone(),
                        active_path.clone(),
                        lang.clone(),
                        text.clone(),
                    )
                    .await;
                }
                CodeNavMode::Super => {
                    let scope = scope_root.clone();
                    let fp = active_path.clone();
                    let l = lang.clone();
                    let t = text.clone();
                    let idx_c = index.clone();
                    if let Ok(found) = runtime
                        .spawn_blocking(move || {
                            find_super_declarations_indexed(
                                idx_c.as_deref(),
                                &scope,
                                &fp,
                                &l,
                                &t,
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
                    let mut impl_locs = Vec::new();
                    if let Some(doc) = opened {
                        let k = Arc::clone(&kernel);
                        if let Ok(locs) = runtime
                            .spawn(async move {
                                k.lsp_pool()
                                    .goto_implementation_fast(
                                        &doc,
                                        lsp_pos,
                                        Duration::from_millis(1500),
                                    )
                                    .await
                            })
                            .await
                        {
                            impl_locs = locs;
                        }
                    }
                    if impl_locs.is_empty() {
                        let scope = scope_root.clone();
                        let fp = active_path.clone();
                        let l = lang.clone();
                        let t = text.clone();
                        let idx_c = index.clone();
                        if let Ok(found) = runtime
                            .spawn_blocking(move || {
                                find_implementations_indexed(
                                    idx_c.as_deref(),
                                    &scope,
                                    &fp,
                                    &l,
                                    &t,
                                    line,
                                    character,
                                )
                            })
                            .await
                        {
                            impl_locs = found;
                        }
                    }
                    results = enrich_locations_with_previews(impl_locs, &runtime).await;
                }
                CodeNavMode::DeclarationOrUsages => {
                    let is_impl_decl = is_impl_declaration_at_pos(&lang, &text, line, character);

                    let mut locations = Vec::new();
                    if let Some(ref doc) = opened {
                        let k = Arc::clone(&kernel);
                        let d = doc.clone();
                        if let Ok(locs) = runtime
                            .spawn(async move {
                                k.lsp_pool()
                                    .goto_definition_fast(&d, lsp_pos, Duration::from_millis(1500))
                                    .await
                            })
                            .await
                        {
                            locations = locs;
                        }
                    }

                    // Instant in-memory ProjectIndex lookup (with live disk verification on blocking
                    // pool) before any implementation/usage search when not on an interface decl.
                    if locations.is_empty()
                        && !is_impl_decl
                        && let Some(ref idx) = index
                    {
                        let k_c = Arc::clone(&kernel);
                        let idx_c = Arc::clone(idx);
                        let text_c = text.clone();
                        let fp_c = active_path.clone();
                        let scope_c = scope_root.clone();
                        if let Ok(found) = runtime
                            .spawn_blocking(move || {
                                k_c.index_fallback_definitions(
                                    &idx_c,
                                    &text_c,
                                    line,
                                    character,
                                    &fp_c,
                                    Some(&scope_c),
                                )
                            })
                            .await
                        {
                            locations = found;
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
                    let on_decl_line =
                        only_self_line || is_impl_decl || is_declaration_at_pos(&text, line, character, &lang);

                    if !on_decl_line && locations.is_empty() {
                        // Fast declaration-only search fallback (catches newly created files not yet
                        // hydrated into `ProjectIndex`, e.g. `AppPackageQueryDTO.java`).
                        let k = Arc::clone(&kernel);
                        let scope = scope_root.clone();
                        let fp = active_path.clone();
                        let l = lang.clone();
                        let t = text.clone();
                        if let Ok(found) = runtime
                            .spawn_blocking(move || {
                                k.find_definition_by_search(&scope, &fp, &l, &t, line, character)
                            })
                            .await
                        {
                            locations = found;
                        }
                    }

                    if on_decl_line {
                        if is_impl_decl {
                            let mut impl_locs = Vec::new();
                            if let Some(ref doc) = opened {
                                let k = Arc::clone(&kernel);
                                let d = doc.clone();
                                if let Ok(locs) = runtime
                                    .spawn(async move {
                                        k.lsp_pool()
                                            .goto_implementation_fast(
                                                &d,
                                                lsp_pos,
                                                Duration::from_millis(1500),
                                            )
                                            .await
                                    })
                                    .await
                                {
                                    impl_locs = locs;
                                }
                            }
                            if impl_locs.is_empty() {
                                let scope = scope_root.clone();
                                let fp = active_path.clone();
                                let l = lang.clone();
                                let t = text.clone();
                                let idx_c = index.clone();
                                if let Ok(found) = runtime
                                    .spawn_blocking(move || {
                                        find_implementations_indexed(
                                            idx_c.as_deref(),
                                            &scope,
                                            &fp,
                                            &l,
                                            &t,
                                            line,
                                            character,
                                        )
                                    })
                                    .await
                                {
                                    impl_locs = found;
                                }
                            }
                            if !impl_locs.is_empty() {
                                results = enrich_locations_with_previews(impl_locs, &runtime).await;
                                effective_mode = CodeNavMode::Implementations;
                            }
                        }

                        if results.is_empty() {
                            let usages = resolve_usages(
                                opened.clone(),
                                Arc::clone(&kernel),
                                runtime.clone(),
                                scope_root.clone(),
                                active_path.clone(),
                                lang.clone(),
                                text.clone(),
                            )
                            .await;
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

            let missing_tool = if results.is_empty() {
                let k = Arc::clone(&kernel);
                let l = lang.clone();
                runtime
                    .spawn_blocking(move || k.missing_installable_server(&l))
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
