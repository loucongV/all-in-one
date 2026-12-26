//! Developer AI Knowledge Base (LLM Wiki) & Encrypted Secret Vault modal state (`DomainTab::Vault`):
//! - Main page (`DomainTab::Vault`): 100% pure native Markdown LLM Wiki (`raw/`, `wiki/`,
//!   `index.md`, `log.md`, `SCHEMA.md`), FTS5 search, backlinks, and live AgentStage curation.
//! - Global modal (`Ctrl+Shift+K` or sidebar/badge trigger): Encrypted Secret Vault for
//!   OS-encrypted passwords/tokens/API keys, terminal `sudo` autofill, and `secret://` refs.

mod render;
mod wiki_render;

use std::path::PathBuf;
use std::sync::Arc;

use aio_workbench::{
    VaultEntry, VaultEntryDraft, VaultEntryKind, VaultEnv, VaultSecretField, VaultSecretPayload,
    VaultTerminalBinding, WikiDocument, WikiDocumentSummary, WikiSearchHit, WikiSection,
    WorkbenchService, create_raw_capture, delete_wiki_document, ensure_wiki_layout,
    list_wiki_documents, parse_tags, read_wiki_document, resolve_wikilink_path, score_vault_entry,
    search_wiki, write_wiki_document,
};
use crate::views::markdown_editor::{MarkdownEditorMode, new_markdown_editor_state};
use crate::views::modals::vault_picker::VaultPickerContext;
use gpui::{
    AppContext as _, ClipboardItem, Context, Entity, EventEmitter, PathPromptOptions, ScrollHandle,
    Subscription, Window,
};
use gpui_base::input::InputHighlighterFactory;
use gpui_component::input::{EditorState, InputEvent, InputState, TextareaState};

pub enum VaultEvent {
    FillSecretToTerminal {
        entry_id: String,
        submit_enter: bool,
    },
    AttachEntryToAgent {
        entry: Box<VaultEntry>,
    },
    OpenSecretsModal {
        ref_name: Option<String>,
    },
    CloseSecretsModal,
    TriggerWikiIngest {
        raw_paths: Vec<String>,
    },
    ToggleWikiAiPanel,
    WikiRootChanged,
    Toast(String),
}

impl EventEmitter<VaultEvent> for VaultView {}

pub struct VaultView {
    pub(super) service: Arc<WorkbenchService>,

    // Native LLM Wiki workspace state
    pub(super) wiki_root: PathBuf,
    pub(super) wiki_docs: Vec<WikiDocumentSummary>,
    pub(super) wiki_search_input: Entity<InputState>,
    pub(super) wiki_search_hits: Vec<WikiSearchHit>,
    pub(super) selected_doc_path: Option<String>,
    pub(super) active_doc: Option<WikiDocument>,
    wiki_reload_seq: u64,
    wiki_search_seq: u64,
    wiki_doc_seq: u64,
    pub(super) doc_editing: bool,
    pub(super) doc_editor_input: Entity<EditorState>,
    pub(super) doc_editor_mode: MarkdownEditorMode,
    pub(super) doc_dirty: bool,
    pub(super) confirm_delete_doc: Option<String>,
    pub(super) markdown_cache: crate::views::markdown::MarkdownTextViewCache,

    // Quick Raw Capture (Inbox) composer state
    pub(super) capture_open: bool,
    pub(super) capture_title_input: Entity<InputState>,
    pub(super) capture_body_input: Entity<EditorState>,
    pub(super) capture_editor_mode: MarkdownEditorMode,
    pub(super) capture_error: Option<String>,

    // Quick Snippets & Encrypted Secrets state (plain commands + DPAPI / Keychain secrets)
    pub(super) entries: Vec<VaultEntry>,
    pub(super) env_filter: Option<VaultEnv>,
    pub(super) search_input: Entity<InputState>,
    pub(super) selected_id: Option<String>,
    pub(super) secrets_scroll: ScrollHandle,

    pub(super) revealed_id: Option<String>,
    pub(super) revealed_payload: Option<VaultSecretPayload>,
    pub(super) confirm_delete_id: Option<String>,

    // Create / edit form state (rendered inside the unified Quick Vault modal)
    pub(super) editing: bool,
    pub(super) editing_id: Option<String>,
    pub(super) form_encrypted: bool,
    pub(super) form_env: Option<VaultEnv>,
    pub(super) form_tags: Vec<String>,
    pub(super) form_pinned: bool,
    pub(super) form_binding: Option<VaultTerminalBinding>,
    pub(super) form_has_existing_secret: bool,
    pub(super) form_secret_dirty: bool,
    pub(super) form_error: Option<String>,
    // Preserved legacy metadata when editing older multi-field records
    pub(super) form_preserved_username: String,
    pub(super) form_preserved_target: String,
    pub(super) form_preserved_notes: String,
    pub(super) form_preserved_extras: Vec<VaultSecretField>,

    pub(super) title_input: Entity<InputState>,
    pub(super) body_input: Entity<TextareaState>,
    pub(super) tags_input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

impl VaultView {
    pub fn new(
        service: Arc<WorkbenchService>,
        highlighter_factory: InputHighlighterFactory,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let entries = service.list_vault_entries();
        let selected_id = entries.first().map(|e| e.id.clone());

        let wiki_root = service.wiki_root();

        let wiki_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索文档、标签…"));
        let doc_editor_input = cx.new(|cx| {
            new_markdown_editor_state(
                "输入 Markdown 正文，支持 [[双链]] 与 secret://…",
                highlighter_factory.clone(),
                window,
                cx,
            )
        });
        let capture_title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("输入标题（留空按时间命名）")
        });
        let capture_body_input = cx.new(|cx| {
            new_markdown_editor_state(
                "输入或粘贴 Markdown 内容… (Ctrl+S 保存)",
                highlighter_factory,
                window,
                cx,
            )
        });

        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索凭据、标签…"));
        let title_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("标题，如：重启测试服务 / WSL sudo 密码...")
        });
        let body_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("输入常用命令、密码、Token 或文本片段...")
                .rows(7)
        });
        let tags_input = cx.new(|cx| InputState::new(window, cx).placeholder("输入标签后按回车"));

        let sub_wiki_search =
            cx.subscribe_in(&wiki_search_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh_wiki_search(cx);
                    cx.notify();
                }
            });
        let sub_doc_editor =
            cx.subscribe_in(&doc_editor_input, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) && this.doc_editing {
                    let dirty_changed = !this.doc_dirty;
                    this.doc_dirty = true;
                    if dirty_changed || this.doc_editor_mode != MarkdownEditorMode::Edit {
                        cx.notify();
                    }
                }
            });
        let sub_capture_body = cx.subscribe_in(
            &capture_body_input,
            window,
            |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) && this.capture_open {
                    let cleared_err = this.capture_error.take().is_some();
                    if cleared_err || this.capture_editor_mode != MarkdownEditorMode::Edit {
                        cx.notify();
                    }
                }
            },
        );
        let sub_search = cx.subscribe_in(&search_input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let filtered = this.filtered_secrets(cx);
                let still_visible = this
                    .selected_id
                    .as_deref()
                    .is_some_and(|id| filtered.iter().any(|e| e.id == id));
                if !still_visible {
                    this.selected_id = filtered.first().map(|e| e.id.clone());
                    this.clear_revealed();
                }
                cx.notify();
            }
        });
        let sub_title = cx.subscribe_in(&title_input, window, |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if this.form_error.take().is_some() {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } if this.editing => {
                    this.body_input.update(cx, |s, cx| s.focus(window, cx));
                }
                _ => {}
            }
        });
        let sub_body = cx.subscribe_in(&body_input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.form_secret_dirty = true;
                if this.form_error.take().is_some() {
                    cx.notify();
                }
            }
        });
        let sub_tags = cx.subscribe_in(&tags_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.editing {
                this.add_form_tags(window, cx);
            }
        });

        let mut view = Self {
            service,
            wiki_root,
            wiki_docs: Vec::new(),
            wiki_search_input,
            wiki_search_hits: Vec::new(),
            selected_doc_path: None,
            active_doc: None,
            wiki_reload_seq: 0,
            wiki_search_seq: 0,
            wiki_doc_seq: 0,
            doc_editing: false,
            doc_editor_input,
            doc_editor_mode: MarkdownEditorMode::Split,
            doc_dirty: false,
            confirm_delete_doc: None,
            markdown_cache: crate::views::markdown::MarkdownTextViewCache::default(),
            capture_open: false,
            capture_title_input,
            capture_body_input,
            capture_editor_mode: MarkdownEditorMode::Edit,
            capture_error: None,
            entries,
            env_filter: None,
            search_input,
            selected_id,
            secrets_scroll: ScrollHandle::new(),
            revealed_id: None,
            revealed_payload: None,
            confirm_delete_id: None,
            editing: false,
            editing_id: None,
            form_encrypted: false,
            form_env: None,
            form_tags: Vec::new(),
            form_pinned: false,
            form_binding: None,
            form_has_existing_secret: false,
            form_secret_dirty: false,
            form_error: None,
            form_preserved_username: String::new(),
            form_preserved_target: String::new(),
            form_preserved_notes: String::new(),
            form_preserved_extras: Vec::new(),
            title_input,
            body_input,
            tags_input,
            _subs: vec![
                sub_wiki_search,
                sub_doc_editor,
                sub_capture_body,
                sub_search,
                sub_title,
                sub_body,
                sub_tags,
            ],
        };
        // Load Wiki layout, index, and initial document off the UI thread so window startup never stalls.
        view.reload_wiki(cx);
        view
    }

    pub fn raw_doc_count(&self) -> usize {
        self.wiki_docs
            .iter()
            .filter(|d| d.section == WikiSection::Raw)
            .count()
    }

    pub fn wiki_docs(&self) -> &[WikiDocumentSummary] {
        &self.wiki_docs
    }

    pub fn open_wiki_doc_by_path(&mut self, rel_path: String, cx: &mut Context<Self>) {
        self.open_wiki_doc(rel_path, cx);
    }

    pub fn handle_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.capture_open {
            self.capture_open = false;
            self.capture_error = None;
            cx.notify();
            return true;
        }
        if self.doc_editing {
            self.doc_editing = false;
            self.doc_dirty = false;
            cx.notify();
            return true;
        }
        if self.editing {
            self.editing = false;
            self.form_error = None;
            cx.notify();
            return true;
        }
        false
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.entries = self.service.list_vault_entries();
        if let Some(sel) = &self.selected_id
            && !self.entries.iter().any(|e| &e.id == sel)
        {
            self.selected_id = self.entries.first().map(|e| e.id.clone());
            self.clear_revealed();
        }
        if self.selected_id.is_none() {
            self.selected_id = self.entries.first().map(|e| e.id.clone());
        }
        self.reload_wiki(cx);
    }

    pub fn reload_wiki(&mut self, cx: &mut Context<Self>) {
        self.wiki_root = self.service.wiki_root();
        self.wiki_reload_seq = self.wiki_reload_seq.wrapping_add(1);
        let seq = self.wiki_reload_seq;
        let wiki_root = self.wiki_root.clone();
        let prev_selected = self.selected_doc_path.clone();
        let runtime = self.service.runtime().clone();

        cx.spawn(async move |this, cx| {
            let loaded = runtime
                .spawn_blocking(move || {
                    let _ = ensure_wiki_layout(&wiki_root);
                    let docs = list_wiki_documents(&wiki_root).unwrap_or_default();
                    let next_selected = prev_selected
                        .filter(|path| docs.iter().any(|d| &d.rel_path == path))
                        .or_else(|| {
                            docs.iter()
                                .find(|d| d.rel_path == "index.md")
                                .or_else(|| docs.first())
                                .map(|d| d.rel_path.clone())
                        });
                    let doc = next_selected
                        .as_deref()
                        .and_then(|p| read_wiki_document(&wiki_root, p, &docs).ok());
                    (docs, next_selected, doc)
                })
                .await;

            let Ok((docs, next_selected, doc)) = loaded else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if view.wiki_reload_seq != seq {
                    return;
                }
                view.wiki_docs = docs;
                // Only update active_doc if the user didn't navigate to a different doc mid-reload.
                let user_changed_selection =
                    view.selected_doc_path.is_some() && view.selected_doc_path != next_selected;
                if !user_changed_selection {
                    view.selected_doc_path = next_selected;
                    view.active_doc = doc;
                }
                view.refresh_wiki_search(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn refresh_wiki_search(&mut self, cx: &mut Context<Self>) {
        self.wiki_search_seq = self.wiki_search_seq.wrapping_add(1);
        let seq = self.wiki_search_seq;
        let q = self.wiki_search_input.read(cx).value().trim().to_owned();
        if q.is_empty() {
            self.wiki_search_hits.clear();
            return;
        }
        let wiki_root = self.wiki_root.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            // Debounce typing bursts so FTS5/LIKE queries never run on every keystroke.
            cx.background_executor()
                .timer(std::time::Duration::from_millis(120))
                .await;
            let still_latest = this
                .read_with(cx, |view, _| view.wiki_search_seq == seq)
                .unwrap_or(false);
            if !still_latest {
                return;
            }
            let hits = runtime
                .spawn_blocking(move || search_wiki(&wiki_root, &q, 24).unwrap_or_default())
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                if view.wiki_search_seq == seq {
                    view.wiki_search_hits = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn open_wiki_doc(&mut self, rel_path: String, cx: &mut Context<Self>) {
        self.capture_open = false;
        self.doc_editing = false;
        self.doc_dirty = false;
        self.confirm_delete_doc = None;
        self.selected_doc_path = Some(rel_path.clone());
        self.wiki_doc_seq = self.wiki_doc_seq.wrapping_add(1);
        let seq = self.wiki_doc_seq;
        let wiki_root = self.wiki_root.clone();
        let docs_snapshot = self.wiki_docs.clone();
        let runtime = self.service.runtime().clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let loaded = runtime
                .spawn_blocking(move || read_wiki_document(&wiki_root, &rel_path, &docs_snapshot).ok())
                .await
                .ok()
                .flatten();
            let _ = this.update(cx, |view, cx| {
                if view.wiki_doc_seq == seq {
                    view.active_doc = loaded;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn open_wikilink(&mut self, target: &str, cx: &mut Context<Self>) {
        if let Some(rel) = resolve_wikilink_path(target, &self.wiki_docs) {
            self.open_wiki_doc(rel, cx);
        } else {
            cx.emit(VaultEvent::Toast(format!("未找到双向链接目标「{target}」")));
        }
    }

    pub(super) fn begin_edit_active_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = &self.active_doc else {
            return;
        };
        let body = doc.content.clone();
        self.doc_editing = true;
        self.doc_dirty = false;
        self.doc_editor_mode = MarkdownEditorMode::Split;
        self.doc_editor_input.update(cx, |s, cx| {
            s.set_value(body, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn save_active_doc(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_doc_path.clone() else {
            return;
        };
        let body = self.doc_editor_input.read(cx).value().to_string();
        let wiki_root = self.wiki_root.clone();
        let runtime = self.service.runtime().clone();
        let path_bg = path.clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn_blocking(move || write_wiki_document(&wiki_root, &path_bg, &body, false))
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(_)) => {
                    view.doc_editing = false;
                    view.doc_dirty = false;
                    view.reload_wiki(cx);
                    cx.emit(VaultEvent::Toast(format!("已保存 {path}")));
                }
                Ok(Err(err)) => {
                    cx.emit(VaultEvent::Toast(format!("{err}")));
                }
                Err(err) => {
                    cx.emit(VaultEvent::Toast(format!("保存文档失败：{err}")));
                }
            });
        })
        .detach();
    }

    pub(super) fn open_raw_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.capture_open = true;
        self.doc_editing = false;
        self.capture_editor_mode = MarkdownEditorMode::Edit;
        self.capture_error = None;
        self.capture_title_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.capture_body_input.update(cx, |s, cx| {
            s.set_value("", window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn save_raw_capture(&mut self, cx: &mut Context<Self>) {
        let title = self.capture_title_input.read(cx).value().to_string();
        let body = self.capture_body_input.read(cx).value().to_string();
        if body.trim().is_empty() {
            self.capture_error = Some("请输入或粘贴需要沉淀的原始内容".to_owned());
            cx.notify();
            return;
        }
        let wiki_root = self.wiki_root.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn_blocking(move || create_raw_capture(&wiki_root, &title, &body))
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(rel_path)) => {
                    view.capture_open = false;
                    view.capture_error = None;
                    // Select the new file before reload so `reload_wiki` loads it with updated index
                    // instead of racing `reload_wiki` against a separate `open_wiki_doc`.
                    view.selected_doc_path = Some(rel_path);
                    view.reload_wiki(cx);
                    cx.emit(VaultEvent::Toast("已保存到收件箱 (raw/)".to_owned()));
                }
                Ok(Err(err)) => {
                    view.capture_error = Some(format!("{err}"));
                    cx.notify();
                }
                Err(err) => {
                    view.capture_error = Some(format!("保存失败：{err}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn wiki_root_is_custom(&self) -> bool {
        self.service
            .load_ui_prefs()
            .wiki_root
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    }

    pub(super) fn wiki_root_folder_name(&self) -> String {
        self.wiki_root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.wiki_root.to_string_lossy().into_owned())
    }

    pub(super) fn pick_wiki_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择知识库目录".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let selection = result.await;
            let _ = this.update_in(cx, |this, _w, cx| match selection {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.apply_wiki_root(Some(path.to_string_lossy().into_owned()), cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => {
                    cx.emit(VaultEvent::Toast("目录选择器不可用".to_owned()));
                }
            });
        })
        .detach();
    }

    pub(super) fn apply_wiki_root(&mut self, next: Option<String>, cx: &mut Context<Self>) {
        match self.service.set_wiki_root(next) {
            Ok(resolved) => {
                self.wiki_root = resolved.clone();
                self.reload_wiki(cx);
                cx.emit(VaultEvent::WikiRootChanged);
                cx.emit(VaultEvent::Toast(format!(
                    "已切换知识库目录：{}",
                    resolved.display()
                )));
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("切换知识库目录失败：{err}")));
            }
        }
    }

    pub(super) fn copy_wiki_root_path(&mut self, cx: &mut Context<Self>) {
        let path = self.wiki_root.to_string_lossy().into_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(path));
        cx.emit(VaultEvent::Toast("已复制知识库目录路径".to_owned()));
    }

    pub(super) fn delete_selected_wiki_doc(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let wiki_root = self.wiki_root.clone();
        let rel = rel_path.to_owned();
        let rel_bg = rel.clone();
        let runtime = self.service.runtime().clone();
        cx.spawn(async move |this, cx| {
            let res = runtime
                .spawn_blocking(move || delete_wiki_document(&wiki_root, &rel_bg))
                .await;
            let _ = this.update(cx, |view, cx| match res {
                Ok(Ok(())) => {
                    view.confirm_delete_doc = None;
                    view.doc_editing = false;
                    view.reload_wiki(cx);
                    cx.emit(VaultEvent::Toast(format!("已删除 {rel}")));
                }
                Ok(Err(err)) => {
                    cx.emit(VaultEvent::Toast(format!("{err}")));
                }
                Err(err) => {
                    cx.emit(VaultEvent::Toast(format!("删除文档失败：{err}")));
                }
            });
        })
        .detach();
    }

    pub(super) fn clear_revealed(&mut self) {
        self.revealed_id = None;
        self.revealed_payload = None;
    }

    pub fn is_editing_secret(&self) -> bool {
        self.editing
    }

    pub fn cancel_secret_editing(&mut self, cx: &mut Context<Self>) {
        self.editing = false;
        self.form_error = None;
        cx.notify();
    }

    pub fn prepare_secrets_modal(
        &mut self,
        ref_name: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.entries = self.service.list_vault_entries();
        self.editing = false;
        self.form_error = None;
        self.confirm_delete_id = None;
        self.env_filter = None;
        self.clear_revealed();
        self.search_input
            .update(cx, |s, cx| s.set_value("", window, cx));

        if let Some(name) = ref_name {
            let needle = name.trim().to_ascii_lowercase();
            let matched = self
                .entries
                .iter()
                .find(|e| {
                    e.title.to_ascii_lowercase() == needle
                        || e.title.to_ascii_lowercase().replace(' ', "-") == needle
                        || e.title.to_ascii_lowercase().contains(&needle)
                })
                .map(|e| e.id.clone());
            if matched.is_some() {
                self.selected_id = matched;
            }
        }
        let valid = self
            .selected_id
            .as_deref()
            .is_some_and(|id| self.entries.iter().any(|e| e.id == id));
        if !valid {
            self.selected_id = self.entries.first().map(|e| e.id.clone());
        }
        self.search_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn move_secret_selection(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let list = self.filtered_secrets(cx);
        if list.is_empty() {
            return false;
        }
        let current_idx = self
            .selected_id
            .as_deref()
            .and_then(|id| list.iter().position(|e| e.id == id))
            .unwrap_or(0);
        let len = list.len() as isize;
        let next_idx = (current_idx as isize + delta).rem_euclid(len) as usize;
        self.select_secret(list[next_idx].id.clone(), cx);
        self.secrets_scroll.scroll_to_item(next_idx);
        true
    }

    pub fn confirm_secret_primary(
        &mut self,
        ctx: VaultPickerContext,
        cx: &mut Context<Self>,
    ) -> bool {
        let entry = self
            .selected_secret()
            .or_else(|| self.filtered_secrets(cx).into_iter().next());
        let Some(entry) = entry else {
            return false;
        };
        match ctx {
            VaultPickerContext::Terminal => {
                cx.emit(VaultEvent::FillSecretToTerminal {
                    entry_id: entry.id,
                    submit_enter: entry.kind == VaultEntryKind::Secret,
                });
            }
            VaultPickerContext::Agent => {
                cx.emit(VaultEvent::AttachEntryToAgent {
                    entry: Box::new(entry),
                });
            }
            VaultPickerContext::General => {
                self.copy_entry_value(&entry, cx);
                cx.emit(VaultEvent::CloseSecretsModal);
            }
        }
        true
    }

    pub(super) fn select_secret(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_id.as_deref() != Some(id.as_str()) {
            self.clear_revealed();
        }
        self.selected_id = Some(id);
        self.editing = false;
        self.form_error = None;
        self.confirm_delete_id = None;
        cx.notify();
    }

    pub(super) fn copy_secret_ref(&mut self, title: &str, cx: &mut Context<Self>) {
        let placeholder = format!("secret://{title}");
        cx.write_to_clipboard(ClipboardItem::new_string(placeholder.clone()));
        cx.emit(VaultEvent::Toast(format!("已复制引用符 {placeholder}")));
    }

    pub(super) fn copy_entry_value(&mut self, entry: &VaultEntry, cx: &mut Context<Self>) {
        if entry.kind == VaultEntryKind::Secret {
            if entry.has_secret {
                self.copy_primary_secret(&entry.id, cx);
            } else if !entry.username.trim().is_empty() {
                self.copy_plain(&entry.id, "账号", entry.username.clone(), cx);
            } else {
                self.copy_secret_ref(&entry.title, cx);
            }
        } else if !entry.content.is_empty() {
            self.copy_plain(&entry.id, "内容", entry.content.clone(), cx);
        } else {
            cx.emit(VaultEvent::Toast("该条目内容为空".to_owned()));
        }
    }

    pub(super) fn add_form_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw = self.tags_input.read(cx).value().to_string();
        append_vault_tags(&mut self.form_tags, &raw);
        self.tags_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    pub fn start_new_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_revealed();
        self.editing = true;
        self.editing_id = None;
        self.form_encrypted = false;
        self.form_env = None;
        self.form_tags.clear();
        self.form_pinned = false;
        self.form_binding = None;
        self.form_has_existing_secret = false;
        self.form_secret_dirty = true;
        self.form_error = None;
        self.form_preserved_username.clear();
        self.form_preserved_target.clear();
        self.form_preserved_notes.clear();
        self.form_preserved_extras.clear();
        self.confirm_delete_id = None;

        self.title_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.body_input.update(cx, |s, cx| {
            s.set_placeholder("输入常用命令、密码、Token 或文本片段...", window, cx);
            s.set_value("", window, cx);
        });
        self.tags_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.title_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn start_edit_entry(
        &mut self,
        entry: &VaultEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_revealed();
        self.editing = true;
        self.editing_id = Some(entry.id.clone());
        self.form_encrypted = entry.kind == VaultEntryKind::Secret;
        self.form_env = entry.env;
        self.form_tags = entry.tags.clone();
        self.form_pinned = entry.pinned;
        self.form_binding = entry.terminal_binding.clone();
        self.form_has_existing_secret = entry.has_secret || !entry.extra_secret_labels.is_empty();
        self.form_error = None;
        self.confirm_delete_id = None;

        let existing_secret = if self.form_has_existing_secret {
            self.service.load_vault_secret(&entry.id).ok().flatten()
        } else {
            None
        };

        self.form_preserved_username = entry.username.clone();
        self.form_preserved_target = entry.target.clone();
        self.form_preserved_notes = entry.notes.clone();
        self.form_preserved_extras = existing_secret
            .as_ref()
            .map(|p| p.extras.clone())
            .unwrap_or_default();

        let body_value = if entry.kind == VaultEntryKind::Secret {
            existing_secret
                .as_ref()
                .map(|p| p.primary.clone())
                .unwrap_or_default()
        } else {
            entry.content.clone()
        };

        self.title_input
            .update(cx, |s, cx| s.set_value(entry.title.clone(), window, cx));
        self.body_input.update(cx, |s, cx| {
            let ph = if entry.kind == VaultEntryKind::Secret && entry.has_secret {
                "留空保留原加密内容，或输入新内容覆盖..."
            } else {
                "输入常用命令、密码、Token 或文本片段..."
            };
            s.set_placeholder(ph, window, cx);
            s.set_value(body_value, window, cx);
        });
        self.tags_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        // Reset dirty flag AFTER programmatically populating inputs.
        self.form_secret_dirty = false;
        self.title_input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title_input.read(cx).value().trim().to_owned();
        if title.is_empty() {
            self.form_error = Some("请填写标题".to_owned());
            self.title_input.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let body = self.body_input.read(cx).value().to_string();

        let (kind, content, terminal_binding, secret_update) = if self.form_encrypted {
            let update = if self.editing_id.is_some()
                && !self.form_secret_dirty
                && self.form_has_existing_secret
            {
                None
            } else {
                Some(VaultSecretPayload {
                    primary: body,
                    extras: self.form_preserved_extras.clone(),
                })
            };
            (
                VaultEntryKind::Secret,
                String::new(),
                self.form_binding.clone(),
                update,
            )
        } else {
            (
                VaultEntryKind::Command,
                body,
                None,
                Some(VaultSecretPayload::default()),
            )
        };

        let mut tags = self.form_tags.clone();
        append_vault_tags(&mut tags, &self.tags_input.read(cx).value());

        let draft = VaultEntryDraft {
            id: self.editing_id.clone(),
            kind,
            title,
            env: self.form_env,
            tags,
            pinned: self.form_pinned,
            username: self.form_preserved_username.clone(),
            target: self.form_preserved_target.clone(),
            content,
            notes: self.form_preserved_notes.clone(),
            terminal_binding,
            secret_update,
        };

        match self.service.upsert_vault_entry(draft) {
            Ok(saved) => {
                let encrypted = saved.kind == VaultEntryKind::Secret;
                self.editing = false;
                self.editing_id = None;
                self.form_error = None;
                self.selected_id = Some(saved.id.clone());
                self.clear_revealed();
                self.entries = self.service.list_vault_entries();
                let toast = if encrypted {
                    format!("已加密保存「{}」", saved.title)
                } else {
                    format!("已保存「{}」", saved.title)
                };
                cx.emit(VaultEvent::Toast(toast));
                cx.notify();
            }
            Err(err) => {
                self.form_error = Some(format!("保存失败：{err}"));
                cx.notify();
            }
        }
    }

    pub(super) fn delete_entry(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.service.delete_vault_entry(id) {
            Ok(()) => {
                self.confirm_delete_id = None;
                self.editing = false;
                self.clear_revealed();
                self.entries = self.service.list_vault_entries();
                if self.selected_id.as_deref() == Some(id) {
                    self.selected_id = self.entries.first().map(|e| e.id.clone());
                }
                cx.emit(VaultEvent::Toast("已删除".to_owned()));
                cx.notify();
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("删除失败：{err}")));
            }
        }
    }

    pub(super) fn toggle_pin(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Ok(pinned) = self.service.toggle_vault_pin(id) {
            self.entries = self.service.list_vault_entries();
            cx.emit(VaultEvent::Toast(
                if pinned { "已置顶收藏" } else { "已取消置顶" }.to_owned(),
            ));
            cx.notify();
        }
    }

    pub(super) fn toggle_reveal_secret(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        if self.revealed_id.as_deref() == Some(entry_id) {
            self.clear_revealed();
            cx.notify();
            return;
        }
        match self.service.load_vault_secret(entry_id) {
            Ok(Some(payload)) => {
                self.revealed_id = Some(entry_id.to_owned());
                self.revealed_payload = Some(payload);
                cx.notify();
            }
            Ok(None) => {
                cx.emit(VaultEvent::Toast("该条目未保存密码内容".to_owned()));
            }
            Err(err) => {
                cx.emit(VaultEvent::Toast(format!("读取加密凭证失败：{err}")));
            }
        }
    }

    pub(super) fn copy_primary_secret(&mut self, entry_id: &str, cx: &mut Context<Self>) {
        match self.service.load_vault_secret(entry_id) {
            Ok(Some(payload)) if !payload.primary.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(payload.primary));
                self.service.record_vault_use(entry_id);
                self.entries = self.service.list_vault_entries();
                cx.emit(VaultEvent::Toast("已复制密码到剪贴板".to_owned()));
                cx.notify();
            }
            Ok(_) => cx.emit(VaultEvent::Toast("该条目未设置主密码".to_owned())),
            Err(err) => cx.emit(VaultEvent::Toast(format!("读取密码失败：{err}"))),
        }
    }

    pub(super) fn copy_extra_secret(
        &mut self,
        entry_id: &str,
        label: &str,
        cx: &mut Context<Self>,
    ) {
        match self.service.load_vault_secret(entry_id) {
            Ok(Some(payload)) => {
                if let Some(field) = payload.extras.iter().find(|f| f.label == label) {
                    cx.write_to_clipboard(ClipboardItem::new_string(field.value.clone()));
                    self.service.record_vault_use(entry_id);
                    cx.emit(VaultEvent::Toast(format!("已复制 {label} 到剪贴板")));
                } else {
                    cx.emit(VaultEvent::Toast(format!("未找到字段 {label}")));
                }
            }
            Ok(None) => cx.emit(VaultEvent::Toast("未找到加密凭证".to_owned())),
            Err(err) => cx.emit(VaultEvent::Toast(format!("读取凭证失败：{err}"))),
        }
    }

    pub(super) fn copy_plain(&mut self, entry_id: &str, label: &str, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.service.record_vault_use(entry_id);
        self.entries = self.service.list_vault_entries();
        cx.emit(VaultEvent::Toast(format!("已复制{label}")));
        cx.notify();
    }

    pub(super) fn secret_count(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn filtered_secrets(&self, cx: &Context<Self>) -> Vec<VaultEntry> {
        let query = self.search_input.read(cx).value().to_string();
        let mut scored: Vec<(i32, VaultEntry)> = self
            .entries
            .iter()
            .filter(|e| self.env_filter.is_none_or(|env| e.env == Some(env)))
            .filter_map(|e| score_vault_entry(e, &query).map(|score| (score, e.clone())))
            .collect();
        scored.sort_by(|a, b| {
            b.1.pinned
                .cmp(&a.1.pinned)
                .then_with(|| b.0.cmp(&a.0))
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });
        scored.into_iter().map(|(_, e)| e).collect()
    }

    pub(super) fn selected_secret(&self) -> Option<VaultEntry> {
        let id = self.selected_id.as_deref()?;
        self.entries.iter().find(|e| e.id == id).cloned()
    }
}

pub(super) fn append_vault_tags(tags: &mut Vec<String>, raw: &str) {
    for tag in parse_tags(raw) {
        if !tags.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::append_vault_tags;

    #[test]
    fn appending_vault_tags_deduplicates_case_insensitively_and_preserves_order() {
        let mut tags = vec!["sudo".to_owned()];
        append_vault_tags(&mut tags, " #SUDO, mysql，k8s  #测试 ");
        append_vault_tags(&mut tags, "k8s, Redis");
        assert_eq!(tags, vec!["sudo", "mysql", "k8s", "测试", "Redis"]);
    }
}
